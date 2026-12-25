//! Grade occupied rank gaps and prove local sweep clearance.

use super::super::{Component, Expanded, Kind, contour_inset, position};
use super::{
    Band, EndRoom, Gap, GapScratch, LEAD, PRECISION, Piece, RankedComponent, RoutingScratch, Span,
    Track, advance, finite, runway_roundoff,
};
use crate::scratch::{RetainedWeight, capacity_bytes, clear_reserve};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Graph, LayoutError, MIN_CROSSBAR_ARM, MarkerMetrics, Options, Point, Rect, RoutePoint,
    RoutingStyle, ShapeContourHint, Side, WorkError, steep_sweep_run_limit, sweep_handle_fraction,
};
use std::{cmp::Reverse, collections::BinaryHeap};

const LEVEL_CLEAR: f64 = 8.0;
pub(super) const LEVEL_TOUCH: f64 = 4.0;
const SHELF_MARGIN: f64 = 28.0;
const SAMPLES: usize = 16;
const MAX_SWEEP_GAPS: usize = 12;
pub(super) const MAX_SWEEP_PEERS: usize = 32;
const MAX_SWEEP_TRIALS: usize = 3;
const SWEEP_INVERSE_STEPS: usize = 12;

pub(super) fn advance_zero_spacing_track(start: f64, distance: f64) -> LayoutResult<f64> {
    match advance(start, distance) {
        Err(PRECISION) => finite(start.next_up()),
        result => result,
    }
}

pub(super) fn track_metrics(style: RoutingStyle, edge_sep: f64) -> (f64, f64) {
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

pub(super) fn bands(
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
                || (kind == Kind::Node
                    && c.nodes
                        .get(vertex)
                        .is_some_and(|node| node.solver.group_proxy));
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

pub(super) fn collect_pieces(
    ranked: &RankedComponent<'_>,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    scratch: &mut RoutingScratch,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let RoutingScratch {
        bands,
        index,
        ends,
        delta,
        gaps,
        pieces,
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
    delta.resize(bands.len(), [0; 2]);
    let row = |v: usize| index[g.rank[v] as usize];
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(1)?;
        let kind = usize::from(g.direct[edge]);
        delta[row(chain[0] as usize)][kind] += 1;
        delta[row(chain[chain.len() - 1] as usize)][kind] -= 1;
    }
    clear_reserve(gaps, gap_count)?;
    let mut crossing = 0i64;
    let mut direct = 0i64;
    let mut piece_count = 0usize;
    // Flat gap intervals see neither the approach knots of a compound border stitch nor
    // routes that bypass the expansion. Apply the shared runway only to gaps adjacent to
    // compound boundaries or group proxies so interior cluster gaps keep clean local sweeps.
    let can_local_sweep = options.routing == RoutingStyle::Curved && !g.direct.contains(&true);
    for (pair, &[change, direct_change]) in bands.windows(2).zip(delta.iter()) {
        crossing += change;
        direct += direct_change;
        let count = usize::try_from(crossing).map_err(|_| WorkError::ArithmeticOverflow)?;
        work.charge(count)?;
        let end = piece_count
            .checked_add(count)
            .ok_or(WorkError::ArithmeticOverflow)?;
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
            pieces: piece_count..end,
            height: finite(ranks * options.spacing.rank)?,
            active: count > 0 || direct > 0,
            allow_local_sweeps: can_local_sweep
                && !pair[0].has_compound_seam
                && !pair[1].has_compound_seam,
            upper_free_band: can_local_sweep && !pair[0].has_compound_seam && !pair[0].has_node,
            lower_free_band: can_local_sweep && !pair[1].has_compound_seam && !pair[1].has_node,
            ..Gap::default()
        });
        piece_count = end;
    }
    clear_reserve(pieces, piece_count)?;
    for chunk in (0..piece_count).step_by(512) {
        work.check()?;
        pieces.resize_with(chunk + (piece_count - chunk).min(512), Piece::default);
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
                let gap = &mut gaps[upper];
                let slot = gap.pieces.start + gap.cursor;
                debug_assert!(slot < gap.pieces.end);
                pieces[slot] = Piece {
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
                };
                gap.cursor += 1;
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
    Ok(())
}

/// In left-endpoint order, all successors through the current right endpoint meet the
/// current interval. There is at most one additional comparison per interval.
pub(super) fn meetings(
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

fn common_fan_end(
    pieces: &[Piece],
    ids: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<Option<usize>> {
    if ids.len() < 2 {
        return Ok(None);
    }
    let first = &pieces[ids[0]];
    let mut ends = [true; 2];
    for &id in &ids[1..] {
        work.visit(1)?;
        let piece = &pieces[id];
        ends[0] &= piece.span.from == first.span.from;
        ends[1] &= piece.span.to == first.span.to;
        if piece.reversed != first.reversed || ends == [false; 2] {
            return Ok(None);
        }
    }
    Ok(ends.into_iter().position(|shared| shared))
}

/// Shared contacts put every pair in the interval sweep. Enumerate only pairs for
/// which the common end does not already prove equivalence, in original pair order.
fn fan_pairs(
    pieces: &[Piece],
    ids: &[usize],
    end: usize,
    minimum_run: Option<f64>,
    work: &mut Work<'_>,
    mut pair: impl FnMut(usize, usize, &mut Work<'_>) -> LayoutResult<()>,
) -> LayoutResult<()> {
    let mut active = reserved(ids.len())?;
    let mut ambiguous = Vec::new();
    for (slot, &id) in ids.iter().enumerate() {
        work.visit(1)?;
        let piece = &pieces[id];
        if minimum_run.is_some_and(|run| run >= steep_sweep_run_limit(piece.span.width())) {
            continue;
        }
        let dirty = piece.marked[end] || piece.coalesced[end];
        push(&mut active, (slot, dirty))?;
        if dirty {
            push(&mut ambiguous, (slot, true))?;
        }
    }
    if ambiguous.is_empty() {
        return Ok(());
    }
    let mut next = 0;
    for (index, &(left, dirty)) in active.iter().enumerate() {
        work.visit(1)?;
        let candidates = if dirty {
            next += 1;
            &active[index + 1..]
        } else {
            &ambiguous[next..]
        };
        for &(right, _) in candidates {
            work.visit(1)?;
            pair(left, right, work)?;
        }
    }
    Ok(())
}

pub(super) fn sweep_x(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn sweep_y(t: f64, ease: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * ease * t * u * u + 3.0 * (1.0 - ease) * t * t * u + t * t * t
}

pub(super) fn sample(span: Span, height: f64) -> [Point; SAMPLES + 1] {
    let ease = sweep_handle_fraction(span.width(), height);
    std::array::from_fn(|i| {
        let t = i as f64 / SAMPLES as f64;
        Point {
            x: span.from + (span.to - span.from) * sweep_x(t),
            y: height * sweep_y(t, ease),
        }
    })
}

pub(super) fn reaches(
    points: &[Point; SAMPLES + 1],
    line: &[Point; SAMPLES + 1],
    limit: f64,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    if limit <= 0.0 {
        return Ok(false);
    }
    let limit_sq = limit * limit;
    let use_sq = limit_sq.is_finite();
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
            let (px, py) = (p.x - a.x, p.y - a.y);
            let len_sq = dx * dx + dy * dy;
            if use_sq && len_sq.is_finite() {
                let (qx, qy) = if len_sq > 0.0 {
                    let t = ((px * dx + py * dy) / len_sq).clamp(0.0, 1.0);
                    (px - t * dx, py - t * dy)
                } else {
                    (px, py)
                };
                let dist_sq = qx * qx + qy * qy;
                if dist_sq.is_finite() {
                    if dist_sq < limit_sq {
                        return Ok(true);
                    }
                    continue;
                }
            }
            let length = dx.hypot(dy);
            let (ux, uy) = if length > 0.0 {
                (dx / length, dy / length)
            } else {
                (0.0, 0.0)
            };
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

#[derive(Debug, Default)]
pub(super) struct CurveScratch {
    samples: Vec<Option<[Point; SAMPLES + 1]>>,
    peers: Vec<Option<bool>>,
    bundles: Vec<(u32, u32)>,
}

impl CurveScratch {
    pub(super) fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.samples) + capacity_bytes(&self.peers) + capacity_bytes(&self.bundles)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CurveLevel {
    Free,
    Beside,
    Shelf,
}

#[allow(clippy::too_many_arguments)]
fn curved_levels(
    pieces: &[Piece],
    ids: &[usize],
    (height, room, max_promotable_span): (f64, f64, f64),
    dense_curves: bool,
    fan: Option<usize>,
    pairs_full: &mut bool,
    cluster_pairs: &mut Vec<(u32, u32)>,
    levels: &mut [CurveLevel],
    scratch: &mut CurveScratch,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.charge(
        ids.len()
            .checked_mul(2)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let CurveScratch {
        samples: curves,
        peers,
        bundles,
    } = scratch;
    clear_reserve(curves, ids.len())?;
    curves.resize(ids.len(), None);
    // None is isolated, Some(false) only meets a shared contact or interval boundary.
    clear_reserve(peers, ids.len())?;
    peers.resize(ids.len(), fan.map(|_| false));
    let crossbar_run = room.max(2.0 * MIN_CROSSBAR_ARM);
    let shelf_run = room.max(2.0 * SHELF_MARGIN);
    for &(left, right) in cluster_pairs.iter() {
        let (left, right) = (left as usize, right as usize);
        let (pa, pb) = (&pieces[ids[left]], &pieces[ids[right]]);
        let (a, b) = (pa.span, pb.span);
        let clashes = if dense_curves {
            pa.clashes_curved_with(pb, crossbar_run)
        } else {
            pa.clashes_with(pb)
        };
        let crossing = a.from != b.from && a.to != b.to && (a.from < b.from) != (a.to < b.to);
        let same_bundle = pa.parallel.is_some() && pa.parallel == pb.parallel;
        if !clashes || (same_bundle && !crossing) {
            peers[left].get_or_insert(false);
            peers[right].get_or_insert(false);
            continue;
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
            continue;
        }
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
    }
    // A spatially isolated extreme sweep (disjoint in `[lo, hi]` from every peer in this gap)
    // can safely promote to a rounded-orthogonal track without crossing any unpromoted curve.
    if room > 0.0 {
        work.visit(ids.len())?;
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
    let has_shelf = levels.contains(&CurveLevel::Shelf);
    if has_shelf {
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
    bundles.clear();
    for (i, &id) in ids.iter().enumerate() {
        work.visit(1)?;
        if levels[i] == CurveLevel::Shelf
            && let Some(bundle) = pieces[id].parallel
        {
            push(bundles, bundle)?;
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
    if !*pairs_full && levels.contains(&CurveLevel::Shelf) {
        cluster_pairs.clear();
        if let Some(end) = fan {
            fan_pairs(pieces, ids, end, None, work, |left, right, _| {
                push(cluster_pairs, (left as u32, right as u32))
            })?;
        }
        *pairs_full = true;
    }
    grade_shelf_neighbors_with_pairs(pieces, ids, fan, cluster_pairs, levels, work)
}

// Moving the stem of a sweep beside a shelf changes which other sweeps can cross it.
// Propagate the track constraint through each connected set of precedence relations.
#[cfg(test)]
pub(super) fn grade_shelf_neighbors(
    pieces: &[Piece],
    ids: &[usize],
    levels: &mut [CurveLevel],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let fan = common_fan_end(pieces, ids, work)?;
    let mut pairs = Vec::new();
    if let Some(end) = fan {
        fan_pairs(pieces, ids, end, None, work, |left, right, _| {
            push(&mut pairs, (left as u32, right as u32))
        })?;
    } else {
        meetings(pieces, ids, work, |left, right, _| {
            push(&mut pairs, (left as u32, right as u32))
        })?;
    }
    grade_shelf_neighbors_with_pairs(pieces, ids, fan, &pairs, levels, work)
}

fn grade_shelf_neighbors_with_pairs(
    pieces: &[Piece],
    ids: &[usize],
    fan: Option<usize>,
    pairs: &[(u32, u32)],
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
    if fan.is_some() && shelves == levels.len() {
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
    for &(left, right) in pairs {
        let (left, right) = (left as usize, right as usize);
        let (pa, pb) = (&pieces[ids[left]], &pieces[ids[right]]);
        let (a, b) = (pa.span, pb.span);
        let left_shelf = levels[left] == CurveLevel::Shelf;
        let right_shelf = levels[right] == CurveLevel::Shelf;
        if left_shelf && right_shelf {
            if pa.clashes_with(pb) {
                if a.from != b.from && a.to != b.to && (a.from < b.from) != (a.to < b.to) {
                    crossed += 1;
                } else if !(pa.parallel.is_some() && pa.parallel == pb.parallel) {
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
    }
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

#[derive(Clone, Copy, Debug, Default)]
struct Meeting {
    other: usize,
    above: bool,
    clash: bool,
}

#[derive(Debug)]
struct Pair {
    left: usize,
    right: usize,
    order: std::cmp::Ordering,
    clash: bool,
}

type Ready = Reverse<(usize, usize, usize)>;

crate::scratch::retention_weights! {
    CurveLevel => 1,
    Option<[Point; SAMPLES + 1]> => 280,
    Option<bool> => 1,
    Ready => 24,
    Pair => 24,
    Meeting => 16,
}

#[derive(Debug, Default)]
pub(super) struct TrackScratch {
    waiting: Vec<usize>,
    priority: Vec<usize>,
    rank_of: Vec<usize>,
    floor: Vec<usize>,
    taken: Vec<usize>,
    ready: BinaryHeap<Ready>,
    pairs: Vec<Pair>,
    offsets: Vec<usize>,
    neighbors: Vec<Meeting>,
}

impl TrackScratch {
    pub(super) fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.waiting)
            + capacity_bytes(&self.priority)
            + capacity_bytes(&self.rank_of)
            + capacity_bytes(&self.floor)
            + capacity_bytes(&self.taken)
            + self.ready.capacity().saturating_mul(Ready::WEIGHT)
            + capacity_bytes(&self.pairs)
            + capacity_bytes(&self.offsets)
            + capacity_bytes(&self.neighbors)
    }
}

pub(super) fn weighed_tracks(
    pieces: &mut [Piece],
    ids: &[usize],
    levels: Option<&[CurveLevel]>,
    scratch: &mut TrackScratch,
    work: &mut Work<'_>,
) -> LayoutResult<usize> {
    weighed_tracks_with_pairs(
        pieces,
        ids,
        levels,
        scratch,
        work,
        |pieces, ids, work, add_pair| {
            if let Some(end) = common_fan_end(pieces, ids, work)? {
                fan_pairs(pieces, ids, end, None, work, add_pair)
            } else {
                meetings(pieces, ids, work, add_pair)
            }
        },
    )
}

fn weighed_tracks_with_pairs(
    pieces: &mut [Piece],
    ids: &[usize],
    levels: Option<&[CurveLevel]>,
    scratch: &mut TrackScratch,
    work: &mut Work<'_>,
    visit_pairs: impl FnOnce(
        &[Piece],
        &[usize],
        &mut Work<'_>,
        &mut dyn FnMut(usize, usize, &mut Work<'_>) -> LayoutResult<()>,
    ) -> LayoutResult<()>,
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
    let TrackScratch {
        waiting,
        priority,
        rank_of,
        floor,
        taken,
        ready,
        pairs,
        offsets,
        neighbors,
    } = scratch;
    clear_reserve(waiting, count)?;
    waiting.resize(count, 0);
    clear_reserve(offsets, count + 1)?;
    offsets.resize(count + 1, 0);
    pairs.clear();
    let mut add_pair = |left: usize, right: usize, work: &mut Work<'_>| {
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
            work.visit(1)?;
            push(
                pairs,
                Pair {
                    left,
                    right,
                    order: ab.cmp(&ba),
                    clash,
                },
            )?;
            offsets[left] += 1;
            offsets[right] += 1;
            waiting[left] += usize::from(ba < ab);
            waiting[right] += usize::from(ab < ba);
        }
        Ok(())
    };
    visit_pairs(pieces, ids, work, &mut add_pair)?;
    for slot in 1..count {
        offsets[slot] += offsets[slot - 1];
    }
    offsets[count] = offsets[count - 1];
    clear_reserve(neighbors, offsets[count])?;
    neighbors.resize(offsets[count], Meeting::default());
    for &Pair {
        left,
        right,
        order,
        clash,
    } in pairs.iter().rev()
    {
        work.visit(1)?;
        offsets[left] -= 1;
        offsets[right] -= 1;
        neighbors[offsets[left]] = Meeting {
            other: right,
            above: order.is_lt(),
            clash,
        };
        neighbors[offsets[right]] = Meeting {
            other: left,
            above: order.is_gt(),
            clash,
        };
    }
    clear_reserve(priority, count)?;
    priority.extend(0..count);
    work.sort(priority, |&a, &b| {
        pieces[ids[b]]
            .span
            .width()
            .total_cmp(&pieces[ids[a]].span.width())
            .then(a.cmp(&b))
    })?;
    clear_reserve(rank_of, count)?;
    rank_of.resize(count, 0);
    for (pos, &id) in priority.iter().enumerate() {
        rank_of[id] = pos;
    }
    ready.clear();
    ready
        .try_reserve(count)
        .map_err(|_| LayoutError::AllocationLimit)?;
    for id in 0..count {
        ready.push(Reverse((waiting[id], rank_of[id], id)));
    }
    clear_reserve(floor, count)?;
    floor.resize(count, 0);
    clear_reserve(taken, count)?;
    taken.resize(count, usize::MAX);
    let mut rows = 0;
    for turn in 0..count {
        let current = loop {
            let Reverse((deg, _, id)) = ready.pop().expect("every piece is scheduled once");
            work.visit(1)?;
            if pieces[ids[id]].track.is_none() && deg == waiting[id] {
                break id;
            }
        };
        let contacts = &neighbors[offsets[current]..offsets[current + 1]];
        for contact in contacts {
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
        for &Meeting { other, above, .. } in contacts {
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
#[allow(clippy::too_many_arguments)]
fn curved_tracks(
    pieces: &mut [Piece],
    ids: &mut [usize],
    levels: &mut [CurveLevel],
    cluster_pairs: &[(u32, u32)],
    kept_remap: &mut Vec<u32>,
    edge_sep: f64,
    dense_curves: bool,
    scratch: &mut TrackScratch,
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
    clear_reserve(kept_remap, ids.len())?;
    kept_remap.resize(ids.len(), u32::MAX);
    let mut kept = 0;
    for i in 0..ids.len() {
        if levels[i] != CurveLevel::Free {
            kept_remap[i] = kept as u32;
            ids[kept] = ids[i];
            levels[kept] = levels[i];
            kept += 1;
        }
    }
    let ids = &ids[..kept];
    let levels = &levels[..kept];
    let (margin, pitch) = track_metrics(RoutingStyle::Curved, edge_sep);
    let mut max_tracks = 0;
    let mut max_height = 0.0_f64;
    let mut first = 0;
    let mut pair_cursor = 0usize;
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
        let tracks = weighed_tracks_with_pairs(
            pieces,
            cluster,
            dense_curves.then_some(levels),
            scratch,
            work,
            |_, _, work, add_pair| {
                while pair_cursor < cluster_pairs.len() {
                    let (l, r) = cluster_pairs[pair_cursor];
                    let kl = kept_remap[l as usize];
                    if kl == u32::MAX {
                        pair_cursor += 1;
                        continue;
                    }
                    let kl = kl as usize;
                    if kl < first {
                        pair_cursor += 1;
                        continue;
                    }
                    if kl >= last {
                        break;
                    }
                    pair_cursor += 1;
                    let kr = kept_remap[r as usize];
                    if kr == u32::MAX {
                        continue;
                    }
                    let kr = kr as usize;
                    debug_assert!(kr >= first && kr < last);
                    add_pair(kl - first, kr - first, work)?;
                }
                Ok(())
            },
        )?;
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

fn pair_count(n: usize) -> usize {
    n.saturating_mul(n.saturating_sub(1)) / 2
}

impl Gap {
    fn include_terminals(&mut self, room: EndRoom) {
        self.marker_half_width = self.marker_half_width.max(room.marker_half_width);
        self.has_end_labels |= room.has_label;
    }

    pub(super) fn next_piece<'a>(&self, arena: &'a [Piece]) -> &'a Piece {
        &arena[self.pieces.start + self.cursor]
    }

    pub(super) fn clear_of_peers(
        &self,
        arena: &[Piece],
        span: Span,
        sep: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let margin = sep.max(self.marker_half_width);
        for (i, peer) in arena[self.pieces.clone()].iter().enumerate() {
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

    pub(super) fn grade(
        &mut self,
        pieces: &mut [Piece],
        options: &Options,
        grading: &mut GapScratch,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let GapScratch {
            ids,
            tracks: scratch,
            levels,
            curves,
            cluster_pairs,
            kept_remap,
        } = grading;
        work.charge(pieces.len())?;
        clear_reserve(ids, pieces.len())?;
        ids.extend(
            pieces
                .iter()
                .enumerate()
                .filter_map(|(i, p)| (p.span.from != p.span.to).then_some(i)),
        );
        let curved = options.routing == RoutingStyle::Curved;
        let dense_curves = curved && ids.len() > MAX_SWEEP_PEERS;
        let isolated_curve = curved && pieces.len() == 1 && ids.len() == 1;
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
        let mut marker_lead = 0.0_f64;
        if curved && !ids.is_empty() {
            for &i in ids.iter() {
                let width = pieces[i].span.width();
                widest = widest.max(width);
                if width <= max_promotable_span {
                    widest_promotable = widest_promotable.max(width);
                }
                marker_lead = marker_lead.max(pieces[i].leads[0]).max(pieces[i].leads[1]);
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
            pieces[ids[0]].track = Some(Track::Shelf {
                offset: 0.0,
                previous: f64::NEG_INFINITY,
            });
            self.tracks = 1;
        } else if !curved && ids.len() > options.caps.max_weighed_gap_pieces {
            self.tracks = greedy_tracks(pieces, ids, work)?;
        } else {
            work.sort(ids, |&a, &b| {
                pieces[a]
                    .span
                    .lo()
                    .total_cmp(&pieces[b].span.lo())
                    .then(a.cmp(&b))
            })?;
            if curved {
                // Cubics and crossbars stay within the horizontal span. Allow
                // additional room on both sides for turns, clearances and tips.
                let margin = 2.0
                    * (LEVEL_CLEAR.max(MIN_CROSSBAR_ARM)
                        + options.spacing.edge
                        + self.marker_half_width
                        + marker_lead);
                let cap = options.caps.max_weighed_gap_pieces;
                // Each grading stage visits a pair at most once. Bound the sum
                // of worst-case pairs by one default dense gap per stage.
                let mut pairs_left =
                    pair_count(Options::default().caps.max_weighed_gap_pieces.max(cap));
                let base_minimum = self.minimum;
                let mut first = 0;
                while first < ids.len() {
                    work.visit(1)?;
                    let mut reach = pieces[ids[first]].span.hi();
                    let mut end = first + 1;
                    let mut width = pieces[ids[first]].span.width();
                    let mut limit = steep_sweep_run_limit(width);
                    while end < ids.len() && pieces[ids[end]].span.lo() - reach <= margin {
                        work.visit(1)?;
                        reach = reach.max(pieces[ids[end]].span.hi());
                        let span = pieces[ids[end]].span.width();
                        width = width.max(span);
                        limit = limit.max(steep_sweep_run_limit(span));
                        end += 1;
                    }
                    let cluster = &mut ids[first..end];
                    first = end;
                    let pairs = pair_count(cluster.len());
                    if cluster.len() > cap || pairs > pairs_left {
                        if common_fan_end(pieces, cluster, work)?.is_none() {
                            let tracks = greedy_tracks(pieces, cluster, work)?;
                            self.tracks = self.tracks.max(tracks);
                        }
                        continue;
                    }
                    pairs_left -= pairs;
                    clear_reserve(levels, cluster.len())?;
                    levels.resize(cluster.len(), CurveLevel::Free);
                    let dense = cluster.len() > MAX_SWEEP_PEERS;
                    let fan = common_fan_end(pieces, cluster, work)?;
                    let crossbar_run = room.max(2.0 * MIN_CROSSBAR_ARM);
                    cluster_pairs.clear();
                    if let Some(end_idx) = fan {
                        fan_pairs(
                            pieces,
                            cluster,
                            end_idx,
                            dense.then_some(crossbar_run),
                            work,
                            |left, right, _| push(cluster_pairs, (left as u32, right as u32)),
                        )?;
                    } else {
                        meetings(pieces, cluster, work, |left, right, _| {
                            push(cluster_pairs, (left as u32, right as u32))
                        })?;
                    }
                    let mut pairs_full = !(fan.is_some() && dense);
                    if curved_levels(
                        pieces,
                        cluster,
                        (self.height, room, max_promotable_span),
                        dense,
                        fan,
                        &mut pairs_full,
                        cluster_pairs,
                        levels,
                        curves,
                        work,
                    )? {
                        let desired = width * 0.5;
                        let max_inflated = 3.0 * options.spacing.rank;
                        let inflated_min = base_minimum.max(max_inflated.min(desired));
                        let inflated_room = (self.height.max(inflated_min) - guard).max(0.0);
                        // Allow crossed-gap sweeps to remain smooth S-curves when the painter
                        // will not turn them into crossbars (`limit == 0`, e.g. >960px fans) or
                        // when the desired 0.5 slope fits within the 3*rank inflation budget
                        // (marking them SmoothSweep so paint-time crossbars stay suppressed).
                        if limit == 0.0
                            || (desired <= max_inflated
                                && inflated_room >= 2.0 * MIN_CROSSBAR_ARM
                                && width <= inflated_room * MAX_SWEEP_ASPECT)
                        {
                            self.minimum = self.minimum.max(inflated_min);
                            if limit > 0.0 {
                                for &id in cluster.iter() {
                                    pieces[id].track = Some(Track::SmoothSweep);
                                }
                            }
                            continue;
                        }
                    }
                    let mut protected_run = 0.0_f64;
                    for (&id, &level) in cluster.iter().zip(levels.iter()) {
                        work.visit(1)?;
                        if level == CurveLevel::Free {
                            let span_w = pieces[id].span.width();
                            let limit = steep_sweep_run_limit(span_w);
                            if pieces[id].parallel.is_some()
                                && room > 0.0
                                && room < limit
                                && span_w <= room * MAX_SWEEP_ASPECT
                            {
                                pieces[id].track = Some(Track::SmoothSweep);
                            } else if limit <= room {
                                protected_run = protected_run.max(limit);
                            }
                        }
                    }
                    // Independent clusters share the same centered band. Preserve
                    // enough room for free sweeps after optical label shifts.
                    let (tracks, height) = curved_tracks(
                        pieces,
                        cluster,
                        levels,
                        cluster_pairs,
                        kept_remap,
                        options.spacing.edge,
                        dense,
                        scratch,
                        work,
                    )?;
                    self.tracks = self.tracks.max(tracks);
                    self.minimum = self.minimum.max(advance(guard, height.max(protected_run))?);
                }
            } else {
                self.tracks = weighed_tracks(pieces, ids, None, scratch, work)?;
            }
        }
        if options.routing == RoutingStyle::Polyline && self.tracks == 1 {
            // One shelf offers no separation. Leave independent runs on their original chords.
            work.visit(ids.len())?;
            for &id in ids.iter() {
                pieces[id].track = None;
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

    pub(super) fn place_after(
        &mut self,
        bottom: f64,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<f64> {
        let mut height = self.height;
        if options.spacing.rank == 0.0 && self.active {
            let roundoff = runway_roundoff(bottom, finite(bottom + height)?);
            height = height.max(self.minimum + roundoff);
            if !(bottom + height).is_finite() {
                return Err(PRECISION);
            }
        }
        if options.routing != RoutingStyle::Orthogonal
            || options.spacing.edge != 0.0
            || self.tracks < 2
        {
            return advance(bottom, height);
        }

        let mut top = advance_zero_spacing_track(bottom, height)?;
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

pub(super) fn place_bands(
    bands: &mut [Band],
    (gaps, arena): (&mut [Gap], &mut [Piece]),
    options: &Options,
    grading: &mut GapScratch,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    // Apply optical centering for pure label sublayers before grading so half-rank gaps
    // keep their visual offset instead of being clamped to zero by post-grade minimums.
    let protected_floor = |gap: &Gap, slice: &[Piece], guard: f64| -> LayoutResult<f64> {
        let mut floor = guard;
        if options.routing == RoutingStyle::Curved {
            let room = (gap.height - guard).max(0.0);
            for piece in slice {
                if piece.span.from != piece.span.to {
                    let limit = steep_sweep_run_limit(piece.span.width());
                    if limit > 0.0 && limit <= room {
                        floor = floor.max(advance(guard, limit)?);
                    }
                }
            }
        }
        Ok(floor)
    };
    for row in 1..gaps.len() {
        work.visit(1)?;
        let band = &bands[row];
        if band.has_node || !matches!(band.label_directions, 1 | 2) || band.optical_shift == 0.0 {
            continue;
        }
        let (before, after) = gaps.split_at_mut(row);
        let above = &mut before[row - 1];
        let below = &mut after[0];
        let guard_above = finite(above.upper_guard + above.lower_guard)?;
        let guard_below = finite(below.upper_guard + below.lower_guard)?;
        let min_above = protected_floor(above, &arena[above.pieces.clone()], guard_above)?;
        let min_below = protected_floor(below, &arena[below.pieces.clone()], guard_below)?;
        let lo = (min_above - above.height).min(0.0);
        let hi = (below.height - min_below).max(0.0);
        let shift = band.optical_shift.clamp(lo, hi);
        if shift != 0.0 {
            above.height = finite(above.height + shift)?.max(min_above);
            below.height = finite(below.height - shift)?.max(min_below);
        }
    }
    for gap in gaps.iter_mut() {
        debug_assert_eq!(gap.cursor, gap.pieces.len());
        gap.cursor = 0;
        gap.grade(&mut arena[gap.pieces.clone()], options, grading, work)?;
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

pub(super) fn sweep_clearance(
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
                    let (left, right) = position::extents(g, c, options, peer);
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
pub(super) struct Sweep {
    pub(super) span: Span,
    pub(super) start: f64,
    pub(super) end: f64,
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

pub(super) struct SuperGap {
    pub(super) sweep: Sweep,
    pub(super) occupied: [Span; MAX_SWEEP_GAPS],
    pub(super) steps: usize,
}

pub(super) fn prove_sweep(
    gaps: &[Gap],
    arena: &[Piece],
    bands: &[Band],
    rooms: &[Option<(f64, f64)>],
    sep: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<SuperGap>> {
    let first = &gaps[0];
    let last = &gaps[gaps.len() - 1];
    let span = Span {
        from: first.next_piece(arena).span.from,
        to: last.next_piece(arena).span.to,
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
        if !gap.clear_of_peers(arena, aisle, sep, work)? {
            return Ok(None);
        }
        occupied[step] = aisle;
        if step + 1 < gaps.len() {
            let (lo, hi) = rooms[gap.next_piece(arena).lower].unwrap();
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

pub(super) fn super_gap(
    gaps: &[Gap],
    arena: &[Piece],
    bands: &[Band],
    rooms: &[Option<(f64, f64)>],
    sep: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<SuperGap>> {
    let usable = |gap: &Gap| {
        gap.pieces.len() <= MAX_SWEEP_PEERS
            && !gap.has_end_labels
            && gap.next_piece(arena).track.is_none()
    };
    if gaps.len() < 2 || rooms.is_empty() || !usable(&gaps[0]) {
        return Ok(None);
    }
    let mut current = gaps[0].next_piece(arena);
    if rooms[current.lower].is_none() {
        return Ok(None);
    }
    let start_x = current.span.from;
    let mut steps = 1;
    for gap in gaps.iter().take(MAX_SWEEP_GAPS).skip(1) {
        work.visit(1)?;
        let next = gap.next_piece(arena);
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
        if let Some(merge) = prove_sweep(&gaps[..count], arena, bands, rooms, sep, work)? {
            return Ok(Some(merge));
        }
    }
    Ok(None)
}

pub(super) fn face_separation(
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
        || !graph.lane_order.is_empty()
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

pub(in crate::flat) fn sweep_clearance_margin(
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
