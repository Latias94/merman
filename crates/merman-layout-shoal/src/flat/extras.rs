//! Orchestration for deferred/explicit-port flat finishing, terminal labels, and shell boundary routes.

#[cfg(test)]
mod tests;

use super::corridor::{
    NO_CORRIDOR, Obstacles, Owner, PRECISION, RouteWalls, advance, boundary_port_gap,
    centered_bounds, finite, intersects_label, rect_bounds, redraw,
};
#[cfg(test)]
use super::corridor::{bounds_to_rect, corridor_connect, route_point};
#[cfg(test)]
use super::loops::loop_geometry;
use super::loops::{
    CoincidentGroups, draw_slotted_loop, loop_depth, place_coincident_loop_label,
    place_coincident_loop_label_at_front, place_non_coincident_loop_labels, seed_loops,
};
#[cfg(test)]
use super::ports::resolve;
use super::ports::{Port, PortRunway, old_ports, ports_for, spread_side_ports};
use super::route_scene::{along_side, point};
use super::{Component, Drawing, Expanded, canonical_size};
use crate::geom::Bounds;
#[cfg(test)]
use crate::ortho::DEFAULT_MAX_ORTHO_GRID_NODES;
use crate::work::{LayoutResult, Work, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, MarkerMetrics, Options, Point,
    PortSideHint, Rect, RoutingStyle, Side, Size, Spacing,
};
#[cfg(test)]
use crate::{NodeSpec, RoutePoint, WorkError};

fn choose_direct_label(
    id: u32,
    a: Point,
    b: Point,
    size: Size,
    gap: f64,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let mid = Point {
        x: a.x.midpoint(b.x),
        y: a.y.midpoint(b.y),
    };
    if walls.fits(centered_bounds(mid, size)?, Some(id), work)? {
        return Ok(mid);
    }
    let p = walls.shortest_slide(mid, size, [Side::Left, Side::Right], id, work)?;
    let padded = advance(p, if p.x < mid.x { Side::Left } else { Side::Right }, gap)?;
    Ok(
        if walls.fits(centered_bounds(padded, size)?, Some(id), work)? {
            padded
        } else {
            p
        },
    )
}

/// Shared route + exterior-label fallback + coincident-loop label placement used by `finish`
/// and `BoundaryRoutes::draw`.
#[allow(clippy::too_many_arguments)]
fn route_with_label_fallback(
    id: u32,
    edge: &mut EdgeGeometry,
    pair: [Port; 2],
    spec: &EdgeSpec,
    same_side_loop: bool,
    depth: f64,
    loop_slot: (usize, usize),
    loop_spacing: &Spacing,
    routing: RoutingStyle,
    gap: f64,
    fallback_label: Option<Size>,
    coincident_label: Option<Size>,
    blockers: &RouteWalls,
    walls: &Obstacles,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let label = edge.label_center;
    let result = if same_side_loop {
        draw_slotted_loop(
            edge,
            pair,
            spec,
            depth,
            loop_slot,
            loop_spacing,
            routing,
            blockers,
            max_ortho_grid_nodes,
            work,
        )
    } else {
        redraw(
            edge,
            pair,
            spec,
            label.as_slice(),
            gap,
            blockers,
            max_ortho_grid_nodes,
            work,
        )
    };
    if let (Err(NO_CORRIDOR), Some(size), Some(mid)) = (result, fallback_label, label) {
        let outside = walls.exterior(mid, size, gap, work)?;
        redraw(
            edge,
            pair,
            spec,
            std::slice::from_ref(&outside),
            gap,
            blockers,
            max_ortho_grid_nodes,
            work,
        )?;
        edge.label_center = Some(outside);
    } else {
        result?;
    }
    if same_side_loop && let Some(size) = coincident_label {
        edge.label_center = Some(place_coincident_loop_label(
            id,
            edge,
            pair,
            size,
            loop_spacing.loop_gap,
            walls,
            work,
        )?);
    }
    Ok(())
}

fn end_label(
    (id, edge): (u32, &EdgeGeometry),
    end: bool,
    size: Size,
    spec: &EdgeSpec,
    options: &Options,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let [first, last] = old_ports(edge)?;
    let port = if end { last } else { first };
    let marker = if end {
        spec.end_marker
    } else {
        spec.start_marker
    };
    let vertical = port.side.axis() == Axis::Vertical;
    let (depth, width) = if vertical {
        (size.height, size.width)
    } else {
        (size.width, size.height)
    };
    let along = finite(marker.length + options.spacing.end_label_along + depth / 2.0)?;
    let start = advance(port.at, port.side, along)?;
    let cross = finite(options.spacing.end_label_across + width / 2.0)?;
    let mut positive = true;
    for j in 1..edge.points.len() {
        work.visit(1)?;
        let p = edge.points[if end { edge.points.len() - 1 - j } else { j }];
        let (a, b) = if vertical {
            (p.x, port.at.x)
        } else {
            (p.y, port.at.y)
        };
        if a != b {
            positive = a < b;
            break;
        }
    }
    let sides = match (vertical, positive) {
        (true, true) => [Side::Right, Side::Left],
        (true, false) => [Side::Left, Side::Right],
        (false, true) => [Side::Bottom, Side::Top],
        (false, false) => [Side::Top, Side::Bottom],
    };
    let origins = [
        advance(start, sides[0], cross)?,
        advance(start, sides[1], cross)?,
    ];
    for at in origins {
        if walls.fits(centered_bounds(at, size)?, None, work)? {
            return Ok(at);
        }
    }
    let span = if spec.source == spec.target {
        let mut span = 0.0;
        for pair in edge.points.windows(2) {
            work.visit(1)?;
            span += (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
            if span >= 64.0 / 0.35 {
                break;
            }
        }
        span
    } else {
        (first.at.x - last.at.x).hypot(first.at.y - last.at.y)
    };
    let radius = (0.35 * span).min(64.0);
    let max_slide = ((radius * radius - cross * cross).max(0.0).sqrt() - along).max(0.0);
    let allow_shaft_overlap = matches!(
        (spec.source, spec.target),
        (crate::Endpoint::Node(_), crate::Endpoint::Node(_))
    );
    for (limit, own_shaft) in [
        (Some(max_slide), true),
        (Some(max_slide), false),
        (None, true),
    ] {
        if (limit == Some(0.0) && own_shaft) || (!own_shaft && !allow_shaft_overlap) {
            continue;
        }
        let mut best = None;
        for origin in origins {
            if let Some((p, d)) = walls.slide(
                origin,
                size,
                port.side,
                limit,
                |owner| own_shaft || owner.stroke_id() != Some(id),
                work,
            )? && best.is_none_or(|(_, old)| d < old)
            {
                best = Some((p, d));
                if d == 0.0 {
                    break;
                }
            }
        }
        if let Some((p, _)) = best {
            return Ok(p);
        }
    }
    Err(PRECISION)
}

fn place_edge_end_labels(
    id: u32,
    edge: &mut EdgeGeometry,
    spec: &EdgeSpec,
    direction: Option<Direction>,
    options: &Options,
    walls: &mut Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    for (end, label) in [(false, spec.start_label), (true, spec.end_label)] {
        if let Some(size) = label {
            let size = direction.map_or(size, |dir| canonical_size(dir, size));
            let center = end_label((id, edge), end, size, spec, options, walls, work)?;
            if end {
                edge.end_label_center = Some(center);
            } else {
                edge.start_label_center = Some(center);
            }
            walls.add(Owner::End, centered_bounds(center, size)?, work)?;
        }
    }
    Ok(())
}

pub(super) fn finish(
    drawing: &mut Drawing,
    g: &Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.check()?;
    let (mut extra, mut has_end_labels, mut side_port_count) = (!c.loops.is_empty(), false, 0usize);
    for (i, l) in c.links.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[l.edge as usize];
        has_end_labels |= spec.start_label.is_some() || spec.end_label.is_some();
        side_port_count += usize::from(matches!(spec.source_port, PortSideHint::Side(_)))
            + usize::from(matches!(spec.target_port, PortSideHint::Side(_)));
        extra |= g.direct[i]
            || spec.source_port != PortSideHint::Auto
            || spec.target_port != PortSideHint::Auto
            || c.nodes[l.from as usize].anchor_y.is_some()
            || c.nodes[l.to as usize].anchor_y.is_some();
    }
    if !extra && !has_end_labels {
        return Ok(());
    }
    let mut walls = Obstacles::new();
    for &r in &drawing.nodes {
        walls.add(Owner::Node, rect_bounds(r)?, work)?;
    }
    for (i, (id, edge)) in drawing.edges.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        if !g.direct[i]
            && let (Some(size), Some(p)) = (spec.label, edge.label_center)
        {
            walls.add(
                Owner::Middle(*id),
                centered_bounds(p, canonical_size(graph.direction, size))?,
                work,
            )?;
        }
    }
    has_end_labels |= seed_loops(drawing, c, graph, options, work)?;
    work.charge(drawing.edges.len())?;
    let mut ports = reserved(drawing.edges.len())?;
    let mut placing_labels = has_end_labels;
    for (i, (id, edge)) in drawing.edges.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        let pair = ports_for(edge, spec, i, c, &drawing.nodes, graph.direction)?;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        let is_loop = i >= c.links.len();
        placing_labels |= spec.label.is_some() && (direct || is_loop);
        ports.push((
            pair,
            direct || old_ports(edge)? != pair || (is_loop && pair[0] == pair[1]),
        ));
    }
    if side_port_count >= 1 {
        spread_side_ports(drawing, g, c, graph, options, &mut ports, work)?;
    }
    for ((id, _), &(pair, _)) in drawing.edges.iter().zip(&ports) {
        let spec = &graph.edges[*id as usize];
        for (port, m) in pair.into_iter().zip([spec.start_marker, spec.end_marker]) {
            if m.length > 0.0 && m.width > 0.0 {
                walls.add(Owner::Marker(*id, port.side), port.marker(m)?, work)?;
            }
        }
    }
    let mut coincident = CoincidentGroups::detect(c, &ports, work)?;
    if placing_labels {
        for ((id, edge), (_, redraw)) in drawing.edges.iter().zip(&ports) {
            work.visit(1)?;
            if !redraw {
                walls.add_stroke(*id, edge, graph.edges[*id as usize].shaft_width, work)?;
            }
        }
    }
    place_non_coincident_loop_labels(drawing, c, &ports, graph, options, &mut walls, work)?;
    let gap = options.spacing.edge;
    let max_ortho_grid_nodes = options.caps.max_ortho_grid_nodes;
    let mut deferred_coincident_labels = Vec::<(usize, u32, [Port; 2], Size, usize)>::new();
    for (i, ((id, edge), (pair, changed))) in drawing.edges.iter_mut().zip(ports).enumerate() {
        work.visit(1)?;
        let direct = g.direct.get(i).copied().unwrap_or(false);
        let is_loop = i >= c.links.len();
        if !changed && !is_loop {
            continue;
        }
        let spec = &graph.edges[*id as usize];
        let deferred = spec
            .label
            .filter(|_| direct)
            .map(|s| canonical_size(graph.direction, s));
        if let Some(size) = deferred {
            edge.label_center = Some(choose_direct_label(
                *id, pair[0].at, pair[1].at, size, gap, &walls, work,
            )?);
        }
        let blockers = walls.for_stroked_route(*id, pair, spec.shaft_width * 0.5, work)?;
        if is_loop && !changed && pair[0].at != pair[1].at {
            let mut clear = true;
            for leg in edge.points.windows(2) {
                if !blockers.clear_leg(point(leg[0]), point(leg[1]), work)? {
                    clear = false;
                    break;
                }
            }
            if clear {
                continue;
            }
        }
        let same_side_loop = is_loop && pair[0].side == pair[1].side;
        let loop_slot = if same_side_loop {
            coincident.slot(i - c.links.len())
        } else {
            (0, 1)
        };
        let coincident_group = if same_side_loop && pair[0] == pair[1] {
            coincident.group(i - c.links.len())
        } else {
            None
        };
        let coincident_label = (same_side_loop && pair[0] == pair[1])
            .then_some(spec.label)
            .flatten()
            .map(|s| canonical_size(graph.direction, s));
        let immediate_coincident_label = coincident_label.filter(|_| coincident_group.is_none());
        route_with_label_fallback(
            *id,
            edge,
            pair,
            spec,
            same_side_loop,
            if same_side_loop {
                loop_depth(edge)
            } else {
                0.0
            },
            loop_slot,
            &options.spacing,
            options.routing,
            gap,
            deferred,
            immediate_coincident_label,
            &blockers,
            &walls,
            max_ortho_grid_nodes,
            work,
        )?;
        if let Some(gid) = coincident_group {
            coincident.record_front(gid, pair[0], edge, work)?;
            if let Some(size) = coincident_label {
                push(&mut deferred_coincident_labels, (i, *id, pair, size, gid))?;
            }
        }
        if let (Some(size), Some(p)) = (immediate_coincident_label.or(deferred), edge.label_center)
        {
            walls.add(Owner::Middle(*id), centered_bounds(p, size)?, work)?;
        }
        if placing_labels {
            walls.add_stroke(*id, edge, spec.shaft_width, work)?;
        }
    }
    for (edge_idx, id, pair, size, gid) in deferred_coincident_labels {
        work.visit(1)?;
        let p = place_coincident_loop_label_at_front(
            id,
            coincident.front(gid),
            pair,
            size,
            options.spacing.loop_gap,
            &walls,
            work,
        )?;
        drawing.edges[edge_idx].1.label_center = Some(p);
        walls.add(Owner::Middle(id), centered_bounds(p, size)?, work)?;
    }
    if has_end_labels {
        for (id, edge) in &mut drawing.edges {
            work.visit(1)?;
            place_edge_end_labels(
                *id,
                edge,
                &graph.edges[*id as usize],
                Some(graph.direction),
                options,
                &mut walls,
                work,
            )?;
        }
    }
    Ok(())
}

/// Route explicit shell endpoints in the final coordinate frame.
#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
pub(crate) struct BoundaryRoutes(Obstacles);

#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
struct ForeignLane {
    shaft: Bounds,
    marker: Bounds,
}

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
impl ForeignLane {
    fn new(lane: Rect, gap: f64, shaft_width: f64) -> LayoutResult<Self> {
        let wall = |margin: f64| {
            rect_bounds(Rect {
                x: lane.x - margin,
                y: lane.y - margin,
                width: lane.width + 2.0 * margin,
                height: lane.height + 2.0 * margin,
            })
        };
        let marker = wall(gap * 0.5)?;
        let shaft = if shaft_width > gap {
            wall(shaft_width * 0.5)?
        } else {
            marker
        };
        Ok(Self { shaft, marker })
    }

    fn leads(
        self,
        shaft: MarkerMetrics,
        marker: MarkerMetrics,
    ) -> impl Iterator<Item = (Bounds, MarkerMetrics)> {
        std::iter::once((self.shaft, shaft))
            .chain((marker.length > 0.0 && marker.width > 0.0).then_some((self.marker, marker)))
    }
}

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
impl BoundaryRoutes {
    pub(crate) fn new() -> Self {
        Self(Obstacles::new())
    }

    pub(crate) fn port_pitch(width: f64, spacing: &Spacing) -> f64 {
        spacing
            .min_port_pitch
            .max(width + boundary_port_gap(spacing))
    }

    pub(crate) fn obstacle(&mut self, rect: Rect, work: &mut Work<'_>) -> LayoutResult<()> {
        self.0.add(Owner::Node, rect_bounds(rect)?, work)
    }

    pub(crate) fn record(
        &mut self,
        id: u32,
        edge: &EdgeGeometry,
        spec: &EdgeSpec,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for (center, size) in [
            (edge.label_center, spec.label),
            (edge.start_label_center, spec.start_label),
            (edge.end_label_center, spec.end_label),
        ] {
            if let (Some(center), Some(size)) = (center, size) {
                self.0
                    .add(Owner::End, centered_bounds(center, size)?, work)?;
            }
        }
        for (port, marker) in old_ports(edge)?
            .into_iter()
            .zip([spec.start_marker, spec.end_marker])
        {
            if marker.length > 0.0 && marker.width > 0.0 {
                self.0
                    .add(Owner::LaneMarker(id, port.side), port.marker(marker)?, work)?;
            }
        }
        self.0.add_stroke(id, edge, spec.shaft_width, work)
    }

    pub(crate) fn reserve_lead(
        &mut self,
        id: u32,
        (at, side): (Point, Side),
        (spec, end): (&EdgeSpec, usize),
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.0.add(
            Owner::LaneMarker(id, side),
            Port { at, side }.marker(reserved_port(spec, end))?,
            work,
        )
    }

    pub(crate) fn blocked_contacts(
        &self,
        id: u32,
        contact: (Point, Side),
        (spec, end): (&EdgeSpec, usize),
        spacing: Option<&Spacing>,
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.0.blocked_contacts(
            id,
            contact,
            (reserved_port(spec, end), spacing),
            blocked,
            work,
        )
    }

    pub(crate) fn blocked_bypass_contacts(
        &self,
        id: u32,
        contact: (Point, Side),
        (spec, end): (&EdgeSpec, usize),
        options: &Options,
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.blocked_contacts(
            id,
            contact,
            (spec, end),
            Some(&options.spacing),
            blocked,
            work,
        )?;
        self.0.block_marker_contacts(
            id,
            contact,
            [spec.start_marker, spec.end_marker][end],
            blocked,
            work,
        )?;
        self.0.block_parallel_contacts(
            id,
            contact,
            bypass_probe(
                PortRunway::for_edge(spec)[end],
                options.spacing.edge.max(1.0),
            )?,
            (spec.shaft_width, options.spacing.edge),
            blocked,
            work,
        )
    }

    pub(crate) fn block_foreign_contacts(
        (at, side): (Point, Side),
        (spec, end): (&EdgeSpec, usize),
        lanes: impl Iterator<Item = Rect>,
        options: &Options,
        blocked: &mut Vec<(f64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let port = Port { at, side };
        let gap = options.spacing.edge.max(1.0);
        let probe = bypass_probe(PortRunway::for_edge(spec)[end], gap)?;
        let marker = [spec.start_marker, spec.end_marker][end];
        for rect in lanes {
            let lane = ForeignLane::new(rect, gap, spec.shaft_width)?;
            for (wall, lead) in lane.leads(probe, marker) {
                work.visit(1)?;
                let (start, end) = along_side(port.marker(lead)?, side);
                let (wall_start, wall_end) = along_side(wall, side);
                if wall_start < end && start < wall_end {
                    let [lo, hi] = if side.axis() == Axis::Vertical {
                        wall.x
                    } else {
                        wall.y
                    };
                    let half = lead.width * 0.5;
                    work.charge(1)?;
                    push(
                        blocked,
                        (finite(lo - half)?.next_down(), finite(hi + half)?.next_up()),
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn marker_clear(
        &self,
        id: u32,
        (at, side): (Point, Side),
        marker: MarkerMetrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        self.0
            .clear_lane_marker(id, side, Port { at, side }.marker(marker)?, false, work)
    }

    pub(crate) fn draw(
        &mut self,
        id: u32,
        spec: &EdgeSpec,
        contacts: [(Point, Side); 2],
        foreign_lanes: impl Iterator<Item = Rect>,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<EdgeGeometry> {
        let pair = contacts.map(|(at, side)| Port { at, side });
        let gap = options.spacing.edge.max(1.0);
        let mut blockers = self
            .0
            .for_stroked_route(id, pair, spec.shaft_width * 0.5, work)?;
        let ordinary_walls = blockers.0.len();
        let markers = [spec.start_marker, spec.end_marker];
        let runways = PortRunway::for_edge(spec);
        for rect in foreign_lanes {
            work.visit(1)?;
            let lane = ForeignLane::new(rect, gap, spec.shaft_width)?;
            for ((port, marker), runway) in pair.into_iter().zip(markers).zip(runways) {
                for (wall, lead) in lane.leads(bypass_probe(runway, gap)?, marker) {
                    work.visit(1)?;
                    if wall.overlaps_strictly(port.marker(lead)?) {
                        return Err(NO_CORRIDOR);
                    }
                }
            }
            push(&mut blockers.0, lane.shaft)?;
        }
        let foreign_walls = &blockers.0[ordinary_walls..];
        let strict_bypass = options.strict_lane_routing && !foreign_walls.is_empty();
        for (port, marker) in pair.into_iter().zip(markers) {
            if marker.length <= 0.0 || marker.width <= 0.0 {
                continue;
            }
            let ink = port.marker(marker)?;
            if !self
                .0
                .clear_lane_marker(id, port.side, ink, strict_bypass, work)?
            {
                return Err(LayoutError::Unroutable(
                    "swimlane marker overlaps an obstacle",
                ));
            }
        }
        let same_side_loop = spec.source == spec.target && pair[0].side == pair[1].side;
        let label_center = spec
            .label
            .filter(|_| !same_side_loop && foreign_walls.is_empty())
            .map(|size| choose_direct_label(id, pair[0].at, pair[1].at, size, gap, &self.0, work))
            .transpose()?;
        let mut edge = EdgeGeometry {
            points: Vec::new(),
            ports: (pair[0].side, pair[1].side),
            label_center,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        };
        let depth = finite(
            options.spacing.port_pitch.max(gap)
                + spec.start_marker.length.max(spec.end_marker.length)
                + gap,
        )?;
        let loop_spacing = Spacing {
            edge: gap,
            ..options.spacing
        };
        route_with_label_fallback(
            id,
            &mut edge,
            pair,
            spec,
            same_side_loop,
            depth,
            (0, 1),
            &loop_spacing,
            options.routing,
            gap,
            spec.label.filter(|_| spec.source != spec.target),
            same_side_loop.then_some(spec.label).flatten(),
            &blockers,
            &self.0,
            options.caps.max_ortho_grid_nodes,
            work,
        )?;
        let separated =
            if options.strict_lane_routing || spec.shaft_width > 0.0 || self.0.has_stroked_routes()
            {
                self.0.separate_boundary_strokes(
                    (id, &mut edge),
                    pair,
                    spec,
                    options,
                    &blockers,
                    work,
                )?
            } else {
                false
            };
        if (separated || !foreign_walls.is_empty())
            && let Some(size) = spec.label
        {
            // The geometric midpoint of the terminals may be inside a closed lane. Seat
            // the caption on a clear leg of the actual bypass instead.
            let mut seat: Option<(f64, Point)> = None;
            for segment in edge.points.windows(2) {
                work.visit(1)?;
                let [a, b] = [point(segment[0]), point(segment[1])];
                let length = (a.x - b.x).abs() + (a.y - b.y).abs();
                if seat.is_some_and(|(best, _)| length <= best) {
                    continue;
                }
                let at = Point {
                    x: a.x.midpoint(b.x),
                    y: a.y.midpoint(b.y),
                };
                let ink = centered_bounds(at, size)?;
                work.visit(foreign_walls.len())?;
                if foreign_walls
                    .iter()
                    .all(|&wall| !intersects_label(wall, ink))
                    && self.0.fits(ink, Some(id), work)?
                {
                    seat = Some((length, at));
                }
            }
            edge.label_center = if let Some((_, at)) = seat {
                Some(at)
            } else {
                let mid = Point {
                    x: pair[0].at.x.midpoint(pair[1].at.x),
                    y: pair[0].at.y.midpoint(pair[1].at.y),
                };
                let mut at = self.0.exterior(mid, size, gap, work)?;
                work.visit(foreign_walls.len())?;
                if let Some(bank) = foreign_walls.iter().copied().reduce(Bounds::union) {
                    let room = size.width / 2.0 + gap;
                    at.x = if at.x < mid.x {
                        at.x.min(finite(bank.x[0] - room)?.next_down())
                    } else {
                        at.x.max(finite(bank.x[1] + room)?.next_up())
                    };
                }
                Some(at)
            };
        }
        if let (Some(center), Some(size)) = (edge.label_center, spec.label) {
            self.0
                .add(Owner::End, centered_bounds(center, size)?, work)?;
        }
        if strict_bypass {
            for (port, marker) in pair.into_iter().zip(markers) {
                if marker.length > 0.0 && marker.width > 0.0 {
                    self.0
                        .add(Owner::LaneMarker(id, port.side), port.marker(marker)?, work)?;
                }
            }
        }
        self.0.add_stroke(id, &edge, spec.shaft_width, work)?;
        place_edge_end_labels(id, &mut edge, spec, None, options, &mut self.0, work)?;
        Ok(edge)
    }
}

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
fn reserved_port(spec: &EdgeSpec, end: usize) -> MarkerMetrics {
    MarkerMetrics {
        length: [spec.start_marker, spec.end_marker][end].length.max(1.0),
        width: spec.port_widths()[end],
    }
}

#[cfg_attr(not(feature = "lanes"), allow(dead_code))]
fn bypass_probe(runway: PortRunway, gap: f64) -> LayoutResult<MarkerMetrics> {
    Ok(MarkerMetrics {
        length: finite(runway.preferred + gap)?,
        width: 0.0,
    })
}
