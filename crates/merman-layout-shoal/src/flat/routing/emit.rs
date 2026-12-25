//! Emit route knots, terminal runways, and corridor certificates.

use super::super::{Drawing, diamond_offset};
use super::corridors::{
    MAX_SWEEP_PEERS, advance_zero_spacing_track, face_separation, super_gap,
    sweep_clearance_margin, track_metrics,
};
use super::fanout::direct_port;
use super::{
    Band, Gap, PRECISION, ParallelFan, Piece, RankedComponent, Span, Track, advance, finite,
};
use crate::work::{LayoutResult, Work, reserved};
use crate::{
    Axis, EdgeGeometry, Graph, KnotKind, LayoutError, Options, Point, Rect, RoutePoint,
    RoutingStyle, ShapeContourHint, Side, WorkError,
};

pub(super) fn knot(points: &mut Vec<RoutePoint>, point: RoutePoint) {
    if let Some(previous) = points.last_mut()
        && previous.x == point.x
        && previous.y == point.y
    {
        if matches!(point.kind, KnotKind::GapBoundary | KnotKind::SmoothSweep) {
            previous.kind = point.kind;
        }
    } else {
        points.push(point);
    }
}

pub(super) fn draw_piece(
    points: &mut Vec<RoutePoint>,
    (piece, arena): (&Piece, &[Piece]),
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
        && gap.clear_of_peers(arena, piece.span, options.spacing.edge, work)?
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
        Some(Track::SmoothSweep) | None => None,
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
    } else if matches!(piece.track, Some(Track::SmoothSweep)) {
        knot(
            points,
            RoutePoint::smooth_sweep(from, start, Axis::Vertical),
        );
        knot(points, RoutePoint::smooth_sweep(to, end, Axis::Vertical));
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
    let body_len = body.len();
    let offset = if start.is_some() { 3 } else { 0 };
    if capacity > points.len() {
        points
            .try_reserve_exact(capacity - points.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        points.resize(capacity, points[0]);
    }
    points.copy_within(cuts[0]..cuts[1], offset);
    points.truncate(offset + body_len);
    if let Some(start) = start {
        points[..3].copy_from_slice(&start);
    }
    points.extend(finish.into_iter().flatten());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_routes(
    ranked: &RankedComponent<'_>,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    (gaps, arena): (&mut [Gap], &mut [Piece]),
    clearance: &[Option<(f64, f64)>],
    bands: &mut [Band],
    index: &[usize],
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>, bool)> {
    let g = ranked.expanded;
    let (c, orientation, side_ports) = (ranked.component, ranked.orientation, ranked.side_ports);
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
    let prove_gaps = options.routing == RoutingStyle::Curved
        && face_separation(ranked, graph, &nodes, bands, index, work)?;
    let mut has_obstacles = false;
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
        has_obstacles |= has_edge_labels
            || [spec.start_marker, spec.end_marker]
                .iter()
                .any(|marker| marker.length > 0.0 && marker.width > 0.0);
        let direct = g.direct[edge];
        let [side_start, side_end] = side_ports.get(edge).copied().unwrap_or_default();
        let mut capacity =
            2 + 2 * usize::from(side_start.is_some()) + 2 * usize::from(side_end.is_some());
        if !direct {
            for gap in &gaps[a..b] {
                work.visit(1)?;
                let piece = gap.next_piece(arena);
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
        let fans = ranked.parallel_fans.get(edge).copied().unwrap_or_default();
        // Each terminal fan can replace one contact with three knots.
        let extra = 2 * fans.iter().flatten().count();
        let mut points = reserved(
            capacity
                .checked_add(extra)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let (source_x, target_x) = if direct {
            let (s, t) = if reversed {
                (spec.target_port, spec.source_port)
            } else {
                (spec.source_port, spec.target_port)
            };
            let [from_slot, to_slot] = ranked
                .direct_offsets
                .get(edge)
                .copied()
                .flatten()
                .unwrap_or_default();
            (
                direct_port(nodes[first], s, graph.direction, Side::Bottom, from_slot),
                direct_port(nodes[last], t, graph.direction, Side::Top, to_slot),
            )
        } else {
            (
                gaps[a].next_piece(arena).span.from,
                gaps[b - 1].next_piece(arena).span.to,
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
                let piece = gaps[level].next_piece(arena);
                // An adjacent sibling sets the outer limit for a shared departure sweep.
                let horizon = piece.horizon.unwrap_or(b).min(b).max(level + 1);
                let merged = super_gap(
                    &gaps[level..horizon],
                    arena,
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
                    for (gap, occupied) in
                        gaps[level..level + merge.steps].iter().zip(merge.occupied)
                    {
                        arena[gap.pieces.start + gap.cursor].occupied = occupied;
                    }
                    level + merge.steps
                } else {
                    let gap = &gaps[level];
                    draw_piece(
                        &mut points,
                        (gap.next_piece(arena), arena),
                        &bands[level],
                        &bands[level + 1],
                        gap,
                        options,
                        work,
                    )?;
                    level + 1
                };
                if next < b {
                    let piece = gaps[next - 1].next_piece(arena);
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
        let has_fan = extra != 0;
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
        let contour_center = diamond_offset(contour, graph.direction)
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
            && arena[gaps[a].pieces.start + gaps[a].cursor - 1]
                .track
                .is_none()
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
            let faces = [upper.bottom, lower.top];
            let runways = spec.marker_runways();
            let radius = sweep_clearance_margin(&points, separation, faces, runways)
                .min(0.99 * above.min(below).min(retained));
            match (radius > 0.0)
                .then(|| super::super::route_scene::ShaftEnvelope::new(&points, runways, work))
                .transpose()?
                .flatten()
            {
                Some(shaft) => shaft.limit_crossbar_at_ranks(faces, separation, radius, work)?,
                None => 0.0,
            }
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
    Ok((
        Drawing { nodes, edges },
        label_gaps,
        has_obstacles && has_candidate,
    ))
}
