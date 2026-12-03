//! Route each scope against its immediate walls, then stitch contacts at group faces.

mod captions;
mod comb;
mod gutters;
mod ports;
mod runways;

use gutters::{CardSkip, GutterSpan, LaneUse, card_channel, gutter_route, simple_candidate};

use super::*;
use crate::card_grid::{CURVED_CORNER_RADIUS, CardGridGeometryProfile, track_spacing};
use crate::geom::Bounds;
use crate::ortho::{OrthoRequest, OrthoRouter, OrthoSegment};
use crate::{
    BorderStitch, EdgeGeometry, EdgeId, MarkerMetrics, NodeSpec, Rect, RoutePoint, TitlePosition,
    TruncatedRoute,
};

const SNAP_EPS: f64 = 1e-9;
const ROUNDED_TITLE_INSET: f64 = CURVED_CORNER_RADIUS * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
const NO_GRID_CHANNEL: LayoutError =
    LayoutError::Unroutable("no clear orthogonal channel in grid scope");
const NO_CARD_LANE: LayoutError =
    LayoutError::Unroutable("no separated orthogonal channel in card-grid scope");

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Contact {
    #[default]
    Seated,
    JunctionCenter,
    WiredGroup,
}

#[derive(Clone, Copy, Default)]
struct FaceLane {
    ordinal: usize,
    degree: usize,
}

#[derive(Clone, Copy)]
struct Site {
    owner: usize,
    side: Side,
    preferred: f64,
    tie_preferred: f64,
    offset: Option<f64>,
    preserve_seat: bool,
    inner: bool,
    marker: MarkerMetrics,
    runway: f64,
    port_width: f64,
    reach: f64,
    at: Point,
    lane: FaceLane,
    aligned_dist: Option<f64>,
    perimeter_nudge: Option<f64>,
    target_depth: f64,
    projected_contact: Option<(usize, [f64; 2])>,
    cross_band: bool,
    straight: bool,
    scope: usize,
    contact: Contact,
}

impl Site {
    fn new(owner: usize, side: Side, preferred: f64, tie_preferred: f64, scope: usize) -> Self {
        Self {
            owner,
            side,
            preferred,
            tie_preferred,
            offset: None,
            preserve_seat: false,
            inner: false,
            marker: MarkerMetrics::default(),
            runway: 0.0,
            port_width: 0.0,
            reach: 0.0,
            at: Point::default(),
            lane: FaceLane::default(),
            aligned_dist: None,
            perimeter_nudge: None,
            target_depth: 0.0,
            projected_contact: None,
            cross_band: false,
            straight: false,
            scope,
            contact: Contact::Seated,
        }
    }

    fn needs_interior_clearance(self) -> bool {
        self.inner || self.contact == Contact::WiredGroup
    }
}

#[derive(Clone, Copy)]
struct End {
    site: usize,
    inner: bool,
}

#[derive(Clone, Copy)]
struct Part {
    edge: usize,
    from: End,
    to: End,
    labels: [Option<Size>; 3],
    card_skip: Option<CardSkip>,
    loop_tier: usize,
    loop_runway: f64,
}

impl Part {
    fn plain(edge: usize, from: End, to: End) -> Self {
        Self {
            edge,
            from,
            to,
            labels: [None; 3],
            card_skip: None,
            loop_tier: 0,
            loop_runway: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    scope: usize,
    index: usize,
}

struct Plan {
    sites: Vec<Site>,
    scopes: Vec<Vec<Part>>,
    paths: Vec<Vec<Slot>>,
    junction_wires: Vec<(EdgeId, [Option<Slot>; 2])>,
}

#[derive(Clone, Copy)]
struct BorderEdge {
    ends: [usize; 2],
    ports: usize,
}

/// Spend the border ports once in input order, independently of the route candidate's order.
pub(crate) struct BorderPlan {
    edges: Vec<BorderEdge>,
    truncated: Vec<TruncatedRoute>,
}

impl BorderPlan {
    pub(crate) fn new(
        hierarchy: &Hierarchy,
        projections: &[Projection],
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut edges = reserve_batch(projections.len(), work)?;
        let mut truncated = Vec::new();
        let mut left = options.caps.max_border_ports;
        for (edge, projection) in projections.iter().enumerate() {
            work.visit(1)?;
            let scope = projection.scope;
            let scope_item = hierarchy.node_count + scope;
            let transit = |item: usize| {
                if item == scope_item {
                    0
                } else {
                    hierarchy.scopes[hierarchy.parent[item]].depth - hierarchy.scopes[scope].depth
                }
            };
            let mut ends = projection.ends;
            let needed = transit(ends[0])
                .checked_add(transit(ends[1]))
                .ok_or(WorkError::ArithmeticOverflow)?;
            let ports = if needed <= left {
                left -= needed;
                needed
            } else {
                for (end, item) in ends.iter_mut().zip(projection.items) {
                    *end = item.unwrap_or(*end);
                }
                push(
                    &mut truncated,
                    TruncatedRoute {
                        edge: EdgeId(edge as u32),
                        source: hierarchy.endpoint(ends[0]),
                        target: hierarchy.endpoint(ends[1]),
                    },
                )?;
                0
            };
            edges.push(BorderEdge { ends, ports });
        }
        Ok(Self { edges, truncated })
    }
}

fn opposite(side: Side) -> Side {
    match side {
        Side::Top => Side::Bottom,
        Side::Right => Side::Left,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
    }
}

fn side_toward(from: Rect, to: Point, preferred: Side) -> Side {
    let [dx, dy] = [to.x - from.center().x, to.y - from.center().y];
    let clearance = [from.width * 0.5, from.height * 0.5];
    let (axis, sign) = normal(preferred);
    if [dx, dy][axis] * sign as f64 >= clearance[axis] {
        return preferred;
    }
    if dx.abs() - clearance[0] >= dy.abs() - clearance[1] {
        if dx >= 0.0 { Side::Right } else { Side::Left }
    } else if dy >= 0.0 {
        Side::Bottom
    } else {
        Side::Top
    }
}

fn cross(side: Side, p: Point) -> f64 {
    if side.axis() == Axis::Vertical {
        p.x
    } else {
        p.y
    }
}

fn anchor(graph: &Graph, drawing: &LayoutOutput, item: usize) -> Point {
    let body = rect(drawing, item);
    let y = graph
        .nodes
        .get(item)
        .and_then(|n| n.anchor_y)
        .map_or(body.center().y, |o| body.y + o);
    Point {
        x: body.center().x,
        y,
    }
}

fn node_seat(node: &NodeSpec, body: Rect, side: Side, direction: Direction) -> [f64; 3] {
    let trans = 1 - normal(side).0;
    let bounds = Bounds::of(body);
    let [lo, hi] = [bounds.x, bounds.y][trans];
    let center = if trans == 1 {
        body.y + node.anchor_y.unwrap_or(body.height / 2.0)
    } else {
        body.center().x
    };
    let span = if side.axis() == direction.axis() {
        node.port_span
    } else {
        node.perpendicular_port_span.or(node.port_span)
    };
    let half = span.unwrap_or(hi - lo) / 2.0;
    [(center - half).max(lo), center, (center + half).min(hi)]
}

#[derive(Clone, Copy, Default)]
struct CardPortLoad {
    counts: [usize; 4],
    marked: [usize; 4],
    marker_width: f64,
}

impl CardPortLoad {
    fn fits(self, side: Side, span: f64, spacing: f64, added: Option<bool>) -> bool {
        let index = side as usize;
        let count = self.counts[index] + usize::from(added.is_some());
        let pitch = if self.marked[index] != 0 || added == Some(true) {
            spacing.max(self.marker_width)
        } else {
            spacing
        };
        count.saturating_sub(1) as f64 * pitch <= span + SNAP_EPS
    }
}

/// Move automatic card contacts when the preferred face lacks room for separated leads.
/// Resolve faces before planning any boundary stitches or terminal runways.
pub(crate) fn spread_card_ports(
    graph: &Graph,
    drawing: &LayoutOutput,
    edges: &mut [(Projection, [Side; 2])],
    edge_order: &[usize],
    options: &Options,
    check_capacity: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<(NodeId, Size)>> {
    if edges.is_empty() {
        return Ok(Vec::new());
    }
    let spacing = track_spacing(options);
    work.charge(graph.nodes.len())?;
    let mut loads = filled(graph.nodes.len(), CardPortLoad::default())?;
    let widths = |edge: &crate::EdgeSpec| {
        if check_capacity {
            edge.port_widths()
        } else {
            [0.0; 2]
        }
    };
    for (edge, &(projection, sides)) in graph.edges.iter().zip(edges.iter()) {
        work.visit(2)?;
        for ((item, side), width) in projection.ends.into_iter().zip(sides).zip(widths(edge)) {
            if let Some(load) = loads.get_mut(item) {
                let index = side as usize;
                load.counts[index] += 1;
                load.marked[index] += usize::from(width > 0.0);
                load.marker_width = load.marker_width.max(width);
            }
        }
    }
    // Reserve the preferred faces before moving any overflow. Later occurrences yield
    // first, and authored sides and offsets retain their places.
    // Keep the track-based assignment when the measured marker runways already fit it.
    for reserve_markers in [false, true] {
        if reserve_markers && !check_capacity {
            return Ok(Vec::new());
        }
        for i in (0..edges.len()).rev() {
            let index = edge_order.get(i).copied().unwrap_or(i);
            let edge = &graph.edges[index];
            let (projection, sides) = &mut edges[index];
            let widths = widths(edge);
            for (end, (side, hint)) in sides
                .iter_mut()
                .zip([edge.source_port, edge.target_port])
                .enumerate()
            {
                work.visit(1)?;
                let item = projection.ends[end];
                let Some(load) = loads.get_mut(item) else {
                    continue;
                };
                let current = *side as usize;
                if hint != PortSideHint::Auto || load.counts[current] <= 1 {
                    continue;
                }
                let body = drawing.nodes[item];
                let mut room = *load;
                if !reserve_markers {
                    room.marker_width = 0.0;
                }
                let fits = |side, added| {
                    let [lo, _, hi] = node_seat(&graph.nodes[item], body, side, graph.direction);
                    room.fits(side, hi - lo, spacing, added)
                };
                if fits(*side, None) {
                    continue;
                }
                let marked = widths[end] > 0.0;
                let center = body.center();
                let peer = rect(drawing, projection.ends[1 - end]).center();
                for candidate in alternate_card_faces(*side, center, peer, load.counts) {
                    work.visit(1)?;
                    if fits(candidate, Some(marked)) {
                        let next = candidate as usize;
                        load.counts[current] -= 1;
                        load.counts[next] += 1;
                        load.marked[current] -= usize::from(marked);
                        load.marked[next] += usize::from(marked);
                        *side = candidate;
                        break;
                    }
                }
            }
        }
    }

    let mut needs = Vec::new();
    for (item, load) in loads.into_iter().enumerate() {
        work.visit(1)?;
        let body = drawing.nodes[item];
        let marks = load
            .marked
            .map(|n| if n > 0 { load.marker_width } else { 0.0 });
        let mut spans = Size::default();
        for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            let [lo, _, hi] = node_seat(&graph.nodes[item], body, side, graph.direction);
            if load.fits(side, hi - lo, spacing, None) {
                continue;
            }
            let index = side as usize;
            let pitch = native_card_pitch(options, marks[index]);
            let [before, after] =
                card_face_insets(side, marks, [lo, hi], face_range(body, side), pitch);
            let need = load.counts[index].saturating_sub(1) as f64 * pitch + before + after;
            if !need.is_finite() {
                return Err(PRECISION);
            }
            match side.axis() {
                Axis::Vertical => spans.width = spans.width.max(need),
                Axis::Horizontal => spans.height = spans.height.max(need),
            }
        }
        if spans != Size::default() {
            let id = u32::try_from(item).map_err(|_| WorkError::ArithmeticOverflow)?;
            push(&mut needs, (NodeId(id), spans))?;
        }
    }
    Ok(needs)
}

fn alternate_card_faces(side: Side, center: Point, peer: Point, counts: [usize; 4]) -> [Side; 3] {
    let (toward, delta) = match side.axis() {
        Axis::Horizontal => (
            if peer.y > center.y {
                Side::Bottom
            } else {
                Side::Top
            },
            peer.y - center.y,
        ),
        Axis::Vertical => (
            if peer.x > center.x {
                Side::Right
            } else {
                Side::Left
            },
            peer.x - center.x,
        ),
    };
    let mut alternate = [toward, opposite(toward), opposite(side)];
    if delta.abs() <= SNAP_EPS && counts[alternate[0] as usize] > counts[alternate[1] as usize] {
        alternate.swap(0, 1);
    }
    alternate
}

impl Plan {
    fn new(ctx: &Routing<'_>, work: &mut Work<'_>) -> LayoutResult<Self> {
        let (scopes, edges) = (ctx.hierarchy.scopes.len(), ctx.graph.edges.len());
        let mut scope_parts = reserve_batch(scopes, work)?;
        scope_parts.resize_with(scopes, Vec::new);
        let mut paths = reserve_batch(edges, work)?;
        paths.resize_with(edges, Vec::new);
        Ok(Self {
            sites: Vec::new(),
            scopes: scope_parts,
            paths,
            junction_wires: Vec::new(),
        })
    }

    fn site(&mut self, site: Site, inner: bool) -> LayoutResult<End> {
        let id = self.sites.len();
        push(&mut self.sites, site)?;
        Ok(End { site: id, inner })
    }

    fn leg(&mut self, scope: usize, part: Part) -> LayoutResult<Slot> {
        let index = self.scopes[scope].len();
        push(&mut self.scopes[scope], part)?;
        Ok(Slot { scope, index })
    }

    fn edge(
        &mut self,
        ctx: &Routing<'_>,
        (projection, sides): ProjectedPorts,
        border: BorderEdge,
        edge: usize,
        gutters: &Gutters<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let spec = &ctx.graph.edges[edge];
        let h = ctx.hierarchy;
        let scope = projection.scope;
        let card_grid = matches!(gutters, Gutters::CardGrid { .. });
        let scope_item = h.node_count + scope;
        let BorderEdge { ends, ports } = border;
        let steps_capacity = ports.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        let mut steps = reserve_batch(steps_capacity, work)?;
        let hints = [spec.source_port, spec.target_port];
        let markers = [spec.start_marker, spec.end_marker];
        let runways = measured_runways(spec, ctx.card_profile);
        let widths = spec.port_widths();
        let mut terminals = [End {
            site: 0,
            inner: false,
        }; 2];
        let anchors = ends.map(|item| anchor(ctx.graph, ctx.drawing, item));
        let group_ports = match gutters {
            Gutters::Architecture(_, ports) => ports.get(edge).copied().unwrap_or_default(),
            Gutters::CardGrid { .. } => [None; 2],
        };
        let mut wires = [None; 2];
        for (end, (&item, &side)) in ends.iter().zip(&sides).enumerate() {
            work.visit(1)?;
            let from_bounds = Bounds::of(rect(ctx.drawing, item));
            let [from, other] = [anchors[end], anchors[1 - end]];
            let inner = item == scope_item;
            let group_port = group_ports[end].filter(|_| item == projection.ends[end]);
            let child = group_port.map(|p| anchor(ctx.graph, ctx.drawing, p.node().0 as usize));
            let offset = match hints[end] {
                PortSideHint::FixedOffset { offset, .. } if item == projection.ends[end] => {
                    Some(offset)
                }
                _ => None,
            };
            let (axis, sign) = normal(side);
            let band = [from_bounds.x, from_bounds.y][1 - axis];
            let target_cross = cross(side, other);
            let aligned_dist = if !inner && item < h.node_count && sides[1 - end] == opposite(side)
            {
                let delta = [other.x - from.x, other.y - from.y][axis] * sign as f64;
                let aligned = (target_cross - cross(side, from)).abs() <= 1.0;
                let same_band = card_grid
                    && h.parent[item] != scope
                    && (band[0]..=band[1]).contains(&target_cross);
                ((aligned || same_band) && delta > 0.0).then_some(delta)
            } else {
                None
            };
            let mut site = Site::new(
                item,
                side,
                cross(side, child.unwrap_or(other)),
                target_cross,
                if inner { scope } else { h.parent[item] },
            );
            site.offset = offset;
            site.inner = inner;
            site.marker = markers[end];
            site.runway = runways[end];
            site.port_width = widths[end];
            site.aligned_dist = aligned_dist;
            site.target_depth = ([from.x - other.x, from.y - other.y][axis]).abs();
            if matches!(group_port, Some(GroupPortAnchor::Junction(_))) {
                site.contact = Contact::WiredGroup;
            }
            terminals[end] = self.site(site, inner)?;
            if let (Some(GroupPortAnchor::Junction(node)), Some(center)) = (group_port, child) {
                let group = item - h.node_count;
                let jsite = Site {
                    owner: node.0 as usize,
                    offset: None,
                    inner: false,
                    marker: MarkerMetrics::default(),
                    runway: 0.0,
                    port_width: 0.0,
                    at: center,
                    scope: group,
                    contact: Contact::JunctionCenter,
                    ..self.sites[terminals[end].site]
                };
                let junction = self.site(jsite, false)?;
                let boundary = End {
                    inner: true,
                    ..terminals[end]
                };
                let (from, to) = if end == 0 {
                    (junction, boundary)
                } else {
                    (boundary, junction)
                };
                wires[end] = Some(self.leg(group, Part::plain(edge, from, to))?);
            }
        }
        if wires.iter().any(Option::is_some) {
            push(&mut self.junction_wires, (EdgeId(edge as u32), wires))?;
        }
        let mut incoming = 0;
        let mut contacts = terminals;
        for (end, (&item, &terminal_side)) in ends.iter().zip(&sides).enumerate() {
            let from_bounds = Bounds::of(rect(ctx.drawing, item));
            let [from, other] = [anchors[end], anchors[1 - end]];
            let mut terminal = terminals[end];
            let card_terminal = (card_grid && item < h.node_count).then_some(terminal.site);
            let mut owner = if terminal.inner {
                scope
            } else {
                h.parent[item]
            };
            if end == 1 {
                incoming = steps.len();
            }
            while owner != scope {
                work.visit(1)?;
                let group = h.node_count + owner;
                let group_rect = rect(ctx.drawing, group);
                let side = side_toward(group_rect, other, terminal_side);
                let (mut projected_contact, mut cross_band) = (None, false);
                let preferred = if terminal_side.axis() != side.axis() {
                    let (t_axis, t_sign) = normal(terminal_side);
                    [from_bounds.x, from_bounds.y][t_axis][usize::from(t_sign > 0)]
                        + t_sign as f64
                            * ctx.metrics.terminal_lead(markers[end].length, runways[end])
                } else if card_terminal.is_some() && side == terminal_side {
                    let trans = 1 - normal(side).0;
                    let band = [from_bounds.x, from_bounds.y][trans];
                    let target_cross = cross(side, other);
                    if !(band[0]..=band[1]).contains(&target_cross)
                        && let [first, .., last] = gutters.tracks(owner)[trans]
                        && *first <= *last
                        && {
                            let clamped = target_cross.clamp(*first, *last);
                            (target_cross < band[0] && clamped <= band[0])
                                || (target_cross > band[1] && clamped >= band[1])
                        }
                        && (sides[0] == opposite(sides[1])
                            || (*first..=*last).contains(&target_cross))
                    {
                        cross_band = true;
                        let peer = ends[1 - end];
                        if peer < h.node_count
                            && !terminals[1 - end].inner
                            && h.parent[peer] == scope
                        {
                            projected_contact = Some((terminals[1 - end].site, [*first, *last]));
                            target_cross.clamp(*first, *last)
                        } else {
                            let [o_lo, o_hi] =
                                [Bounds::of(group_rect).x, Bounds::of(group_rect).y][trans];
                            let overlaps = projection.items[1 - end].is_some_and(|peer_top| {
                                peer_top >= h.node_count && {
                                    let pb = Bounds::of(rect(ctx.drawing, peer_top));
                                    let [p_lo, p_hi] = [pb.x, pb.y][trans];
                                    o_lo < p_hi && p_lo < o_hi
                                }
                            });
                            if overlaps {
                                cross(side, from).midpoint(target_cross)
                            } else {
                                target_cross
                            }
                            .clamp(*first, *last)
                        }
                    } else {
                        projected_contact =
                            card_terminal.map(|t| (t, [f64::NEG_INFINITY, f64::INFINITY]));
                        cross(side, from)
                    }
                } else {
                    cross(side, from)
                };
                let mut border =
                    Site::new(group, side, preferred, cross(side, other), h.parent[group]);
                border.inner = true;
                border.projected_contact = projected_contact;
                border.cross_band = cross_band;
                let outer = self.site(border, true)?;
                let (from, to) = if end == 0 {
                    (terminal, outer)
                } else {
                    (outer, terminal)
                };
                steps.push(self.leg(owner, Part::plain(edge, from, to))?);
                terminal = End {
                    inner: false,
                    ..outer
                };
                owner = h.parent[group];
            }
            contacts[end] = terminal;
        }
        let [from, to] = contacts;
        let card_skip = if card_grid && !from.inner && !to.inner {
            let ends = contacts.map(|e| {
                (
                    rect(ctx.drawing, self.sites[e.site].owner),
                    self.sites[e.site].side,
                )
            });
            CardSkip::between(ends, gutters.tracks(scope), work)?
        } else {
            None
        };
        if ctx.card_profile == Some(CardGridGeometryProfile::Classic)
            && let Some(dir) = card_skip.and_then(CardSkip::classic_perimeter_direction)
        {
            for end in contacts {
                self.sites[end.site].perimeter_nudge = Some(dir);
            }
        }
        steps.push(self.leg(
            scope,
            Part {
                edge,
                from,
                to,
                labels: [spec.label, spec.start_label, spec.end_label],
                card_skip,
                loop_tier: 0,
                loop_runway: 0.0,
            },
        )?);
        steps[incoming..].reverse();
        self.paths[edge] = steps;
        Ok(())
    }

    fn order_card_skip_ports(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        for parts in &self.scopes {
            work.visit(parts.len() + 1)?;
            if !parts.iter().any(|part| part.card_skip.is_some()) {
                continue;
            }
            let mut traffic = [0usize; 4];
            for part in parts {
                work.visit(1)?;
                for end in [part.from, part.to].into_iter().filter(|end| end.inner) {
                    traffic[self.sites[end.site].side as usize] += 1;
                }
            }
            for part in parts {
                work.visit(1)?;
                if let Some(skip) = part.card_skip {
                    let faces = if self.sites[part.from.site].side.axis() == Axis::Horizontal {
                        [Side::Top, Side::Bottom]
                    } else {
                        [Side::Left, Side::Right]
                    };
                    // Seat the long edge outside the short branches on the side with fewer
                    // border continuations. Both ends need to agree before choosing their lanes.
                    if let Some(dir) =
                        skip.perimeter_direction(faces.map(|side| traffic[side as usize]))
                    {
                        for end in [part.from, part.to] {
                            self.sites[end.site].perimeter_nudge = Some(dir);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn tier_loops(
        &mut self,
        node_count: usize,
        classic_cards: bool,
        metrics: Metrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let mut loops = Vec::new();
        for parts in &mut self.scopes {
            loops.clear();
            for (index, part) in parts.iter().enumerate() {
                work.visit(1)?;
                let [a, b] = [self.sites[part.from.site], self.sites[part.to.site]];
                if a.owner == b.owner
                    && a.side == b.side
                    && !part.from.inner
                    && !part.to.inner
                    && (!classic_cards || a.owner < node_count)
                {
                    push(&mut loops, ((a.owner, a.side as u8), part.edge, index))?;
                }
            }
            work.charge_sort(loops.len())?;
            loops.sort_unstable();
            for cluster in loops
                .chunk_by(|a, b| a.0 == b.0)
                .filter(|cluster| cluster.len() > 1)
            {
                let mut runway = 0.0_f64;
                for &(_, _, index) in cluster {
                    work.visit(1)?;
                    let part = parts[index];
                    for end in [part.from, part.to] {
                        let site = self.sites[end.site];
                        runway = runway.max(metrics.terminal_lead(site.reach, site.runway));
                    }
                }
                for (tier, &(_, _, index)) in cluster.iter().enumerate() {
                    work.visit(1)?;
                    parts[index].loop_tier = tier;
                    parts[index].loop_runway = runway;
                }
            }
        }
        Ok(())
    }

    fn mark_straight_entries(
        &mut self,
        node_count: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let part = |slot: &Slot| self.scopes[slot.scope][slot.index];
        let dir = |s: Site, e: End| normal(s.side).1 * if e.inner { -1 } else { 1 };
        'paths: for path in &self.paths {
            work.visit(1)?;
            let [first, .., last] = path.as_slice() else {
                continue;
            };
            let (from, to) = (
                self.sites[part(first).from.site],
                self.sites[part(last).to.site],
            );
            let sign = normal(from.side).1;
            if from.owner >= node_count
                || to.owner >= node_count
                || from.side.axis() != Axis::Vertical
                || to.side != opposite(from.side)
                || (from.at.x - to.at.x).abs() > SNAP_EPS
                || (to.at.y - from.at.y) * sign as f64 <= 0.0
            {
                continue;
            }
            for slot in path {
                work.visit(1)?;
                let p = part(slot);
                for (end, s) in [(p.from, sign), (p.to, -sign)] {
                    let site = self.sites[end.site];
                    if site.side.axis() != Axis::Vertical
                        || dir(site, end) != s
                        || (site.owner >= node_count
                            && (site.preferred - from.at.x).abs() > SNAP_EPS)
                    {
                        continue 'paths;
                    }
                }
            }
            for slot in path {
                work.visit(1)?;
                let p = part(slot);
                for end in [p.from, p.to] {
                    let site = &mut self.sites[end.site];
                    if site.owner >= node_count && site.side == Side::Top {
                        site.straight = true;
                    }
                }
            }
        }
        Ok(())
    }
}

fn site_order(sites: &[Site], work: &mut Work<'_>) -> LayoutResult<Vec<usize>> {
    let mut indices = reserve_batch(sites.len(), work)?;
    indices.extend(
        sites
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.contact != Contact::JunctionCenter).then_some(i)),
    );
    sort_sites(sites, &mut indices, work)?;
    Ok(indices)
}

fn sort_sites(sites: &[Site], indices: &mut [usize], work: &mut Work<'_>) -> LayoutResult<()> {
    work.sort(indices, |&a, &b| {
        let (u, v) = (&sites[a], &sites[b]);
        (u.owner, u.side as u8)
            .cmp(&(v.owner, v.side as u8))
            .then_with(|| u.preferred.total_cmp(&v.preferred))
            .then_with(|| u.tie_preferred.total_cmp(&v.tie_preferred))
            .then(a.cmp(&b))
    })
}

fn native_card_pitch(options: &Options, marker_width: f64) -> f64 {
    options
        .spacing
        .port_pitch
        .max(marker_width)
        .max(track_spacing(options))
}

fn face_range(body: Rect, side: Side) -> [f64; 2] {
    let bounds = Bounds::of(body);
    [bounds.x, bounds.y][1 - normal(side).0]
}

fn card_face_insets(
    side: Side,
    marked: [f64; 4],
    [lo, hi]: [f64; 2],
    [face_lo, face_hi]: [f64; 2],
    pitch: f64,
) -> [f64; 2] {
    if marked[side as usize] == 0.0 {
        return [0.0; 2];
    }
    let [before, after] = if side.axis() == Axis::Vertical {
        [Side::Left, Side::Right]
    } else {
        [Side::Top, Side::Bottom]
    };
    let inset = |m: f64, margin: f64| {
        if m > 0.0 {
            (pitch.max(m) - margin).max(0.0)
        } else {
            0.0
        }
    };
    [
        inset(marked[before as usize], lo - face_lo),
        inset(marked[after as usize], face_hi - hi),
    ]
}

fn card_face_room(
    side: Side,
    marked: [f64; 4],
    [lo, hi]: [f64; 2],
    face: [f64; 2],
    slots: f64,
    pitch: f64,
) -> [f64; 2] {
    if marked[side as usize] == 0.0 {
        return [lo, hi];
    }
    let [b, a] = card_face_insets(side, marked, [lo, hi], face, pitch);
    let spare = (hi - lo - slots * pitch).max(0.0);
    let scale = if b + a > spare { spare / (b + a) } else { 1.0 };
    [b.mul_add(scale, lo), (-a).mul_add(scale, hi)]
}

#[derive(Clone, Copy)]
struct GroupSlots {
    range: [f64; 2],
    count: usize,
    pitch: f64,
    split: Option<(usize, f64, f64)>,
}

impl GroupSlots {
    fn beside(self, gap: (f64, f64), preferred: impl Iterator<Item = f64>) -> Self {
        let [lo, hi] = self.range;
        let (left_hi, right_lo) = (gap.0.min(hi), gap.1.max(lo));
        let cap = |avail: f64| {
            if avail < 0.0 {
                0
            } else if self.pitch > 0.0 {
                ((avail / self.pitch).floor() as usize)
                    .saturating_add(1)
                    .min(self.count)
            } else {
                self.count
            }
        };
        let (left, right) = (cap(left_hi - lo), cap(hi - right_lo));
        let want = preferred.filter(|&x| x < gap.0.midpoint(gap.1)).count();
        let split = if left == 0 && right == 0 {
            if left_hi - lo >= hi - right_lo {
                self.count
            } else {
                0
            }
        } else {
            want.max(self.count.saturating_sub(right)).min(left)
        };
        Self {
            split: Some((split, left_hi.max(lo), right_lo.min(hi))),
            ..self
        }
    }

    fn at(self, preferred: f64, rank: usize, last: f64) -> f64 {
        let [lo, hi] = self.range;
        let (lo, hi, count, rank) = match self.split {
            Some((split, left_hi, _)) if rank < split => (lo, left_hi, split, rank),
            Some((split, _, right_lo)) => (right_lo, hi, self.count - split, rank - split),
            None => (lo, hi, self.count, rank),
        };
        let span = count.saturating_sub(1) as f64;
        let pitch = self.pitch.min((hi - lo).max(0.0) / span.max(1.0));
        let high = hi - (span - rank as f64) * pitch;
        let low = if rank == 0 {
            lo
        } else {
            (last + pitch).max(lo)
        };
        let low = low.min(high);
        if low <= high {
            preferred.clamp(low, high)
        } else {
            preferred
        }
    }
}

struct Routing<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    drawing: &'a LayoutOutput,
    metrics: Metrics,
    options: &'a Options,
    card_profile: Option<CardGridGeometryProfile>,
}

impl Routing<'_> {
    fn native_cards(&self) -> bool {
        self.card_profile
            .is_some_and(CardGridGeometryProfile::is_native)
    }

    fn bounds(&self, scope: usize) -> Rect {
        self.drawing.groups.get(scope).map_or(
            Rect {
                width: self.drawing.bounds.width,
                height: self.drawing.bounds.height,
                ..Rect::default()
            },
            |g| g.rect,
        )
    }

    fn title(&self, group: usize) -> Option<Rect> {
        let at = self.drawing.groups.get(group)?.title_center?;
        let s = self.graph.groups[group].title?;
        Some(Rect {
            x: at.x - s.width / 2.0,
            y: at.y - s.height / 2.0,
            width: s.width,
            height: s.height,
        })
    }

    fn seat(&self, owner: usize, side: Side, inner: bool) -> [f64; 3] {
        let body = rect(self.drawing, owner);
        if let Some(node) = self.graph.nodes.get(owner) {
            return node_seat(node, body, side, self.graph.direction);
        }
        let trans = 1 - normal(side).0;
        let [lo, hi] = [Bounds::of(body).x, Bounds::of(body).y][trans];
        let inset = self
            .options
            .spacing
            .corner_clearance
            .max(self.metrics.separation)
            .min((hi - lo) / 2.0);
        let mut range = [lo + inset, hi - inset];
        if inner
            && matches!(side, Side::Left | Side::Right)
            && let Some(title) = self.title(owner - self.hierarchy.node_count)
        {
            let clear = self.metrics.separation;
            if is_top_title(self.graph.groups[owner - self.hierarchy.node_count].title_position) {
                range[0] = range[0].max(title.y + title.height + clear);
            } else {
                range[1] = range[1].min(title.y - clear);
            }
        }
        if range[0] > range[1] {
            range = [lo.midpoint(hi); 2];
        }
        [range[0], lo.midpoint(hi), range[1]]
    }

    fn border_title_gap(&self, owner: usize, side: Side, inner: bool) -> Option<(f64, f64)> {
        if !inner || owner < self.hierarchy.node_count || !matches!(side, Side::Top | Side::Bottom)
        {
            return None;
        }
        let id = owner - self.hierarchy.node_count;
        let title = self.title(id)?;
        if is_top_title(self.graph.groups[id].title_position) != (side == Side::Top) {
            return None;
        }
        let clear = self.metrics.separation;
        Some((title.x - clear, title.x + title.width + clear))
    }

    fn ports(
        &self,
        indices: &mut [usize],
        sites: &mut [Site],
        card_grid: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let mut cursor = 0;
        let mut card = None;
        let mut marked = [0.0_f64; 4];
        while cursor < indices.len() {
            let first = sites[indices[cursor]];
            let on_node = first.owner < self.hierarchy.node_count;
            let on_card = card_grid && on_node;
            if on_card && card != Some(first.owner) {
                card = Some(first.owner);
                marked.fill(0.0);
                for &i in &indices[cursor..] {
                    work.visit(1)?;
                    let s = sites[i];
                    if s.owner != first.owner {
                        break;
                    }
                    marked[s.side as usize] = marked[s.side as usize].max(s.port_width);
                }
            }
            let (mut next, mut inner, mut reach, mut marker_width, mut count) =
                (cursor, false, 0.0_f64, 0.0_f64, 0usize);
            while let Some(&i) = indices.get(next) {
                let s = sites[i];
                if next > cursor {
                    work.visit(1)?;
                    if s.owner != first.owner || s.side != first.side {
                        break;
                    }
                }
                inner |= s.needs_interior_clearance();
                reach = reach.max(s.marker.length);
                marker_width = marker_width.max(s.port_width);
                count += usize::from(s.offset.is_none());
                next += 1;
            }
            let body = rect(self.drawing, first.owner);
            let [lo, center, hi] = self.seat(first.owner, first.side, inner);
            let mut nest_card_face = on_card && first.scope != self.hierarchy.root();
            if on_card
                && self.card_profile != Some(CardGridGeometryProfile::Classic)
                && !nest_card_face
                && count > 1
                && (first.preferred - center).abs() > 1.0
            {
                work.visit(next - cursor)?;
                // Collinear branches approaching the same face from the same side need
                // depth-ordered seats even on an ungrouped card.
                nest_card_face = indices[cursor..next].iter().all(|&i| {
                    sites[i].offset.is_some()
                        || (sites[i].preferred - first.preferred).abs() <= SNAP_EPS
                });
            }
            if on_node && count >= 2 {
                work.visit(next - cursor)?;
                let nearest = indices[cursor..next]
                    .iter()
                    .filter_map(|&i| {
                        sites[i]
                            .offset
                            .is_none()
                            .then_some(sites[i].aligned_dist.map(|d| (d, sites[i].preferred)))
                            .flatten()
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                let mut nudged = false;
                if let Some((min_dist, min_pref)) = nearest {
                    work.visit(next - cursor)?;
                    for &i in &indices[cursor..next] {
                        let s = &mut sites[i];
                        if s.offset.is_none()
                            && let Some(dist) = s.aligned_dist
                            && dist > min_dist + 1.0
                            && (s.preferred - min_pref).abs() <= 1.0
                        {
                            let dir = s.perimeter_nudge.unwrap_or_else(|| {
                                if center <= cross(first.side, self.bounds(s.scope).center()) {
                                    1.0
                                } else {
                                    -1.0
                                }
                            });
                            s.preferred = center + dir * 2.0;
                            s.aligned_dist = None;
                            nudged = true;
                        }
                    }
                }
                if nudged || nest_card_face {
                    let turn = |s: Site| {
                        if s.preferred - center < -1.0 {
                            -1
                        } else if s.preferred - center > 1.0 {
                            1
                        } else {
                            0
                        }
                    };
                    work.sort(&mut indices[cursor..next], |&a, &b| {
                        let [u, v] = [sites[a], sites[b]];
                        let nested = if nest_card_face {
                            let [oa, ob] = [turn(u), turn(v)];
                            oa.cmp(&ob).then_with(|| match oa {
                                -1 => u.target_depth.total_cmp(&v.target_depth),
                                1 => v.target_depth.total_cmp(&u.target_depth),
                                _ => std::cmp::Ordering::Equal,
                            })
                        } else {
                            std::cmp::Ordering::Equal
                        };
                        nested
                            .then_with(|| u.preferred.total_cmp(&v.preferred))
                            .then_with(|| u.tie_preferred.total_cmp(&v.tie_preferred))
                            .then(a.cmp(&b))
                    })?;
                }
            }
            let (axis, sign) = normal(first.side);
            let bounds = Bounds::of(body);
            let [face_lo, face_hi] = [bounds.x, bounds.y][1 - axis];
            let face_center = face_lo.midpoint(face_hi);
            let span = count.saturating_sub(1) as f64;
            let marker_pitch = if on_card {
                marked[first.side as usize]
            } else if self.card_profile == Some(CardGridGeometryProfile::Classic) {
                0.0
            } else {
                marker_width
            };
            let measured_pitch = if self.native_cards() {
                native_card_pitch(self.options, marker_pitch)
            } else {
                self.options.spacing.port_pitch.max(marker_pitch)
            };
            let [lo, hi] = if on_card {
                card_face_room(
                    first.side,
                    marked,
                    [lo, hi],
                    [face_lo, face_hi],
                    span,
                    measured_pitch,
                )
            } else {
                [lo, hi]
            };
            let pitch = measured_pitch.min((hi - lo).max(0.0) / span.max(1.0));
            let mut anchored_start = None;
            if on_node && count >= 1 {
                work.visit(next - cursor)?;
                let (mut anchor, mut aligned_count, mut rank) = (None, 0usize, 0usize);
                for &i in &indices[cursor..next] {
                    let s = sites[i];
                    if s.offset.is_some() {
                        continue;
                    }
                    let target = if nest_card_face && s.aligned_dist.is_some() {
                        Some(s.preferred)
                    } else if (s.preferred - center).abs() <= 1.0 {
                        Some(center)
                    } else {
                        None
                    };
                    if let Some(t) = target {
                        anchor = Some((rank, t));
                        aligned_count += 1;
                    }
                    rank += 1;
                }
                if aligned_count == 1
                    && let Some((slot, target)) = anchor
                {
                    let cand = target - slot as f64 * pitch;
                    if cand >= lo && cand + span * pitch <= hi {
                        anchored_start = Some(cand);
                    }
                }
            }
            let start = anchored_start.unwrap_or_else(|| {
                (center - span * pitch / 2.0).clamp(lo, (hi - span * pitch).max(lo))
            });
            let mut group_slots = GroupSlots {
                range: [lo, hi],
                count,
                pitch: if self.card_profile == Some(CardGridGeometryProfile::Classic) {
                    self.options.spacing.port_pitch
                } else {
                    measured_pitch
                },
                split: None,
            };
            let title_gap = self.border_title_gap(first.owner, first.side, inner);
            if let Some(gap) = title_gap {
                work.visit(next - cursor)?;
                group_slots = group_slots.beside(
                    gap,
                    indices[cursor..next]
                        .iter()
                        .filter_map(|&i| sites[i].offset.is_none().then_some(sites[i].preferred)),
                );
            }
            let fixed_at = |offset| {
                let at = face_center + offset;
                if at < face_lo || at > face_hi {
                    Err(if on_node {
                        PRECISION
                    } else {
                        LayoutError::Unroutable("fixed grid group port lies outside its face")
                    })
                } else {
                    Ok(at)
                }
            };
            let fixed_count = next - cursor - count;
            let preserve_seat =
                fixed_count > 0 && self.card_profile != Some(CardGridGeometryProfile::Classic);
            let mut free_slots = if preserve_seat && count > 0 {
                let mut fixed = reserve_batch(fixed_count, work)?;
                for &i in &indices[cursor..next] {
                    work.visit(1)?;
                    if let Some(offset) = sites[i].offset {
                        fixed.push(fixed_at(offset)?);
                    }
                }
                Some(ports::FreeSlots::new(
                    [lo, hi],
                    title_gap,
                    fixed,
                    count,
                    measured_pitch,
                    work,
                )?)
            } else {
                None
            };
            let (mut rank, mut last) = (0usize, lo - pitch);
            for (ordinal, &i) in indices[cursor..next].iter().enumerate() {
                work.visit(1)?;
                let site = &mut sites[i];
                let cross = if let Some(offset) = site.offset {
                    fixed_at(offset)?
                } else {
                    let at = if first.owner >= self.hierarchy.node_count {
                        group_slots.at(site.preferred, rank, last)
                    } else {
                        start + rank as f64 * pitch
                    };
                    let at = match &mut free_slots {
                        Some(slots) => slots.seat(at, work)?,
                        None => at,
                    };
                    rank += 1;
                    last = at;
                    at
                };
                site.preserve_seat = preserve_seat;
                let mut along = [bounds.x, bounds.y][axis][usize::from(sign > 0)];
                if let Some(node) = self.graph.nodes.get(first.owner) {
                    let inset = node
                        .contour
                        .inset_at(node.size, first.side, cross - face_center);
                    if inset.is_finite() {
                        along -= sign as f64
                            * inset.clamp(0.0, [body.width, body.height][axis].max(0.0));
                    }
                }
                site.at = if axis == 0 {
                    Point { x: along, y: cross }
                } else {
                    Point { x: cross, y: along }
                };
                // Card marker runways are indexed per terminal. Extending a plain lead for
                // somebody else's marker can make it overshoot a narrow header bypass.
                site.reach = if self.native_cards() {
                    site.marker.length
                } else {
                    reach
                };
                site.lane = FaceLane {
                    ordinal,
                    degree: next - cursor,
                };
            }
            cursor = next;
        }
        Ok(())
    }

    fn lead(&self, site: Site, inside: bool) -> LayoutResult<(RoutePoint, Side)> {
        let side = if inside {
            opposite(site.side)
        } else {
            site.side
        };
        let bounds = Bounds::of(rect(self.drawing, site.owner));
        let (axis, sign) = normal(side);
        let face = [bounds.x, bounds.y][axis][usize::from(normal(site.side).1 > 0)];
        let mut at = [site.at.x, site.at.y];
        let sep = self.metrics.separation;
        let clearance = if inside && site.marker.length == 0.0 {
            self.card_profile
                .map_or(sep, |profile| profile.boundary_turn(sep))
        } else {
            sep
        };
        let d = (site.reach + clearance).max(site.runway);
        let next = if sign > 0 {
            (face + clearance).max(at[axis] + d)
        } else {
            (face - clearance).min(at[axis] - d)
        };
        let direction = sign as f64;
        checked_gap(at[axis] * direction, next * direction, d)?;
        at[axis] = next;
        Ok((knot(point(at), side.axis()), side))
    }

    fn align_card_side_exits(
        &self,
        plan: &mut Plan,
        routers: &mut Vec<Option<OrthoRouter>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let sep = self.metrics.separation;
        for (scope, parts) in plan.scopes.iter().enumerate() {
            work.visit(parts.len() + 1)?;
            for part in parts {
                let (card, exit) = match (part.from.inner, part.to.inner) {
                    (false, true) => (part.from, part.to),
                    (true, false) => (part.to, part.from),
                    _ => continue,
                };
                let (mut terminal, border) = (plan.sites[card.site], plan.sites[exit.site]);
                if terminal.owner >= self.hierarchy.node_count
                    || terminal.lane.degree != 1
                    || terminal.offset.is_some()
                    || terminal.marker.length > 0.0
                    || terminal.runway > 0.0
                    || terminal.side != border.side
                    || terminal.side.axis() != Axis::Horizontal
                    || border
                        .projected_contact
                        .is_none_or(|(site, _)| site != card.site)
                    || (border.at.x - terminal.at.x).abs() > self.metrics.margin()
                    || (border.at.y - terminal.at.y).abs() <= SNAP_EPS
                {
                    continue;
                }
                let [lo, _, hi] = self.seat(terminal.owner, terminal.side, false);
                let y = border.at.y;
                if y < lo + sep || y > hi - sep {
                    continue;
                }
                let body = rect(self.drawing, terminal.owner);
                let node = &self.graph.nodes[terminal.owner];
                let (_, sign) = normal(terminal.side);
                let contour = node
                    .contour
                    .inset_at(node.size, terminal.side, y - body.center().y);
                terminal.at.x = Bounds::of(body).x[usize::from(sign > 0)]
                    - sign as f64 * contour.clamp(0.0, body.width);
                terminal.at.y = y;
                let (a, b) = (self.lead(terminal, false)?.0, self.lead(border, true)?.0);
                if leaves(terminal.side, a, b)
                    && let Some(segment) = OrthoSegment::between(a, b)
                    && self
                        .scope_router(routers, scope, work)?
                        .channel(segment, Some(self.bounds(scope)), work)?
                        .is_some()
                {
                    plan.sites[card.site] = terminal;
                }
            }
        }
        Ok(())
    }

    fn walls(
        &self,
        scope: usize,
        title_inset: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Rect>> {
        let items = &self.hierarchy.scopes[scope].items;
        work.charge(items.len() + 1)?;
        let mut walls = reserved(items.len() + 1)?;
        for &item in items {
            work.visit(1)?;
            walls.push(rect(self.drawing, item));
        }
        if let Some(title) = self.title(scope) {
            walls.push(Rect {
                x: title.x - title_inset,
                y: title.y - title_inset,
                width: title.width + 2.0 * title_inset,
                height: title.height + 2.0 * title_inset,
            });
        }
        Ok(walls)
    }

    fn router(
        &self,
        scope: usize,
        title_inset: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<OrthoRouter> {
        let sep = self.metrics.separation;
        let clearance = self
            .card_profile
            .map_or(sep / 2.0, |profile| profile.node_clearance(sep));
        let mut router = OrthoRouter::with_node_clearance(
            &self.walls(scope, title_inset, work)?,
            clearance,
            self.options.caps.max_ortho_grid_nodes,
            work,
        )?;
        if self.native_cards() {
            router.set_trail_spacing(crate::card_grid::track_spacing(self.options));
        }
        Ok(router)
    }

    fn scope_router<'a>(
        &self,
        routers: &'a mut Vec<Option<OrthoRouter>>,
        scope: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<&'a OrthoRouter> {
        if routers.is_empty() {
            work.charge(self.hierarchy.scopes.len())?;
            *routers = reserved(self.hierarchy.scopes.len())?;
            routers.resize_with(self.hierarchy.scopes.len(), || None);
        }
        if routers[scope].is_none() {
            routers[scope] = Some(self.router(scope, 0.0, work)?);
        }
        Ok(routers[scope].as_ref().unwrap())
    }

    /// An occluded horizontal Architecture terminal can try an open perpendicular group perimeter.
    fn prefer_terminal_perimeter(
        &self,
        plan: &mut Plan,
        group_sites: &[usize],
        routers: &mut Vec<Option<OrthoRouter>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let h = self.hierarchy;
        let sep = self.metrics.separation;
        let (mut face_uses, mut changed) = (Vec::new(), false);
        for path in &plan.paths {
            work.visit(1)?;
            let [first, .., last] = path.as_slice() else {
                continue;
            };
            let (first, last) = (
                plan.scopes[first.scope][first.index],
                plan.scopes[last.scope][last.index],
            );
            let terminals = [plan.sites[first.from.site], plan.sites[last.to.site]];
            if terminals[0].scope == terminals[1].scope
                || terminals.iter().any(|s| s.owner >= h.node_count)
            {
                continue;
            }
            for (site, border) in terminals.into_iter().zip([first.to.site, last.from.site]) {
                work.visit(1)?;
                let (portal, scope) = (plan.sites[border], site.scope);
                if scope == h.root()
                    || portal.owner != h.node_count + scope
                    || portal.side != site.side
                    || site.side.axis() != Axis::Horizontal
                    || h.scopes[scope].items.len() < 2
                {
                    continue;
                }
                let frame = self.bounds(scope);
                let bounds = Bounds::of(frame);
                let (lead, _) = self.lead(site, false)?;
                let (_, sign) = normal(site.side);
                let face = bounds.x[usize::from(sign > 0)];
                if (face - lead.x) * sign as f64 <= 0.0 {
                    continue;
                }
                let Some(straight) = OrthoSegment::between(
                    lead,
                    knot(Point { x: face, y: lead.y }, Axis::Horizontal),
                ) else {
                    continue;
                };
                if face_uses.is_empty() {
                    work.charge(self.graph.groups.len())?;
                    face_uses = filled(self.graph.groups.len(), [0usize; 4])?;
                    for &i in group_sites {
                        work.visit(1)?;
                        let s = plan.sites[i];
                        face_uses[s.owner - h.node_count][s.side as usize] += 1;
                    }
                }
                if face_uses[scope][portal.side as usize] < 2
                    || self
                        .scope_router(routers, scope, work)?
                        .channel(straight, Some(frame), work)?
                        .is_some()
                {
                    continue;
                }
                let parent = Bounds::of(self.bounds(portal.scope));
                let nearer = if lead.y <= frame.center().y {
                    Side::Top
                } else {
                    Side::Bottom
                };
                for side in [nearer, opposite(nearer)] {
                    if face_uses[scope][side as usize] != 0
                        || self.border_title_gap(portal.owner, side, true).is_some()
                    {
                        continue;
                    }
                    let [lo, _, hi] = self.seat(portal.owner, side, true);
                    let (_, sign) = normal(side);
                    let y = bounds.y[usize::from(sign > 0)];
                    if !(lo..=hi).contains(&lead.x) || (y - lead.y) * sign as f64 <= sep {
                        continue;
                    }
                    let contact = Point { x: lead.x, y };
                    let Some(perim) = OrthoSegment::between(lead, knot(contact, Axis::Vertical))
                    else {
                        continue;
                    };
                    if self
                        .scope_router(routers, scope, work)?
                        .channel(perim, Some(frame), work)?
                        .is_none()
                    {
                        continue;
                    }
                    let outside = Point {
                        y: y + sign as f64 * sep,
                        ..contact
                    };
                    if !self
                        .scope_router(routers, portal.scope, work)?
                        .area_is_clear(
                            Bounds::between(contact, outside),
                            parent,
                            Some(frame),
                            work,
                        )?
                    {
                        continue;
                    }
                    let portal = &mut plan.sites[border];
                    face_uses[scope][portal.side as usize] -= 1;
                    face_uses[scope][side as usize] += 1;
                    portal.side = side;
                    portal.preferred = lead.x;
                    portal.tie_preferred = lead.x;
                    changed = true;
                    break;
                }
            }
        }
        Ok(changed)
    }
}

fn copy_points(points: &[RoutePoint]) -> LayoutResult<Vec<RoutePoint>> {
    let mut out = reserved(points.len())?;
    out.extend_from_slice(points);
    Ok(out)
}

fn knot(at: Point, axis: Axis) -> RoutePoint {
    RoutePoint::new(at.x, at.y, axis)
}

fn position(at: RoutePoint) -> Point {
    Point { x: at.x, y: at.y }
}

fn leaves(side: Side, from: RoutePoint, toward: RoutePoint) -> bool {
    let (axis, sign) = normal(side);
    [toward.x - from.x, toward.y - from.y][axis] * sign as f64 >= 0.0
}

pub(crate) fn clear(
    router: &OrthoRouter,
    path: &[RoutePoint],
    bounds: Rect,
    sides: [Side; 2],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(path.len())?;
    if path.len() < 2 {
        return Ok(false);
    }
    let last = path.len() - 1;
    for (start, side) in [(0, sides[0]), (last, sides[1])] {
        let next = if start == 0 {
            path.iter().find(|&&p| position(p) != position(path[start]))
        } else {
            path.iter()
                .rev()
                .find(|&&p| position(p) != position(path[start]))
        };
        if next.is_none_or(|&n| !leaves(side, path[start], n)) {
            return Ok(false);
        }
    }
    for leg in path.windows(2) {
        if position(leg[0]) != position(leg[1]) {
            let Some(seg) = OrthoSegment::between(leg[0], leg[1]) else {
                return Ok(false);
            };
            if router.channel(seg, Some(bounds), work)?.is_none() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn dogleg(a: RoutePoint, b: RoutePoint, axis: Axis, value: f64) -> [RoutePoint; 4] {
    let (p, q) = match axis {
        Axis::Horizontal => (
            RoutePoint::new(value, a.y, axis),
            RoutePoint::new(value, b.y, Axis::Vertical),
        ),
        Axis::Vertical => (
            RoutePoint::new(a.x, value, axis),
            RoutePoint::new(b.x, value, Axis::Horizontal),
        ),
    };
    [a, p, q, b]
}

fn fan_channel(
    router: &OrthoRouter,
    [start, end]: [(RoutePoint, Side); 2],
    lanes: [FaceLane; 2],
    bounds: Rect,
    work: &mut Work<'_>,
) -> LayoutResult<Option<[RoutePoint; 4]>> {
    let hub = usize::from(lanes[1].degree > lanes[0].degree);
    let lane = lanes[hub];
    if lane.degree < crate::ortho::comb::MIN_DEGREE || start.1 != opposite(end.1) {
        return Ok(None);
    }
    let [(from, side), (to, _)] = if hub == 0 { [start, end] } else { [end, start] };
    if !leaves(side, from, to) || cross(side, position(from)) == cross(side, position(to)) {
        return Ok(None);
    }
    let (a, b) = if side.axis() == Axis::Horizontal {
        (from.x, to.x)
    } else {
        (from.y, to.y)
    };
    if a == b {
        return Ok(None);
    }
    let ord = if cross(side, position(to)) < cross(side, position(from)) {
        lane.ordinal + 1
    } else {
        lane.degree - lane.ordinal
    };
    let track = (b - a).mul_add(ord as f64 / (lane.degree as f64 + 1.0), a);
    let path = dogleg(start.0, end.0, side.axis(), track);
    Ok(clear(router, &path, bounds, [start.1, end.1], work)?.then_some(path))
}

fn caption_corridors(
    plan: &Plan,
    node_count: usize,
    metrics: Metrics,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<[Option<f64>; 4]>> {
    work.charge(node_count)?;
    let mut corridors = filled(node_count, [None::<f64>; 4])?;
    for part in plan.scopes.iter().flatten() {
        work.visit(1)?;
        let Some(label) = part.labels[0] else {
            continue;
        };
        let [a, b] = [plan.sites[part.from.site], plan.sites[part.to.site]];
        if a.owner >= node_count
            || b.owner >= node_count
            || a.side != opposite(b.side)
            || cross(a.side, a.at) != cross(a.side, b.at)
        {
            continue;
        }
        for [leaf, hub] in [[a, b], [b, a]] {
            if hub.lane.degree >= 3 && leaf.lane.degree == 1 {
                let (axis, sign) = normal(leaf.side);
                let needed = [leaf.at.x, leaf.at.y][axis] * sign as f64
                    + metrics.fan_caption_run([label.width, label.height][axis]);
                let slot = &mut corridors[hub.owner][hub.side as usize];
                *slot = Some(slot.map_or(needed, |old| old.max(needed)));
            }
        }
    }
    Ok(corridors)
}

fn beside_fan_caption(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    sites: [Site; 2],
    corridors: &[[Option<f64>; 4]],
    lanes: &LaneUse,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [a, b] = sites;
    if a.side != opposite(b.side) || cross(a.side, a.at) == cross(a.side, b.at) {
        return Ok(None);
    }
    let hub = usize::from(b.lane.degree > a.lane.degree);
    let Some(res) = corridors
        .get(sites[hub].owner)
        .and_then(|s| s[sites[hub].side as usize])
    else {
        return Ok(None);
    };
    let (first, last) = (span.leads[0].0, span.leads[1].0);
    let leaf = sites[1 - hub];
    let (axis, sign) = normal(leaf.side);
    let along = |p: RoutePoint| [p.x, p.y][axis] * sign as f64;
    let [lo, hi] = if hub == 1 {
        [along(first), along(last)]
    } else {
        [along(last), along(first)]
    };
    let base = lo.max(res);
    for track in [base, base + lanes.spacing(), base + 2.0 * lanes.spacing()] {
        if track > hi {
            break;
        }
        let path = dogleg(first, last, leaf.side.axis(), track * sign as f64);
        if lanes.vacant(&path, work)? && span.is_clear(router, &path, work)? {
            return Ok(Some(copy_points(&path)?));
        }
    }
    Ok(None)
}

fn span(
    router: &mut OrthoRouter,
    span: GutterSpan<'_>,
    separation: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let ([a, b], sides) = ([start.0, end.0], span.sides());
    if (position(a) != position(b) || start.1 == opposite(end.1))
        && let Some(path) = router.route(span.request(), work)?
    {
        return Ok(Some(path));
    }
    if position(a) == position(b) {
        if start.1 == opposite(end.1) {
            return Ok(None);
        }
        return turn_at_shared_lead(router, span, separation, work);
    }
    let Bounds { x, y } = Bounds::of(span.bounds);
    for (axis, values) in [
        (Axis::Horizontal, [a.x.midpoint(b.x), a.x, b.x, x[0], x[1]]),
        (Axis::Vertical, [a.y.midpoint(b.y), a.y, b.y, y[0], y[1]]),
    ] {
        for value in values {
            let path = dogleg(a, b, axis, value);
            if clear(router, &path, span.bounds, sides, work)?
                && simple_candidate(&path, span.contacts)
            {
                return Ok(Some(copy_points(&path)?));
            }
        }
    }
    Ok(None)
}

fn turn_at_shared_lead(
    router: &OrthoRouter,
    span: GutterSpan<'_>,
    size: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    for bend in [size, -size] {
        let path = square_turn(span.leads[0], bend, size);
        if clear(router, &path, span.bounds, span.sides(), work)?
            && span.clears_runways(&path, work)?
        {
            return Ok(Some(copy_points(&path)?));
        }
    }
    Ok(None)
}

fn square_turn((start, face): (RoutePoint, Side), bend: f64, size: f64) -> [RoutePoint; 5] {
    let (axis, sign) = normal(face);
    let origin = [start.x, start.y];
    let mut side = origin;
    side[1 - axis] += bend;
    let mut corner = side;
    corner[axis] += sign as f64 * size;
    let mut outer = corner;
    outer[1 - axis] = origin[1 - axis];
    [
        start,
        knot(point(side), Axis::Horizontal),
        knot(point(corner), Axis::Horizontal),
        knot(point(outer), Axis::Horizontal),
        start,
    ]
}

fn add_point(points: &mut Vec<RoutePoint>, mut next: RoutePoint) {
    if let Some(last) = points.last_mut() {
        if position(*last) == position(next) {
            return;
        }
        next.axis = if last.x == next.x {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        if points.len() == 1 {
            points[0].axis = next.axis;
        }
    }
    points.push(next);
}

fn snap_collinear_sites(
    ctx: &Routing<'_>,
    sites: &mut [Site],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let fits = |site: Site, cand: f64| {
        let trans = 1 - normal(site.side).0;
        let (body, scope) = (
            Bounds::of(rect(ctx.drawing, site.owner)),
            Bounds::of(ctx.bounds(site.scope)),
        );
        let ([flo, fhi], [slo, shi]) = ([body.x, body.y][trans], [scope.x, scope.y][trans]);
        cand >= flo.max(slo) && cand <= fhi.min(shi)
    };
    for axis in [Axis::Vertical, Axis::Horizontal] {
        let mut indices = reserve_batch(sites.len(), work)?;
        for (i, s) in sites.iter().enumerate() {
            work.visit(1)?;
            if s.side.axis() == axis && s.contact != Contact::JunctionCenter {
                indices.push(i);
            }
        }
        if indices.len() < 2 {
            continue;
        }
        work.charge_sort(indices.len())?;
        indices.sort_unstable_by(|&a, &b| {
            cross(sites[a].side, sites[a].at)
                .total_cmp(&cross(sites[b].side, sites[b].at))
                .then(a.cmp(&b))
        });
        let mut anchor = cross(sites[indices[0]].side, sites[indices[0]].at);
        for &i in &indices[1..] {
            work.visit(1)?;
            let v = cross(sites[i].side, sites[i].at);
            if !sites[i].preserve_seat && (v - anchor).abs() <= SNAP_EPS && fits(sites[i], anchor) {
                if axis == Axis::Vertical {
                    sites[i].at.x = anchor;
                } else {
                    sites[i].at.y = anchor;
                }
            } else {
                anchor = v;
            }
        }
    }
    Ok(())
}

pub(crate) enum Gutters<'a> {
    Architecture(&'a [Vec<f64>; 2], &'a [[Option<GroupPortAnchor>; 2]]),
    CardGrid {
        tracks: &'a [[Vec<f64>; 2]],
        profile: CardGridGeometryProfile,
        edge_order: &'a [usize],
        congested: &'a mut Option<(usize, usize)>,
    },
}

impl Gutters<'_> {
    fn tracks(&self, scope: usize) -> [&[f64]; 2] {
        match *self {
            Self::Architecture(axes, _) => axes,
            Self::CardGrid { tracks, .. } => &tracks[scope],
        }
        .each_ref()
        .map(Vec::as_slice)
    }

    fn congested(&mut self, scope: usize, routes: usize) {
        if let Self::CardGrid { congested, .. } = self {
            **congested = Some((scope, routes));
        }
    }
}

fn adapt_auto_titles(
    graph: &Graph,
    sites: &[Site],
    indices: &[usize],
    [inset, clear]: [f64; 2],
    options: &Options,
    drawing: &mut LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.visit(indices.len())?;
    let mut top_faces = indices
        .chunk_by(|&a, &b| (sites[a].owner, sites[a].side) == (sites[b].owner, sites[b].side))
        .filter(|face| sites[face[0]].side == Side::Top)
        .peekable();
    for (group_id, (spec, geom)) in graph.groups.iter().zip(&mut drawing.groups).enumerate() {
        work.visit(1)?;
        let owner = graph.nodes.len() + group_id;
        let face = top_faces
            .next_if(|f| sites[f[0]].owner == owner)
            .unwrap_or_default();
        let (Some(title), Some(current)) = (spec.title, geom.title_center) else {
            continue;
        };
        if spec.title_position != TitlePosition::TopAuto {
            continue;
        }
        let left = geom.rect.x + inset + title.width / 2.0;
        let right = (geom.rect.x + geom.rect.width - inset - title.width / 2.0).max(left);
        let candidates = [left, right, geom.rect.center().x.clamp(left, right)];
        let (x0, x1) = (geom.rect.x, geom.rect.x + geom.rect.width);
        let inset = options
            .spacing
            .corner_clearance
            .max(clear)
            .min((x1 - x0) / 2.0);
        work.visit(face.len())?;
        let slots = GroupSlots {
            range: [x0 + inset, x1 - inset],
            count: face.iter().filter(|&&i| sites[i].offset.is_none()).count(),
            pitch: options.spacing.port_pitch,
            split: None,
        };
        let seats = if face.iter().any(|&i| sites[i].straight) {
            let pref = || {
                face.iter()
                    .filter_map(|&i| sites[i].offset.is_none().then_some(sites[i].preferred))
            };
            work.visit(face.len() * candidates.len())?;
            Some(candidates.map(|x| {
                let start = x - title.width / 2.0;
                slots.beside((start - clear, start + title.width + clear), pref())
            }))
        } else {
            None
        };
        let (mut scores, mut natural, mut last, mut rank) = (
            [(0usize, 0usize, 0.0_f64); 3],
            slots.range[0],
            [slots.range[0]; 3],
            0,
        );
        let (half, face_center) = (title.width / 2.0 + clear, geom.rect.center().x);
        for &i in face {
            work.visit(1)?;
            let s = sites[i];
            let at = s.offset.map_or_else(
                || {
                    natural = slots.at(s.preferred, rank, natural);
                    natural
                },
                |off| face_center + off,
            );
            for (idx, (detours, hits, shift)) in scores.iter_mut().enumerate() {
                if let Some(seats) = seats
                    && s.offset.is_none()
                {
                    last[idx] = seats[idx].at(s.preferred, rank, last[idx]);
                    let blocked = (s.preferred - candidates[idx]).abs() + SNAP_EPS < half;
                    *detours += usize::from(
                        s.straight && (blocked || (last[idx] - s.preferred).abs() > SNAP_EPS),
                    );
                }
                let shortfall = half - (at - candidates[idx]).abs();
                if shortfall > 0.0 {
                    *hits += 1;
                    *shift += shortfall;
                }
            }
            rank += usize::from(s.offset.is_none());
        }
        let best = candidates
            .into_iter()
            .zip(scores)
            .min_by(|(_, a), (_, b)| {
                a.0.cmp(&b.0)
                    .then(a.1.cmp(&b.1))
                    .then_with(|| a.2.total_cmp(&b.2))
            })
            .expect("three title anchors")
            .0;
        geom.title_center = Some(Point { x: best, ..current });
    }
    Ok(())
}

/// Route against a scope's walls and use its placement gutters when visibility is exhausted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    graph: &Graph,
    hierarchy: &Hierarchy,
    edges: &[ProjectedPorts],
    borders: &BorderPlan,
    metrics: Metrics,
    options: &Options,
    drawing: &mut LayoutOutput,
    mut gutters: Gutters<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<JunctionWires>> {
    let (card_profile, edge_order) = match &gutters {
        Gutters::CardGrid {
            profile,
            edge_order,
            ..
        } => (Some(*profile), *edge_order),
        Gutters::Architecture(..) => (None, &[][..]),
    };
    let card_grid = matches!(gutters, Gutters::CardGrid { .. });
    let classic_cards = card_profile == Some(CardGridGeometryProfile::Classic);
    let native_cards = card_profile.is_some_and(CardGridGeometryProfile::is_native);
    let boundary_channels = card_grid && !graph.groups.is_empty();
    let architecture_channels = matches!(gutters, Gutters::Architecture(..));
    let mut plan = {
        let ctx = Routing {
            graph,
            hierarchy,
            drawing,
            metrics,
            options,
            card_profile,
        };
        let mut plan = Plan::new(&ctx, work)?;
        for i in 0..edges.len() {
            work.visit(1)?;
            let index = edge_order.get(i).copied().unwrap_or(i);
            plan.edge(
                &ctx,
                edges[index],
                borders.edges[index],
                index,
                &gutters,
                work,
            )?;
        }
        if native_cards {
            plan.order_card_skip_ports(work)?;
        }
        plan
    };
    let mut indices = site_order(&plan.sites, work)?;
    let mut group_start = 0;
    let adapt_titles = options.group_policy.adaptive_title_clearance && {
        work.visit(graph.groups.len())?;
        graph
            .groups
            .iter()
            .any(|g| g.title_position == TitlePosition::TopAuto && g.title.is_some())
    };
    if adapt_titles || boundary_channels || architecture_channels {
        work.visit(indices.len().max(1).ilog2() as usize + 1)?;
        group_start = indices.partition_point(|&i| plan.sites[i].owner < hierarchy.node_count);
        Routing {
            graph,
            hierarchy,
            drawing,
            metrics,
            options,
            card_profile,
        }
        .ports(
            &mut indices[..group_start],
            &mut plan.sites,
            card_grid,
            work,
        )?;
        if boundary_channels {
            let groups = &mut indices[group_start..];
            let mut changed = false;
            for &i in groups.iter() {
                work.visit(1)?;
                let site = plan.sites[i];
                if let Some((terminal, [lo, hi])) = site.projected_contact
                    && lo <= hi
                {
                    let pref = cross(site.side, plan.sites[terminal].at).clamp(lo, hi);
                    changed |= pref != site.preferred;
                    plan.sites[i].preferred = pref;
                }
            }
            if changed {
                sort_sites(&plan.sites, groups, work)?;
            }
        }
    }
    if adapt_titles {
        plan.mark_straight_entries(hierarchy.node_count, work)?;
        let inset = if native_cards {
            crate::card_grid::TITLE_INSET
        } else if card_grid {
            metrics.margin()
        } else {
            metrics.title_inset()
        };
        adapt_auto_titles(
            graph,
            &plan.sites,
            &indices[group_start..],
            [inset, metrics.separation],
            options,
            drawing,
            work,
        )?;
    }
    let ctx = Routing {
        graph,
        hierarchy,
        drawing,
        metrics,
        options,
        card_profile,
    };
    let mut scope_routers = Vec::new();
    if architecture_channels
        && group_start < indices.len()
        && ctx.prefer_terminal_perimeter(
            &mut plan,
            &indices[group_start..],
            &mut scope_routers,
            work,
        )?
    {
        sort_sites(&plan.sites, &mut indices[group_start..], work)?;
    }
    ctx.ports(
        &mut indices[group_start..],
        &mut plan.sites,
        card_grid,
        work,
    )?;
    if native_cards && boundary_channels {
        ctx.align_card_side_exits(&mut plan, &mut scope_routers, work)?;
    }
    snap_collinear_sites(&ctx, &mut plan.sites, work)?;
    plan.tier_loops(hierarchy.node_count, classic_cards, metrics, work)?;
    let caption_corridors = if architecture_channels {
        caption_corridors(&plan, hierarchy.node_count, metrics, work)?
    } else {
        Vec::new()
    };
    let mut routed = reserve_batch(plan.scopes.len(), work)?;
    let mut has_captions = false;
    for (scope, parts) in plan.scopes.iter().enumerate() {
        work.visit(1)?;
        let mut routes = reserve_batch::<Vec<RoutePoint>>(parts.len(), work)?;
        if !parts.is_empty() {
            let check_runways = if architecture_channels {
                work.visit(parts.len())?;
                parts
                    .iter()
                    .any(|part| same_loop_contact(part, &plan.sites).is_some())
            } else {
                card_grid
            };
            let router = match scope_routers.get_mut(scope).and_then(Option::take) {
                Some(r) => r,
                None => ctx.router(scope, 0.0, work)?,
            };
            let mut rounded_router = (native_cards
                && options.routing == crate::RoutingStyle::Curved
                && ctx.title(scope).is_some())
            .then(|| {
                ctx.router(scope, ROUNDED_TITLE_INSET, work)
                    .map(|router| (router, 0))
            })
            .transpose()?;
            let mut sr = ScopeRouter {
                ctx: &ctx,
                is_group: scope != hierarchy.root(),
                bounds: ctx.bounds(scope),
                tracks: gutters.tracks(scope),
                card_grid,
                architecture_channels,
                caption_corridors: &caption_corridors,
                runways: check_runways
                    .then(|| runways::Runways::new(parts, &plan.sites, !classic_cards, work))
                    .transpose()?,
                router,
                lanes: LaneUse::new(crate::card_grid::track_spacing(options))
                    .allowing_grid_roundoff(native_cards),
                recorded: 0,
            };
            if native_cards {
                sr.lanes.reserve_leads(&ctx, parts, &plan.sites, work)?;
            }
            let mut order = if architecture_channels {
                gutters::fan_order(parts, &plan.sites, work)?
            } else {
                Vec::new()
            };
            for index in 0..parts.len() {
                work.visit(1)?;
                let part = &parts[order.get(index).copied().unwrap_or(index)];
                has_captions |= part.labels.iter().any(Option::is_some);
                sr.lanes.set_active_edge(Some(part.edge));
                let points = match sr.route_part_with_title_clearance(
                    part,
                    &plan.sites,
                    &routes,
                    rounded_router.as_mut(),
                    work,
                ) {
                    Ok(points) => {
                        sr.lanes.set_active_edge(None);
                        points
                    }
                    Err(error) => {
                        sr.lanes.set_active_edge(None);
                        if native_cards && (error == NO_CARD_LANE || error == NO_GRID_CHANNEL) {
                            gutters.congested(scope, parts.len());
                        }
                        return Err(error);
                    }
                };
                if card_grid || architecture_channels {
                    match same_loop_contact(part, &plan.sites) {
                        Some(_) if classic_cards => {
                            sr.lanes.record(&points[1..points.len() - 1], work)?
                        }
                        Some(contact) => sr.lanes.record_loop(&points, contact, work)?,
                        None => sr.lanes.record(&points, work)?,
                    }
                }
                routes.push(points);
            }
            // Slots in the stitch plan and junction wires stay in input order.
            for index in 0..order.len() {
                work.visit(1)?;
                while order[index] != index {
                    work.visit(1)?;
                    let target = order[index];
                    routes.swap(index, target);
                    order.swap(index, target);
                }
            }
        }
        routed.push(routes);
    }
    let mut routes = reserve_batch(edges.len(), work)?;
    let mut stitches = Vec::new();
    let mut stitched_lanes =
        LaneUse::new(crate::card_grid::track_spacing(options)).allowing_grid_roundoff(true);
    for (index, (steps, &(_, sides))) in plan.paths.iter().zip(edges).enumerate() {
        work.visit(1)?;
        let mut points = Vec::<RoutePoint>::new();
        for step in steps {
            let route = &routed[step.scope][step.index];
            let mut first = 0;
            work.charge(route.len())?;
            points
                .try_reserve(route.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            if let Some(prev) = points.last() {
                if Some(position(*prev)) != route.first().copied().map(position) {
                    return Err(LayoutError::InvalidInput("discontinuous grid group route"));
                }
                let site = plan.sites[plan.scopes[step.scope][step.index].from.site];
                push(
                    &mut stitches,
                    BorderStitch {
                        edge: EdgeId(index as u32),
                        point: points.len() - 1,
                        group: GroupId((site.owner - hierarchy.node_count) as u32),
                        side: site.side,
                    },
                )?;
                first = 1;
            }
            points.extend_from_slice(&route[first..]);
        }
        if native_cards {
            let fixed_loop = match steps.as_slice() {
                [step] => same_loop_contact(&plan.scopes[step.scope][step.index], &plan.sites),
                _ => None,
            };
            let conflict = match fixed_loop {
                Some(contact) => stitched_lanes.loop_conflict(&points, contact, work)?,
                None => stitched_lanes.first_conflict(&points, work)?,
            };
            if let Some(conflict) = conflict {
                // A straight shaft can be split across a stitch. Reflow where its
                // overlapping interval lies, even when neither split leg was long enough
                // to contest a lane by itself.
                for step in steps {
                    let part = &routed[step.scope][step.index];
                    work.visit(part.len())?;
                    let belongs = part.windows(2).any(|pair| {
                        OrthoSegment::between(pair[0], pair[1]).is_some_and(|run| {
                            run.axis == conflict.axis
                                && run.fixed == conflict.fixed
                                && conflict.min.midpoint(conflict.max) >= run.min
                                && conflict.min.midpoint(conflict.max) <= run.max
                        })
                    });
                    if belongs {
                        gutters.congested(step.scope, plan.scopes[step.scope].len());
                        break;
                    }
                }
                return Err(NO_CARD_LANE);
            }
            if let Some(contact) = fixed_loop {
                stitched_lanes.record_loop(&points, contact, work)?;
            } else {
                stitched_lanes.record(&points, work)?;
            }
        }
        routes.push(EdgeGeometry {
            points,
            ports: (sides[0], sides[1]),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        });
    }
    work.charge(plan.junction_wires.len())?;
    let mut junction_wires = reserved(plan.junction_wires.len())?;
    for &(edge, slots) in &plan.junction_wires {
        work.visit(1)?;
        junction_wires.push(JunctionWires {
            edge,
            points: slots.map(|s| {
                s.map_or_else(Vec::new, |s| std::mem::take(&mut routed[s.scope][s.index]))
            }),
        });
    }
    drop(routed);
    if has_captions {
        captions::place(&ctx, &plan, &mut routes, &junction_wires, card_grid, work)?;
    }
    drawing.edges = routes;
    drawing.border_stitches = stitches;
    let origin = normalize(graph, drawing, work)?;
    for p in junction_wires
        .iter_mut()
        .flat_map(|w| w.points.iter_mut())
        .flatten()
    {
        work.visit(1)?;
        p.x -= origin.x;
        p.y -= origin.y;
    }
    if architecture_channels
        && options.bus_routing
        && options.routing == crate::RoutingStyle::Orthogonal
        && edges.len() >= crate::ortho::comb::MIN_DEGREE
    {
        let ctx = Routing {
            graph,
            hierarchy,
            drawing,
            metrics,
            options,
            card_profile,
        };
        for (edge, points) in comb::plan(&ctx, &plan, origin, work)? {
            drawing.edges[edge].points = points;
            drawing.edges[edge].shared_bus = true;
        }
    }
    let mut truncated = reserve_batch(borders.truncated.len(), work)?;
    truncated.extend_from_slice(&borders.truncated);
    drawing.truncated_routes = truncated;
    Ok(junction_wires)
}

struct ScopeRouter<'a> {
    ctx: &'a Routing<'a>,
    is_group: bool,
    bounds: Rect,
    tracks: [&'a [f64]; 2],
    card_grid: bool,
    architecture_channels: bool,
    caption_corridors: &'a [[Option<f64>; 4]],
    runways: Option<runways::Runways>,
    router: OrthoRouter,
    lanes: LaneUse,
    recorded: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct LoopContact {
    owner: usize,
    side: Side,
    at: Point,
}

fn same_loop_contact(part: &Part, sites: &[Site]) -> Option<LoopContact> {
    let [a, b] = [sites[part.from.site], sites[part.to.site]];
    (a.owner == b.owner && a.side == b.side && a.at == b.at && !part.from.inner && !part.to.inner)
        .then_some(LoopContact {
            owner: a.owner,
            side: a.side,
            at: a.at,
        })
}

fn inset_bounds(frame: Rect, inset: f64, leads: [RoutePoint; 2]) -> Rect {
    if inset <= 0.0 {
        return frame;
    }
    let right = frame.x + frame.width;
    let bottom = frame.y + frame.height;
    let x0 = (frame.x + inset)
        .min(leads[0].x)
        .min(leads[1].x)
        .max(frame.x);
    let y0 = (frame.y + inset)
        .min(leads[0].y)
        .min(leads[1].y)
        .max(frame.y);
    let x1 = (right - inset).max(leads[0].x).max(leads[1].x).min(right);
    let y1 = (bottom - inset).max(leads[0].y).max(leads[1].y).min(bottom);
    Rect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

impl ScopeRouter<'_> {
    fn route_part_with_title_clearance(
        &mut self,
        part: &Part,
        sites: &[Site],
        routes: &[Vec<RoutePoint>],
        rounded_router: Option<&mut (OrthoRouter, usize)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<RoutePoint>> {
        if let Some((router, recorded)) = rounded_router {
            std::mem::swap(&mut self.router, router);
            std::mem::swap(&mut self.recorded, recorded);
            let preferred = self.route_part(part, sites, routes, work);
            std::mem::swap(&mut self.router, router);
            std::mem::swap(&mut self.recorded, recorded);
            if !matches!(preferred, Err(LayoutError::Unroutable(_))) {
                return preferred;
            }
        }
        self.route_part(part, sites, routes, work)
    }

    fn record_pending(
        router: &mut OrthoRouter,
        recorded: &mut usize,
        routes: &[Vec<RoutePoint>],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for pts in &routes[*recorded..] {
            work.visit(1)?;
            router.record_route(pts, work)?;
        }
        *recorded = routes.len();
        Ok(())
    }

    /// Three-stage part router: (1) fast/channel shortcuts, (2) visibility search & gutter
    /// fallback, (3) runway clearance & parallel lane separation.
    fn route_part(
        &mut self,
        part: &Part,
        sites: &[Site],
        routes: &[Vec<RoutePoint>],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<RoutePoint>> {
        let (mut from, mut to) = (sites[part.from.site], sites[part.to.site]);
        let junction_wire =
            from.contact == Contact::JunctionCenter || to.contact == Contact::JunctionCenter;
        if junction_wire {
            for s in [&mut from, &mut to] {
                s.marker = MarkerMetrics::default();
                s.runway = 0.0;
                s.reach = 0.0;
            }
        }
        let fixed_loop = same_loop_contact(part, sites);
        if fixed_loop.is_some() || part.loop_runway > 0.0 {
            let base = part
                .loop_runway
                .max(self.ctx.metrics.terminal_lead(from.reach, from.runway))
                .max(self.ctx.metrics.terminal_lead(to.reach, to.runway));
            from.runway = base;
            to.runway = base;
        }
        let (mut start, mut end) = (
            self.ctx.lead(from, part.from.inner)?,
            self.ctx.lead(to, part.to.inner)?,
        );
        if part.loop_tier > 0 {
            let tier = self.ctx.metrics.loop_step * part.loop_tier as f64;
            let depth = |(lead, side): &mut (RoutePoint, Side)| {
                let (axis, sign) = normal(*side);
                let coord = if axis == 0 { &mut lead.x } else { &mut lead.y };
                let d = sign as f64;
                *coord = checked_gap(*coord * d, *coord * d + tier, tier)? * d;
                Ok::<_, LayoutError>(())
            };
            depth(&mut start)?;
            depth(&mut end)?;
        }
        if self.architecture_channels
            && start.1 == opposite(end.1)
            && cross(start.1, position(start.0)) == cross(end.1, position(end.0))
            && (start.0.x - end.0.x).abs() <= SNAP_EPS
            && (start.0.y - end.0.y).abs() <= SNAP_EPS
        {
            // Leads meeting in a measured aisle are one knot. Roundoff must not turn
            // that meeting into an almost zero-width return path around a group title.
            if part.from.inner {
                end.0 = start.0;
            } else {
                start.0 = end.0;
            }
        }
        let (pitch, sep) = (
            self.ctx.options.spacing.port_pitch,
            self.ctx.metrics.separation,
        );
        let channel_bounds = if self.is_group {
            inset_bounds(self.bounds, self.ctx.metrics.loop_inset(), [start.0, end.0])
        } else {
            self.bounds
        };
        let search_bounds = if self.is_group {
            inset_bounds(self.bounds, sep, [start.0, end.0])
        } else {
            self.bounds
        };
        let gspan = GutterSpan {
            leads: [start, end],
            contacts: [from.at, to.at],
            bounds: channel_bounds,
            prefer_outward_gutter: from.cross_band || to.cross_band,
            runways: None,
            min_return_width: if self.card_grid
                && self.ctx.card_profile != Some(CardGridGeometryProfile::Classic)
            {
                sep / 2.0
            } else {
                0.0
            },
        };
        let search_span = GutterSpan {
            bounds: search_bounds,
            ..gspan
        };
        let guarded = GutterSpan {
            runways: self
                .runways
                .as_ref()
                .filter(|_| self.card_grid)
                .map(|r| (r, part.edge)),
            ..gspan
        };
        let contacts = [knot(from.at, start.1.axis()), knot(to.at, end.1.axis())];
        if let Some(contact) = fixed_loop {
            if self.ctx.card_profile == Some(CardGridGeometryProfile::Classic) {
                let middle = turn_at_shared_lead(&self.router, guarded, sep, work)?
                    .ok_or(NO_GRID_CHANNEL)?;
                return with_contacts(&middle, contacts, work);
            }
            let markers =
                [from, to].map(|site| Bounds::marker_footprint(site.at, site.side, site.marker));
            let terminal = Some(rect(self.ctx.drawing, contact.owner));
            let frame = Bounds::of(self.bounds);
            let lead = Bounds::between(contact.at, position(start.0));
            for area in std::iter::once(lead).chain(markers.into_iter().flatten()) {
                if !self.router.area_is_clear(area, frame, terminal, work)? {
                    return Err(NO_GRID_CHANNEL);
                }
            }
            for bend in [sep, -sep] {
                let middle = square_turn(start, bend, sep);
                if !clear(&self.router, &middle, channel_bounds, guarded.sides(), work)? {
                    continue;
                }
                let points = with_contacts(&middle, contacts, work)?;
                if let Some(runways) = &self.runways
                    && !runways.clears_loop(
                        part.edge,
                        runways::LoopGuard { contact, markers },
                        &middle,
                        work,
                    )?
                {
                    continue;
                }
                if self.lanes.loop_conflict(&points, contact, work)?.is_none() {
                    return Ok(points);
                }
            }
            return Err(NO_GRID_CHANNEL);
        }
        let early_gutters = self.card_grid && position(start.0) != position(end.0);
        let labelled = part.labels.iter().any(Option::is_some);

        // Stage 1: fast/channel shortcuts.
        let skip = if early_gutters && let Some(s) = part.card_skip {
            s.route(&self.router, guarded, &self.lanes, pitch, work)?
        } else {
            None
        };
        let runways_checked = skip.is_some();
        let ready = if skip.is_some() {
            skip
        } else if !self.caption_corridors.is_empty() {
            beside_fan_caption(
                &self.router,
                gspan,
                [from, to],
                self.caption_corridors,
                &self.lanes,
                work,
            )?
        } else {
            None
        };
        let mut lane_checked = ready.is_some();
        let mut candidate = if ready.is_some() {
            ready
        } else if (self.architecture_channels
            || self.ctx.card_profile == Some(CardGridGeometryProfile::Classic))
            && !labelled
            && let Some(fan) = fan_channel(
                &self.router,
                [start, end],
                [from.lane, to.lane],
                self.bounds,
                work,
            )?
        {
            lane_checked |= self.architecture_channels;
            Some(copy_points(&fan)?)
        } else if !junction_wire
            && self.ctx.options.routing == crate::RoutingStyle::Polyline
            && {
                let e = &self.ctx.graph.edges[part.edge];
                [e.label, e.start_label, e.end_label]
                    .iter()
                    .all(Option::is_none)
            }
            && let Some(path) = self.router.direct_polyline(
                crate::ortho::OrthogonalSpan { start, end },
                Some(self.bounds),
                work,
            )?
        {
            Some(path)
        } else {
            None
        };
        if early_gutters
            && !lane_checked
            && let Some(path) = candidate.as_deref()
        {
            lane_checked = self.lanes.vacant(path, work)?;
        }
        let shorten_border_leads = [
            !junction_wire && part.from.inner && from.marker == MarkerMetrics::default(),
            !junction_wire && part.to.inner && to.marker == MarkerMetrics::default(),
        ];
        let channel_pitch = if self.ctx.native_cards() {
            pitch.max(self.lanes.spacing())
        } else {
            pitch
        };
        if early_gutters
            && !lane_checked
            && let Some(path) = card_channel(
                &self.router,
                if self.ctx.native_cards() {
                    guarded
                } else {
                    gspan
                },
                self.tracks,
                &self.lanes,
                channel_pitch,
                shorten_border_leads,
                work,
            )?
        {
            candidate = Some(path);
            lane_checked = true;
        }

        if early_gutters && !lane_checked && self.ctx.native_cards() && routes.len() >= 4 {
            if let Some(full) =
                gutters::spaced_dogleg(&self.router, guarded, &self.lanes, routes.len(), work)?
            {
                return Ok(full);
            }
            if let Some(full) = gutters::spaced_gutter(
                &self.router,
                guarded,
                self.tracks,
                &self.lanes,
                routes.len(),
                work,
            )? {
                return Ok(full);
            }
        }

        // Stage 2: visibility search & gutter fallback.
        let mut middle = if let Some(path) = candidate {
            path
        } else {
            Self::record_pending(&mut self.router, &mut self.recorded, routes, work)?;
            match span(&mut self.router, search_span, sep, work)? {
                Some(path) => path,
                None => match gutter_route(&self.router, search_span, self.tracks, work)? {
                    Some(path) => path,
                    None => match gutter_route(&self.router, gspan, self.tracks, work)? {
                        Some(path) => path,
                        None => gutter_route(
                            &self.router,
                            GutterSpan {
                                bounds: self.bounds,
                                ..gspan
                            },
                            self.tracks,
                            work,
                        )?
                        .ok_or(NO_GRID_CHANNEL)?,
                    },
                },
            }
        };

        // Stage 3: runway clearance & parallel lane separation.
        if self.card_grid
            && !runways_checked
            && let Some(runways) = &self.runways
            && let runways::Blockage::Middle(blocker) =
                runways.blockage(part.edge, gspan.contacts, &middle, work)?
        {
            let slid = runways.slide(
                part.edge,
                (gspan.contacts, &middle),
                blocker,
                sep,
                work,
                |path, work| {
                    Ok(self.lanes.vacant(path, work)?
                        && gspan.is_clear(&self.router, path, work)?)
                },
            )?;
            let replacement = if slid.is_some() {
                slid
            } else {
                match card_channel(
                    &self.router,
                    guarded,
                    self.tracks,
                    &self.lanes,
                    channel_pitch,
                    shorten_border_leads,
                    work,
                )? {
                    Some(path) => Some(path),
                    None => match gutter_route(
                        &self.router,
                        GutterSpan {
                            bounds: search_bounds,
                            ..guarded
                        },
                        self.tracks,
                        work,
                    )? {
                        Some(path) => Some(path),
                        None => gutter_route(&self.router, guarded, self.tracks, work)?,
                    },
                }
            };
            if let Some(path) = replacement {
                middle = path;
                lane_checked = false;
            }
        }
        if (self.card_grid || self.architecture_channels)
            && !lane_checked
            && let Some(path) =
                self.lanes
                    .separate(&middle, &self.router, guarded, shorten_border_leads, work)?
        {
            middle = path;
        }
        let mut points = with_contacts(&middle, contacts, work)?;
        let native_cards = self.ctx.native_cards();
        let vacant = |lanes: &LaneUse, points: &[RoutePoint], work: &mut Work<'_>| {
            if native_cards {
                Ok(
                    !gutters::has_tight_return(points, gspan.min_return_width, work)?
                        && lanes.vacant_full_path(points, work)?,
                )
            } else {
                lanes.avoids_loop_leads(points, work)
            }
        };
        if (!native_cards || guarded.clears_runways(&middle, work)?)
            && vacant(&self.lanes, &points, work)?
        {
            return Ok(points);
        }
        if native_cards
            && let Some(path) =
                gutters::spaced_dogleg(&self.router, guarded, &self.lanes, routes.len(), work)?
        {
            return Ok(path);
        }
        if native_cards
            && let Some(path) = gutters::spaced_gutter(
                &self.router,
                guarded,
                self.tracks,
                &self.lanes,
                routes.len(),
                work,
            )?
        {
            return Ok(path);
        }

        // Reopen the local visibility graph if the repaired path still hits a runway
        // or an occupied lane, and apply both checks again to the replacement.
        Self::record_pending(&mut self.router, &mut self.recorded, routes, work)?;
        for bounds in [search_span.bounds, self.bounds] {
            let retry = GutterSpan { bounds, ..guarded };
            let path = self.router.route_clear_of_trails(retry.request(), work)?;
            if let Some(path) = path {
                if !retry.clears_runways(&path, work)? {
                    continue;
                }
                points = with_contacts(&path, contacts, work)?;
                if vacant(&self.lanes, &points, work)? {
                    return Ok(points);
                }
            } else if native_cards {
                self.router.set_trail_spacing(0.0);
                let alternate = self.router.route_clear_of_trails(retry.request(), work);
                self.router.set_trail_spacing(self.lanes.spacing());
                if let Some(path) = alternate?
                    && retry.clears_runways(&path, work)?
                {
                    points = with_contacts(&path, contacts, work)?;
                    if vacant(&self.lanes, &points, work)? {
                        return Ok(points);
                    }
                }
            }
        }
        Err(if self.card_grid {
            NO_CARD_LANE
        } else {
            NO_GRID_CHANNEL
        })
    }
}

fn with_contacts(
    middle: &[RoutePoint],
    [from, to]: [RoutePoint; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<RoutePoint>> {
    let point_count = middle
        .len()
        .checked_add(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(point_count)?;
    let mut points = reserved(point_count)?;
    add_point(&mut points, from);
    for &p in middle {
        add_point(&mut points, p);
    }
    add_point(&mut points, to);
    Ok(points)
}

fn normalize(
    graph: &Graph,
    drawing: &mut LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let mut extent: Option<Bounds> = None;
    let mut include = |b| extent = Some(extent.map_or(b, |e| e.union(b)));
    for r in drawing
        .nodes
        .iter()
        .copied()
        .chain(drawing.groups.iter().map(|g| g.rect))
    {
        work.visit(1)?;
        include(Bounds::of(r));
    }
    for (edge, spec) in drawing.edges.iter().zip(&graph.edges) {
        work.visit(edge.points.len() + 1)?;
        for &k in &edge.points {
            include(Bounds::between(position(k), position(k)));
        }
        for (c, s) in [
            (edge.label_center, spec.label),
            (edge.start_label_center, spec.start_label),
            (edge.end_label_center, spec.end_label),
        ] {
            if let (Some(c), Some(s)) = (c, s) {
                include(Bounds::centered(c, s));
            }
        }
    }
    let Some(extent) = extent else {
        return Ok(Point::default());
    };
    let origin = [extent.x[0], extent.y[0]];
    let shift = |x: &mut f64, y: &mut f64| {
        *x -= origin[0];
        *y -= origin[1];
    };
    for n in &mut drawing.nodes {
        work.visit(1)?;
        shift(&mut n.x, &mut n.y);
    }
    for g in &mut drawing.groups {
        work.visit(1)?;
        shift(&mut g.rect.x, &mut g.rect.y);
        if let Some(t) = &mut g.title_center {
            shift(&mut t.x, &mut t.y);
        }
    }
    for e in &mut drawing.edges {
        work.visit(e.points.len() + 1)?;
        for k in &mut e.points {
            shift(&mut k.x, &mut k.y);
        }
        for c in [
            &mut e.label_center,
            &mut e.start_label_center,
            &mut e.end_label_center,
        ]
        .into_iter()
        .flatten()
        {
            shift(&mut c.x, &mut c.y);
        }
    }
    drawing.bounds = Size {
        width: extent.x[1] - origin[0],
        height: extent.y[1] - origin[1],
    };
    Ok(point(origin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeSpec, NoopWorkControl, RoutingStyle};

    fn centered_loop(owner: Endpoint, side: Side) -> EdgeSpec {
        let mut edge = EdgeSpec::new(owner, owner);
        edge.source_port = PortSideHint::FixedOffset { side, offset: 0.0 };
        edge.target_port = edge.source_port;
        edge
    }

    fn grid_node(seq: u32, width: f64, height: f64) -> NodeSpec {
        NodeSpec::new(Size { width, height }, seq)
    }

    #[test]
    fn fixed_loop_cannot_pass_through_a_neighbor_on_its_terminal_lead() {
        let mut edge = centered_loop(NodeId(0).into(), Side::Right);
        edge.start_marker = MarkerMetrics {
            length: 10.0,
            width: 8.0,
        };
        edge.set_marker_runways([104.0, 0.0]);
        let graph = Graph {
            nodes: vec![grid_node(0, 60.0, 40.0), grid_node(1, 20.0, 40.0)],
            edges: vec![edge],
            ..Default::default()
        };
        let row = Alignment {
            first: NodeId(0),
            next: NodeId(1),
            axis: Axis::Horizontal,
        };
        let mut options = Options {
            routing: RoutingStyle::Orthogonal,
            ..Options::default()
        };
        options.spacing.node = 48.0;
        assert!(matches!(
            layout_with_control(&graph, &[row], &options, &mut NoopWorkControl),
            Err(LayoutError::Unroutable(_))
        ));
    }

    #[test]
    fn single_fixed_loop_has_the_search_inset_reserved_before_routing() {
        let mut node = grid_node(0, 60.0, 40.0);
        node.parent = Some(GroupId(0));
        let graph = Graph {
            nodes: vec![node],
            groups: vec![GroupSpec::new(0)],
            edges: vec![centered_loop(NodeId(0).into(), Side::Right)],
            ..Default::default()
        };
        let options = Options {
            routing: RoutingStyle::Orthogonal,
            ..Options::default()
        };
        let metrics = Metrics::new(&options);
        for drawing in [
            layout_with_control(&graph, &[], &options, &mut NoopWorkControl).unwrap(),
            crate::card_grid::layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap(),
        ] {
            let group_right = drawing.groups[0].rect.x + drawing.groups[0].rect.width;
            let node_right = drawing.nodes[0].x + drawing.nodes[0].width;
            let loop_right = drawing.edges[0]
                .points
                .iter()
                .map(|at| at.x)
                .fold(0.0, f64::max);
            assert!(group_right - node_right >= 2.0 * metrics.separation + metrics.loop_inset());
            assert!(group_right - loop_right >= metrics.loop_inset());
        }
    }

    #[test]
    fn group_self_loop_occurrences_take_distinct_outward_tiers() {
        let mut group = GroupSpec::new(0);
        group.min_size = Size {
            width: 80.0,
            height: 80.0,
        };
        let graph = Graph {
            groups: vec![group],
            edges: vec![centered_loop(GroupId(0).into(), Side::Right); 2],
            ..Default::default()
        };
        let options = Options {
            routing: RoutingStyle::Orthogonal,
            ..Options::default()
        };
        for drawing in [
            layout_with_control(&graph, &[], &options, &mut NoopWorkControl).unwrap(),
            crate::card_grid::layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap(),
        ] {
            let bounds = drawing.groups[0].rect;
            let anchor = point([bounds.x + bounds.width, bounds.center().y]);
            let depth = |edge: &EdgeGeometry| {
                assert_eq!(position(edge.points[0]), anchor);
                assert_eq!(position(*edge.points.last().unwrap()), anchor);
                edge.points
                    .iter()
                    .map(|point| point.x - anchor.x)
                    .fold(0.0, f64::max)
            };
            assert!(depth(&drawing.edges[1]) > depth(&drawing.edges[0]));
        }
    }

    #[test]
    fn node_and_group_fixed_seats_are_reserved_before_free_ports() {
        let graph = Graph {
            nodes: vec![grid_node(0, 100.0, 120.0)],
            groups: vec![GroupSpec::new(0)],
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let body = Rect {
            width: 100.0,
            height: 120.0,
            ..Rect::default()
        };
        let drawing = LayoutOutput {
            nodes: vec![body],
            groups: vec![crate::GroupGeometry {
                parent: None,
                rect: Rect { x: 150.0, ..body },
                title_center: None,
                title_struck: false,
                effective_direction: graph.direction,
            }],
            bounds: Size {
                width: 300.0,
                height: 120.0,
            },
            ..Default::default()
        };
        for profile in [None, Some(CardGridGeometryProfile::Native)] {
            let ctx = Routing {
                graph: &graph,
                hierarchy: &hierarchy,
                drawing: &drawing,
                metrics: Metrics::new(&options),
                options: &options,
                card_profile: profile,
            };
            for owner in [0, 1] {
                for fixed_first in [true, false] {
                    let free = Site {
                        port_width: 40.0,
                        ..Site::new(owner, Side::Right, 60.0, 60.0, hierarchy.root())
                    };
                    let fixed = Site {
                        offset: Some(0.0),
                        ..free
                    };
                    let mut sites = if fixed_first {
                        [fixed, free]
                    } else {
                        [free, fixed]
                    };
                    ctx.ports(&mut [0, 1], &mut sites, profile.is_some(), &mut work)
                        .unwrap();
                    let (fixed, free) = if fixed_first {
                        (sites[0], sites[1])
                    } else {
                        (sites[1], sites[0])
                    };
                    assert_eq!(fixed.at.y, 60.0);
                    let distance = (free.at.y - fixed.at.y).abs();
                    assert!(distance >= 40.0, "{distance}");
                }
            }
        }
    }

    #[test]
    fn native_group_ports_use_the_resolved_shaft_and_marker_width() {
        let mut group = GroupSpec::new(0);
        group.min_size = Size {
            width: 160.0,
            height: 160.0,
        };
        let mut loop_edge = EdgeSpec::new(GroupId(0).into(), GroupId(0).into());
        loop_edge.source_port = PortSideHint::Side(Side::Right);
        loop_edge.target_port = loop_edge.source_port;
        loop_edge.start_marker = MarkerMetrics {
            length: 8.0,
            width: 40.0,
        };
        loop_edge.shaft_width = 48.0;
        let graph = Graph {
            groups: vec![group],
            edges: vec![loop_edge],
            ..Default::default()
        };
        let drawing = crate::card_grid::layout_with_control(
            &graph,
            &Options::default(),
            &mut NoopWorkControl,
        )
        .unwrap();
        let points = &drawing.edges[0].points;
        assert!((points[0].y - points.last().unwrap().y).abs() >= 48.0);
    }

    #[test]
    fn grid_terminal_leads_keep_the_derived_runway_without_a_measured_override() {
        let mut edge = centered_loop(NodeId(0).into(), Side::Right);
        edge.start_marker = MarkerMetrics {
            length: 40.0,
            width: 14.0,
        };
        edge.set_marker_runways([6.0, 0.0]);
        let graph = Graph {
            nodes: vec![grid_node(0, 60.0, 40.0)],
            edges: vec![edge],
            ..Default::default()
        };
        let options = Options {
            routing: RoutingStyle::Orthogonal,
            ..Options::default()
        };
        for drawing in [
            layout_with_control(&graph, &[], &options, &mut NoopWorkControl).unwrap(),
            crate::card_grid::layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap(),
        ] {
            let points = &drawing.edges[0].points;
            assert_eq!(points[1].x - points[0].x, 80.0);
            assert_eq!(points[1].y, points[0].y);
        }
    }

    #[test]
    fn site_order_admits_its_full_batch_before_provisioning_indices() {
        struct DenyBatch(usize);
        impl WorkControl for DenyBatch {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: usize) -> Result<(), WorkError> {
                assert_eq!(units, self.0);
                Err(WorkError::Interrupted)
            }
        }

        let sites = [Site::new(0, Side::Right, 0.0, 0.0, 0); 16];
        assert_eq!(
            site_order(&sites, &mut Work::new(&mut DenyBatch(sites.len()))),
            Err(WorkError::Interrupted.into()),
        );
        assert_eq!(
            reserve_batch::<usize>(
                isize::MAX as usize / size_of::<usize>(),
                &mut Work::new(&mut DenyBatch(isize::MAX as usize / size_of::<usize>()))
            ),
            Err(WorkError::Interrupted.into()),
        );
        assert_eq!(
            reserve_batch::<usize>(usize::MAX, &mut Work::new(&mut DenyBatch(usize::MAX))),
            Err(WorkError::ArithmeticOverflow.into()),
        );
    }

    #[test]
    fn native_card_part_rejects_an_unrepaired_middle_but_keeps_fixed_leads() {
        let graph = Graph {
            nodes: (0..2)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 10.0,
                            height: 4.0,
                        },
                        seq,
                    )
                })
                .collect(),
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let bounds = Rect {
            y: -2.0,
            width: 100.0,
            height: 4.0,
            ..Default::default()
        };
        let drawing = LayoutOutput {
            nodes: vec![
                Rect {
                    width: 10.0,
                    ..bounds
                },
                Rect {
                    x: 90.0,
                    width: 10.0,
                    ..bounds
                },
            ],
            bounds: Size {
                width: 100.0,
                height: 4.0,
            },
            ..Default::default()
        };
        let ctx = Routing {
            graph: &graph,
            hierarchy: &hierarchy,
            drawing: &drawing,
            metrics: Metrics::new(&options),
            options: &options,
            card_profile: Some(CardGridGeometryProfile::Native),
        };
        let site = |owner, side, at| Site {
            at,
            ..Site::new(owner, side, 0.0, 0.0, 0)
        };
        let end = |site| End { site, inner: false };
        let parts = [
            Part::plain(0, end(0), end(1)),
            Part::plain(1, end(2), end(3)),
        ];
        let mut sites = [
            site(0, Side::Right, point([10.0, 0.0])),
            site(1, Side::Left, point([90.0, 0.0])),
            Site {
                marker: MarkerMetrics {
                    length: 4.0,
                    width: 4.0,
                },
                runway: 10.0,
                ..site(0, Side::Bottom, point([50.0, -2.0]))
            },
            site(1, Side::Top, point([90.0, -2.0])),
        ];
        let mut router = ScopeRouter {
            ctx: &ctx,
            is_group: false,
            bounds,
            tracks: [&[], &[]],
            card_grid: true,
            architecture_channels: false,
            caption_corridors: &[],
            runways: Some(runways::Runways::new(&parts, &sites, true, &mut work).unwrap()),
            router: OrthoRouter::new(&[], 0.0, 0, &mut work).unwrap(),
            lanes: LaneUse::new(8.0),
            recorded: 0,
        };
        // The narrow band forces every candidate across the center runway.
        assert_eq!(
            router.route_part(&parts[0], &sites, &[], &mut work),
            Err(NO_CARD_LANE)
        );
        sites[2].at.x = 15.0;
        router.runways = Some(runways::Runways::new(&parts, &sites, true, &mut work).unwrap());
        let route = router
            .route_part(&parts[0], &sites, &[], &mut work)
            .unwrap();
        assert!(route.iter().all(|point| point.y == 0.0));
        router.lanes.record(&route, &mut work).unwrap();
        assert_eq!(
            router.route_part(&parts[0], &sites, &[], &mut work),
            Err(NO_CARD_LANE)
        );
    }

    #[test]
    fn route_plan_checks_and_admits_step_capacity_before_building_sites() {
        struct Denied;
        impl WorkControl for Denied {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, _: usize) -> Result<(), WorkError> {
                Err(WorkError::Interrupted)
            }
        }

        let graph = Graph {
            nodes: vec![NodeSpec::new(Size::default(), 0)],
            edges: vec![crate::EdgeSpec::new(NodeId(0).into(), NodeId(0).into())],
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let projection = hierarchy.project([NodeId(0).into(); 2], &mut work).unwrap();
        let ctx = Routing {
            graph: &graph,
            hierarchy: &hierarchy,
            drawing: &LayoutOutput::default(),
            metrics: Metrics::new(&options),
            options: &options,
            card_profile: None,
        };
        let mut plan = Plan::new(&ctx, &mut work).unwrap();
        let mut denied = Denied;
        let mut work = Work::new(&mut denied);
        for (ports, error) in [
            (usize::MAX, WorkError::ArithmeticOverflow),
            (0, WorkError::Interrupted),
        ] {
            assert_eq!(
                plan.edge(
                    &ctx,
                    (projection, [Side::Right; 2]),
                    BorderEdge {
                        ends: projection.ends,
                        ports
                    },
                    0,
                    &Gutters::Architecture(&[Vec::new(), Vec::new()], &[]),
                    &mut work
                ),
                Err(error.into()),
            );
            assert!(plan.sites.is_empty());
            assert!(plan.paths[0].is_empty());
        }
    }

    #[test]
    fn canonical_card_retry_keeps_the_original_border_port_owner() {
        let mut graph = Graph {
            nodes: (0..4)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 20.0,
                            height: 20.0,
                        },
                        seq,
                    )
                })
                .collect(),
            groups: vec![GroupSpec::new(0)],
            edges: (0..2)
                .map(|source| {
                    crate::EdgeSpec::new(NodeId(source).into(), NodeId(source + 2).into())
                })
                .collect(),
            ..Default::default()
        };
        graph.nodes[0].parent = Some(GroupId(0));
        graph.nodes[1].parent = Some(GroupId(0));
        let mut options = Options {
            routing: crate::RoutingStyle::Orthogonal,
            ..Default::default()
        };
        options.caps.max_border_ports = 1;
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let mut metrics = Metrics::new(&options);
        let projections = hierarchy.edges(&graph, &mut metrics, &mut work).unwrap();
        let borders = BorderPlan::new(&hierarchy, &projections, &options, &mut work).unwrap();
        let edges = [0, 1].map(|i| (projections[i], [Side::Right, Side::Left]));
        let mut route = |order: &[usize]| {
            let mut drawing = LayoutOutput {
                nodes: [(60.0, 60.0), (60.0, 125.0), (250.0, 60.0), (250.0, 125.0)]
                    .map(|(x, y)| Rect {
                        x,
                        y,
                        width: 20.0,
                        height: 20.0,
                    })
                    .to_vec(),
                groups: vec![crate::GroupGeometry {
                    parent: None,
                    rect: Rect {
                        x: 20.0,
                        y: 20.0,
                        width: 160.0,
                        height: 160.0,
                    },
                    title_center: None,
                    title_struck: false,
                    effective_direction: graph.direction,
                }],
                bounds: Size {
                    width: 400.0,
                    height: 240.0,
                },
                ..Default::default()
            };
            draw(
                &graph,
                &hierarchy,
                &edges,
                &borders,
                metrics,
                &options,
                &mut drawing,
                Gutters::CardGrid {
                    tracks: &[[Vec::new(), Vec::new()], [Vec::new(), Vec::new()]],
                    profile: CardGridGeometryProfile::Native,
                    edge_order: order,
                    congested: &mut None,
                },
                &mut work,
            )
            .unwrap();
            drawing
        };
        let natural = route(&[]);
        let retried = route(&[1, 0]);
        assert_eq!(
            retried.truncated_routes,
            [TruncatedRoute {
                edge: EdgeId(1),
                source: GroupId(0).into(),
                target: NodeId(3).into(),
            }]
        );
        assert_eq!(retried.truncated_routes, natural.truncated_routes);
        assert_eq!(retried.border_stitches.len(), 1);
        assert_eq!(retried.border_stitches[0].edge, EdgeId(0));
        assert_eq!(retried.border_stitches, natural.border_stitches);
        let node = retried.nodes[0];
        let boundary = retried.groups[0].rect;
        assert_eq!(retried.edges[0].points[0].x, node.x + node.width);
        assert_eq!(retried.edges[1].points[0].x, boundary.x + boundary.width);
    }

    #[test]
    fn perimeter_dogleg_cannot_cross_its_source_contact_lead() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let bounds = Rect {
            width: 10.0,
            height: 10.0,
            ..Rect::default()
        };
        let walls = [point([2.0, 2.75]), point([0.75, 2.0])].map(|c| Rect {
            x: c.x - 0.125,
            y: c.y - 0.125,
            width: 0.25,
            height: 0.25,
        });
        let mut router = OrthoRouter::new(&walls, 0.0, 0, &mut work).unwrap();
        let from = knot(point([2.0, 2.0]), Axis::Horizontal);
        let to = knot(point([4.0, 4.0]), Axis::Horizontal);
        let mut terminals = GutterSpan {
            leads: [(from, Side::Left), (to, Side::Left)],
            contacts: [point([3.0, 2.0]), point([5.0, 4.0])],
            bounds,
            prefer_outward_gutter: false,
            runways: None,
            min_return_width: 0.0,
        };
        let expected = dogleg(from, to, Axis::Vertical, 0.0);
        assert_eq!(
            span(&mut router, terminals, 1.0, &mut work)
                .unwrap()
                .as_deref(),
            Some(expected.as_slice())
        );
        terminals.contacts[0].x = 4.5;
        assert!(
            span(&mut router, terminals, 1.0, &mut work)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn snap_collinear_sites_preserves_owning_face_and_scope_bounds() {
        let graph = Graph {
            nodes: vec![
                NodeSpec::new(
                    Size {
                        width: 40.0,
                        height: 20.0,
                    },
                    0,
                ),
                NodeSpec::new(
                    Size {
                        width: 40.0,
                        height: 20.0,
                    },
                    1,
                ),
            ],
            ..Graph::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let metrics = Metrics::new(&options);
        let drawing = LayoutOutput {
            nodes: vec![
                Rect {
                    x: 60.0,
                    y: 0.0,
                    width: 40.0,
                    height: 20.0,
                },
                Rect {
                    x: 100.0,
                    y: 60.0,
                    width: 40.0,
                    height: 20.0,
                },
            ],
            bounds: Size {
                width: 200.0,
                height: 120.0,
            },
            ..LayoutOutput::default()
        };
        let context = Routing {
            graph: &graph,
            hierarchy: &hierarchy,
            drawing: &drawing,
            metrics,
            options: &options,
            card_profile: None,
        };
        let make_site = |owner: usize, side: Side, at: Point| {
            let mut s = Site::new(owner, side, cross(side, at), cross(side, at), 0);
            s.at = at;
            s
        };
        let mut sites = [
            make_site(
                0,
                Side::Bottom,
                Point {
                    x: 100.0 - 5e-10,
                    y: 20.0,
                },
            ),
            make_site(1, Side::Top, Point { x: 100.0, y: 60.0 }),
            make_site(
                1,
                Side::Top,
                Point {
                    x: 100.0 + 4e-10,
                    y: 60.0,
                },
            ),
        ];
        snap_collinear_sites(&context, &mut sites, &mut work).unwrap();
        assert_eq!(sites[1].at.x, 100.0, "must not snap outside owning face");
        assert_eq!(
            sites[2].at.x, 100.0,
            "in-bounds neighbor should still snap cleanly to the valid anchor"
        );
    }
}
