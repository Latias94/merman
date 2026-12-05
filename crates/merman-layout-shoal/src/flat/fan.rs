//! Fold sibling leaves into boxes the ordinary router can avoid.

use super::{
    Component, Drawing, Expanded, crossings, draw_component, physical_side, prepare_component,
    route_scene, to_canonical_port, validate,
};
#[cfg(any(feature = "compound", test))]
use crate::Endpoint;
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, MIN_MARKER_LEAD, MarkerMetrics,
    NodeId, NodeSpec, Options, Point, PortSideHint, Rect, RoutePoint, RoutingStyle, Side, Size,
    WorkError,
};

const PRECISION: LayoutError = LayoutError::Precision("folded fan exceeds coordinate precision");
const NO_GUIDE: LayoutError = LayoutError::Unroutable("folded fan has no facing guide");

#[derive(Clone, Copy)]
struct FanLayout {
    direction: Direction,
    node_gap: f64,
    rank_gap: f64,
    lane: f64,
}

impl FanLayout {
    fn new(direction: Direction, options: &Options) -> Self {
        Self {
            direction,
            node_gap: options.spacing.node,
            rank_gap: options.spacing.rank,
            lane: (options.spacing.edge * 0.5).max(1.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Hub {
    vertex: u32,
    incoming: bool,
    offset: Option<f64>,
}

#[derive(Clone, Copy)]
struct Leaf {
    hub: Hub,
    edge: u32,
    offset: f64,
    width: f64,
    runway: f64,
    hub_marker: MarkerMetrics,
    hub_runway: f64,
    shaft_width: f64,
    caption: Option<Size>,
    span: u32,
}

impl Leaf {
    fn overhang(self, size: Size) -> (f64, f64) {
        let width = self
            .width
            .max(self.caption.map_or(0.0, |label| label.width));
        let extra = (width - size.width) * 0.5;
        (
            (extra - self.offset).max(0.0),
            (extra + self.offset).max(0.0),
        )
    }

    fn caption_clearance(self, lane: f64) -> f64 {
        self.caption.map_or(self.runway, |label| {
            self.runway.max(MIN_MARKER_LEAD) + label.height + 2.0 * lane
        })
    }
}

#[derive(Clone, Copy, Default)]
enum Incidence {
    #[default]
    None,
    One(usize),
    Many,
}

impl Incidence {
    fn record(&mut self, link: usize) {
        *self = match self {
            Self::None => Self::One(link),
            _ => Self::Many,
        };
    }
}

fn facing_offset(direction: Direction, hint: PortSideHint, face: Side) -> Option<Option<f64>> {
    match to_canonical_port(direction, hint) {
        PortSideHint::Auto => Some(None),
        PortSideHint::Side(side) if side == face => Some(None),
        PortSideHint::FixedOffset { side, offset } if side == face => Some(Some(offset)),
        _ => None,
    }
}

#[cfg(any(feature = "compound", test))]
pub(super) fn may_fold(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<bool> {
    work.charge(graph.nodes.len())?;
    let mut degree = filled(graph.nodes.len(), 0u8)?;
    for edge in &graph.edges {
        work.visit(1)?;
        let (Endpoint::Node(a), Endpoint::Node(b)) = (edge.source, edge.target) else {
            return Ok(false);
        };
        for id in [a, b] {
            let Some(count) = degree.get_mut(id.0 as usize) else {
                return Ok(false);
            };
            *count = (*count + 1).min(2);
        }
    }
    work.charge(graph.nodes.len())?;
    let mut fans = filled(graph.nodes.len(), [false; 2])?;
    for edge in &graph.edges {
        work.visit(1)?;
        if edge.start_label.is_some() || edge.end_label.is_some() {
            continue;
        }
        let (Endpoint::Node(a), Endpoint::Node(b)) = (edge.source, edge.target) else {
            return Ok(false);
        };
        let (a, b) = (a.0 as usize, b.0 as usize);
        for (hub, leaf, incoming) in [(a, b, 0), (b, a, 1)] {
            if degree[leaf] == 1 && std::mem::replace(&mut fans[hub][incoming], true) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn leaves(
    g: &Expanded,
    c: &Component,
    graph: &Graph,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<Leaf>>> {
    work.charge(c.nodes.len())?;
    let mut degree = filled(c.nodes.len(), Incidence::None)?;
    for (index, link) in c.links.iter().enumerate() {
        work.visit(1)?;
        degree[link.from as usize].record(index);
        degree[link.to as usize].record(index);
    }
    for loop_edge in &c.loops {
        work.visit(1)?;
        degree[loop_edge.node as usize] = Incidence::Many;
    }
    let mut result = reserved(degree.len())?;
    for (vertex, count) in degree.into_iter().enumerate() {
        work.visit(1)?;
        let leaf = (|| {
            let Incidence::One(index) = count else {
                return None;
            };
            let link = c.links[index];
            let spec = &graph.edges[link.edge as usize];
            if spec.start_label.is_some() || spec.end_label.is_some() {
                return None;
            }
            let incoming = vertex == link.from as usize;
            let hub = if incoming { link.to } else { link.from };
            if (g.rank[vertex] < g.rank[hub as usize]) != incoming {
                return None;
            }
            let [leaf_hint, hub_hint] = if incoming {
                [spec.source_port, spec.target_port]
            } else {
                [spec.target_port, spec.source_port]
            };
            let [leaf_face, hub_face] = if incoming {
                [Side::Bottom, Side::Top]
            } else {
                [Side::Top, Side::Bottom]
            };
            let leaf_end = usize::from(!incoming);
            let hub_end = 1 - leaf_end;
            let runways = spec.marker_runways();
            Some(Leaf {
                hub: Hub {
                    vertex: hub,
                    incoming,
                    offset: facing_offset(graph.direction, hub_hint, hub_face)?,
                },
                edge: link.edge,
                offset: facing_offset(graph.direction, leaf_hint, leaf_face)?.unwrap_or(0.0),
                width: spec.port_widths()[leaf_end],
                runway: runways[leaf_end],
                hub_marker: [spec.start_marker, spec.end_marker][hub_end],
                hub_runway: runways[hub_end],
                shaft_width: spec.shaft_width,
                caption: spec.label,
                span: link.span,
            })
        })();
        result.push(leaf);
    }
    Ok(result)
}

struct Run<'a> {
    vertices: &'a [u32],
    open: f64,
    minimum: f64,
    lane: f64,
}

struct Seat {
    vertex: u32,
    leaf: Leaf,
    rect: Rect,
    shelf: f64,
}

struct Fan {
    members: Vec<Seat>,
    size: Size,
    lane: f64,
}

impl Fan {
    fn representative(&self) -> &Seat {
        &self.members[0]
    }

    fn new(
        run: &Run<'_>,
        leaves: &[Option<Leaf>],
        c: &Component,
        limit: f64,
        layout: FanLayout,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        work.charge(run.vertices.len())?;
        let mut members = reserved(run.vertices.len())?;
        let lane = run.lane;
        let incoming = leaves[run.vertices[0] as usize]
            .expect("run of eligible leaves")
            .hub
            .incoming;
        // Upwards layouts reflect canonical coordinates. Build upward fan-out rows
        // from the opposite face so their physical reading order still runs down.
        let reflect = !incoming && layout.direction == Direction::Up;
        let shelf_after_leaf = incoming || reflect;
        let row_start = 3.0 * lane;
        let mut x = row_start;
        let mut y = if shelf_after_leaf { 0.0 } else { 4.0 * lane };
        let mut row_height = 0.0_f64;
        let mut lead = 0.0_f64;
        let mut first = 0;
        let mut width = 0.0_f64;
        let close_row = |row: &mut [Seat], y: f64, height: f64, lead: f64, work: &mut Work<'_>| {
            let shelf = if shelf_after_leaf {
                y + height + lead + lane
            } else {
                y
            };
            for seat in row {
                work.visit(1)?;
                seat.rect.y = if shelf_after_leaf {
                    y + height - seat.rect.height
                } else {
                    shelf + lead + lane
                };
                seat.shelf = shelf;
            }
            Ok::<_, LayoutError>(())
        };
        for &vertex in run.vertices {
            work.visit(1)?;
            let leaf = leaves[vertex as usize].expect("run of eligible leaves");
            let size = c.nodes[vertex as usize].size;
            let (before, after) = leaf.overhang(size);
            if first < members.len() && x + before + size.width + after + lane > limit {
                close_row(&mut members[first..], y, row_height, lead, work)?;
                y += row_height + layout.rank_gap.max(lead + 3.0 * lane);
                x = row_start;
                row_height = 0.0;
                lead = 0.0;
                first = members.len();
            }
            x += before;
            members.push(Seat {
                vertex,
                leaf,
                rect: Rect {
                    x,
                    y: 0.0,
                    width: size.width,
                    height: size.height,
                },
                shelf: 0.0,
            });
            x += size.width + after;
            width = width.max(x + lane);
            x += layout.node_gap.max(lane);
            row_height = row_height.max(size.height);
            lead = lead.max(leaf.caption_clearance(lane));
        }
        if first == 0 || width >= run.open {
            return Ok(None);
        }
        close_row(&mut members[first..], y, row_height, lead, work)?;
        let end = y + row_height + lead;
        let height = end + if shelf_after_leaf { 5.0 * lane } else { lane };
        if !width.is_finite() || !height.is_finite() || height <= end {
            return Err(PRECISION);
        }
        if reflect {
            for seat in &mut members {
                work.visit(1)?;
                seat.rect.y = height - (seat.rect.y + seat.rect.height);
                seat.shelf = height - seat.shelf;
            }
        }
        Ok(Some(Self {
            members,
            size: Size { width, height },
            lane,
        }))
    }

    fn guide(
        &self,
        spec: &mut EdgeSpec,
        direction: Direction,
        routing: RoutingStyle,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let incoming = self.representative().leaf.hub.incoming;
        let side = if incoming { Side::Bottom } else { Side::Top };
        let port = PortSideHint::FixedOffset {
            side: physical_side(direction, side),
            offset: self.lane - self.size.width * 0.5,
        };
        let mut marker = MarkerMetrics::default();
        let mut runway = 0.0_f64;
        for seat in &self.members {
            work.visit(1)?;
            marker.width = marker.width.max(seat.leaf.hub_marker.width);
            marker.length = marker.length.max(seat.leaf.hub_marker.length);
            runway = runway.max(seat.leaf.hub_runway);
            spec.shaft_width = spec.shaft_width.max(seat.leaf.shaft_width);
            spec.min_rank_span = spec.min_rank_span.max(seat.leaf.span);
        }
        // The proxy guide's non-curved rank guard reserves its marker length.
        if routing != RoutingStyle::Curved {
            marker.length = runway;
        }
        let mut runways = [0.0; 2];
        runways[usize::from(incoming)] = runway;
        if incoming {
            spec.source_port = port;
            spec.start_marker = MarkerMetrics::default();
            spec.end_marker = marker;
        } else {
            spec.target_port = port;
            spec.end_marker = MarkerMetrics::default();
            spec.start_marker = marker;
        }
        spec.label = None;
        spec.set_marker_runways(runways);
        Ok(())
    }

    fn expand_route(
        &self,
        proxy: Rect,
        guide: &EdgeGeometry,
        drawing: &mut Drawing,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if guide.reversed_for_ranking || guide.ports != (Side::Bottom, Side::Top) {
            return Err(NO_GUIDE);
        }
        let incoming = self.representative().leaf.hub.incoming;
        let dock = if incoming {
            guide.points.first()
        } else {
            guide.points.last()
        }
        .ok_or(PRECISION)?;
        let draw_y = |y: f64| proxy.y + y;
        // Use the actual contact coordinate to keep the guide and spine exactly collinear.
        let bus_x = dock.x;
        let first = self.representative().shelf;
        let last = self.members.last().ok_or(PRECISION)?.shelf;
        let (near_shelf, toward_hub) = if incoming {
            (last, self.lane)
        } else {
            (first.min(last), -self.lane)
        };
        // Give the painter real elbows with perpendicular tangents, including the
        // shared trunk. An offset cubic at a chamfer can meet its straight arm at 90°.
        let trunk =
            |shelf| RoutePoint::gap_boundary(bus_x, draw_y(shelf + toward_hub), Axis::Vertical);
        let shared_trunk = trunk(near_shelf);
        let capacity = guide
            .points
            .len()
            .checked_add(5)
            .ok_or(WorkError::ArithmeticOverflow)?;
        for seat in &self.members {
            work.charge(capacity)?;
            let mut rect = seat.rect;
            rect.x += proxy.x;
            rect.y = draw_y(rect.y);
            drawing.nodes[seat.vertex as usize] = rect;
            let tip_y = if incoming {
                rect.y + rect.height
            } else {
                rect.y
            };
            let tip_x = rect.center().x + seat.leaf.offset;
            let point = RoutePoint::new;
            let branch_arm = trunk(seat.shelf);
            let mut branch = [
                point(tip_x, tip_y, Axis::Vertical),
                point(tip_x, draw_y(seat.shelf), Axis::Vertical),
                point(bus_x, draw_y(seat.shelf), Axis::Horizontal),
                branch_arm,
                shared_trunk,
            ];
            // Give the common entrance and each departure their own curve limits so the
            // long shared leg cannot enlarge the turn onto a distant caption shelf.
            let branch = if branch_arm == shared_trunk {
                &mut branch[..4]
            } else {
                &mut branch[..]
            };
            let mut points = reserved(capacity)?;
            if incoming {
                points.extend_from_slice(branch);
                points.extend_from_slice(&guide.points);
            } else {
                branch.reverse();
                for index in (1..branch.len()).rev() {
                    branch[index].axis = branch[index - 1].axis;
                }
                branch[0].axis = Axis::Vertical;
                points.extend_from_slice(&guide.points);
                points.extend_from_slice(branch);
            }
            let (start, end) = if incoming {
                (seat.leaf.runway, seat.leaf.hub_runway)
            } else {
                (seat.leaf.hub_runway, seat.leaf.runway)
            };
            check_runway(points.iter(), 1.0, start, work)?;
            check_runway(points.iter().rev(), -1.0, end, work)?;
            drawing.edges.push((
                seat.leaf.edge,
                EdgeGeometry {
                    points,
                    ports: guide.ports,
                    label_center: seat.leaf.caption.map(|label| Point {
                        x: tip_x,
                        y: tip_y
                            + toward_hub.signum()
                                * (seat.leaf.runway.max(MIN_MARKER_LEAD)
                                    + self.lane
                                    + label.height * 0.5),
                    }),
                    start_label_center: None,
                    end_label_center: None,
                    shared_bus: true,
                    corridor_clearance: 0.0,
                    reversed_for_ranking: false,
                },
            ));
        }
        Ok(())
    }
}

fn check_runway<'a>(
    mut points: impl Iterator<Item = &'a RoutePoint>,
    direction: f64,
    required: f64,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if required == 0.0 {
        return Ok(());
    }
    let tip = points.next().ok_or(PRECISION)?;
    let mut previous = 0.0;
    for knot in points {
        work.visit(1)?;
        let depth = (knot.y - tip.y) * direction;
        if knot.x != tip.x || depth < previous {
            break;
        }
        if depth >= required {
            return Ok(());
        }
        previous = depth;
    }
    Err(LayoutError::Unroutable(
        "folded fan has no room for its marker runway",
    ))
}

fn runs<'a>(
    rank: &'a [u32],
    leaves: &[Option<Leaf>],
    c: &Component,
    gap: f64,
    lane: f64,
    out: &mut Vec<Run<'a>>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let leaf = |vertex: u32| leaves.get(vertex as usize).copied().flatten();
    let mut rest = rank;
    while let [first, ..] = rest {
        work.visit(1)?;
        let Some(first) = leaf(*first) else {
            rest = &rest[1..];
            continue;
        };
        let mut count = 0;
        let mut open = 0.0;
        let mut minimum = 0.0_f64;
        let mut shaft_lane = lane;
        for &vertex in rest {
            work.visit(1)?;
            let Some(candidate) = leaf(vertex).filter(|candidate| candidate.hub == first.hub)
            else {
                break;
            };
            let size = c.nodes[vertex as usize].size;
            let (before, after) = candidate.overhang(size);
            open += size.width + if count == 0 { 0.0 } else { gap };
            minimum = minimum.max(size.width + before + after);
            shaft_lane = shaft_lane.max(candidate.shaft_width * 0.5);
            count += 1;
        }
        minimum += 4.0 * shaft_lane;
        if count > 1 && minimum < open {
            push(
                out,
                Run {
                    vertices: &rest[..count],
                    open,
                    minimum,
                    lane: shaft_lane,
                },
            )?;
        }
        rest = &rest[count..];
    }
    Ok(())
}

fn grouped_rank(
    rank: &[u32],
    leaves: &[Option<Leaf>],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<u32>>> {
    let leaf = |pos: usize| leaves.get(rank[pos] as usize).copied().flatten();
    let mut positions = Vec::new();
    for pos in 0..rank.len() {
        work.visit(1)?;
        if leaf(pos).is_some() {
            push(&mut positions, pos)?;
        }
    }
    let hub = |pos| leaf(pos).expect("eligible leaf position").hub;
    work.sort(&mut positions, |&a, &b| {
        let (first, second) = (hub(a), hub(b));
        (first.vertex, first.incoming)
            .cmp(&(second.vertex, second.incoming))
            .then_with(|| {
                first
                    .offset
                    .partial_cmp(&second.offset)
                    .expect("validated offsets are finite")
            })
            .then(a.cmp(&b))
    })?;
    work.visit(positions.len())?;
    if !positions
        .windows(2)
        .any(|pair| pair[1] != pair[0] + 1 && hub(pair[0]) == hub(pair[1]))
    {
        return Ok(None);
    }
    work.charge(positions.len())?;
    let mut vertices = reserved(positions.len())?;
    vertices.extend(positions.into_iter().map(|pos| rank[pos]));
    Ok(Some(vertices))
}

fn fit_runs(
    runs: &[Run<'_>],
    leaves: &[Option<Leaf>],
    c: &Component,
    layout: FanLayout,
    (excess, limit): (f64, f64),
    block: &mut Vec<Fan>,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    let mut reducible = 0.0;
    for run in runs {
        work.visit(1)?;
        reducible += run.open - run.minimum;
    }
    let dock_overhang = if let [run] = runs
        && run.vertices.len() == c.links.len()
    {
        // A lone guide aligns the hub port to the spine. Keep the seats inside the
        // requested width, or the unavoidable width of a larger hub or marker.
        let hub = leaves[run.vertices[0] as usize]
            .expect("run of eligible leaves")
            .hub;
        let vertex = hub.vertex as usize;
        let mut half_marker = 0.0_f64;
        for &leaf in run.vertices {
            work.visit(1)?;
            let leaf = leaves[leaf as usize].expect("run of eligible leaves");
            half_marker = half_marker.max(leaf.hub_marker.width.max(leaf.shaft_width) * 0.5);
        }
        let half_hub = c.nodes[vertex].size.width * 0.5;
        let offset = hub.offset.unwrap_or_default();
        let left = (half_hub + offset + c.margin_left[vertex]).max(half_marker);
        let right = (half_hub - offset + c.margin_right[vertex]).max(half_marker);
        let unavoidable_overflow = (left + right - limit).max(0.0);
        // The footprint already includes two side lanes outside the seats and spine.
        (left - 2.0 * run.lane - unavoidable_overflow).max(0.0)
    } else {
        0.0
    };
    let fraction = if reducible > 0.0 {
        ((excess + dock_overhang) / reducible).min(1.0)
    } else {
        0.0
    };
    let mut saved = 0.0;
    for run in runs {
        work.visit(1)?;
        let allotted = run.open - fraction * (run.open - run.minimum);
        if let Some(fan) = Fan::new(run, leaves, c, allotted, layout, work)? {
            saved += run.open - fan.size.width;
            push(block, fan)?;
        }
    }
    Ok(saved)
}

fn plans(
    g: &Expanded,
    c: &Component,
    leaves: &[Option<Leaf>],
    layout: FanLayout,
    limit: f64,
    allow_regrouping: bool,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<Fan>, bool)> {
    let gap = layout.node_gap;
    let lane = layout.lane;
    let mut block = Vec::new();
    let mut eligible = Vec::new();
    let mut regrouped = false;
    for rank in &g.layers {
        work.visit(1)?;
        let mut width = gap * rank.len().saturating_sub(1) as f64;
        for &vertex in rank {
            work.visit(1)?;
            let id = vertex as usize;
            width += g.width[id];
            if id < c.nodes.len() {
                width += c.margin_left[id] + c.margin_right[id];
            }
        }
        if width <= limit {
            continue;
        }
        let excess = width - limit;
        let budget = (excess, limit);
        let start = block.len();
        eligible.clear();
        runs(rank, leaves, c, gap, lane, &mut eligible, work)?;
        let saved = fit_runs(&eligible, leaves, c, layout, budget, &mut block, work)?;
        if allow_regrouping
            && saved < excess
            && let Some(grouped) = grouped_rank(rank, leaves, work)?
        {
            let mut alternate = Vec::new();
            runs(&grouped, leaves, c, gap, lane, &mut alternate, work)?;
            let end = block.len();
            let grouped_saving = fit_runs(&alternate, leaves, c, layout, budget, &mut block, work)?;
            work.visit(block.len() - start)?;
            if grouped_saving > saved {
                drop(block.drain(start..end));
                regrouped = true;
            } else {
                block.truncate(end);
            }
        }
    }
    Ok((block, regrouped))
}

#[derive(Clone, Copy)]
enum EdgeOrigin {
    Ordinary(u32),
    Fan(usize),
}

pub(super) struct Folded {
    pub(super) drawing: Drawing,
    pub(super) dummies: usize,
    pub(super) fallbacks: usize,
    pub(super) reversed: usize,
}

impl Folded {
    // Folded components use a vertical direction, so canonical and packed widths agree.
    fn width(&self, graph: &Graph, work: &mut Work<'_>) -> LayoutResult<f64> {
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut include = |bounds: Bounds| {
            if !bounds.finite() {
                return Err(PRECISION);
            }
            left = left.min(bounds.x[0]);
            right = right.max(bounds.x[1]);
            Ok(())
        };
        for &node in &self.drawing.nodes {
            work.visit(1)?;
            include(Bounds::of(node))?;
        }
        for (id, route) in &self.drawing.edges {
            let spec = &graph.edges[*id as usize];
            let [first, .., last] = route.points.as_slice() else {
                return Err(PRECISION);
            };
            work.visit(route.points.len())?;
            let mut shaft = route_scene::path_bounds(&route.points);
            let half_width = spec.shaft_width * 0.5;
            shaft.x = [shaft.x[0] - half_width, shaft.x[1] + half_width];
            include(shaft)?;
            work.visit(5)?; // Up to three labels and two marker footprints.
            if !route_scene::visit_edge_labels(route, spec, graph.direction, &mut include)? {
                return Err(PRECISION);
            }
            for (tip, side, marker) in [
                (*first, route.ports.0, spec.start_marker),
                (*last, route.ports.1, spec.end_marker),
            ] {
                if let Some(bounds) =
                    Bounds::marker_footprint(route_scene::point(tip), side, marker)
                {
                    include(bounds)?;
                }
            }
        }
        let width = right - left;
        width.is_finite().then_some(width).ok_or(PRECISION)
    }
}

pub(super) fn fold(
    g: &mut Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    limit: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Folded>> {
    if c.boundaries || c.pinned || c.group_proxies {
        return Ok(None);
    }
    let leaves = leaves(g, c, graph, work)?;
    let layout = FanLayout::new(graph.direction, options);
    let (fans, regrouped) = plans(g, c, &leaves, layout, limit, true, work)?;
    if !regrouped {
        return draw_fans(g, c, graph, options, &fans, work);
    }

    let (baseline, baseline_choice) = {
        let (contiguous, _) = plans(g, c, &leaves, layout, limit, false, work)?;
        work.capture_editor_choice(|work| draw_fans(g, c, graph, options, &contiguous, work))?
    };
    let baseline_width = baseline
        .as_ref()
        .map(|drawing| drawing.width(graph, work))
        .transpose()?
        .unwrap_or(f64::INFINITY);
    if baseline_width > limit {
        // Moving a leaf across a rank peer can change the order of the external guides.
        // Use a separate scratch and retain the contiguous drawing unless the full redraw wins.
        let trial = work.compare(|work| {
            work.capture_editor_choice(|work| {
                let Some(folded) =
                    draw_fans(&mut Expanded::default(), c, graph, options, &fans, work)?
                else {
                    return Ok(None);
                };
                let improves = folded.width(graph, work)? < baseline_width
                    && crossings::pairs_up_to(&folded.drawing.edges, 1, work)? == 0;
                Ok(improves.then_some(folded))
            })
        });
        match trial {
            Ok(Some((Some(folded), editor_choice))) => {
                work.editor_choice |= editor_choice;
                return Ok(Some(folded));
            }
            Ok(_) | Err(LayoutError::Unroutable(_)) => {}
            Err(error) => return Err(error),
        }
    }
    work.editor_choice |= baseline_choice;
    Ok(baseline)
}

fn draw_fans(
    g: &mut Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    fans: &[Fan],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Folded>> {
    if fans.is_empty() {
        return Ok(None);
    }
    let edge_count = c
        .links
        .len()
        .checked_add(c.loops.len())
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(c.nodes.len())?;
    work.charge(edge_count)?;
    let mut owner = filled(c.nodes.len(), None)?;
    for (id, fan) in fans.iter().enumerate() {
        for seat in &fan.members {
            work.visit(1)?;
            owner[seat.vertex as usize] = Some(id);
        }
    }
    let mut local = Graph {
        direction: graph.direction,
        nodes: reserved(c.nodes.len())?,
        edges: reserved(edge_count)?,
        ..Graph::default()
    };
    let mut remap = filled(c.nodes.len(), NodeId(0))?;
    let mut original = reserved(c.nodes.len())?;
    for (vertex, (node, parent)) in c.nodes.iter().zip(&owner).enumerate() {
        work.visit(1)?;
        let node = if let Some(id) = *parent {
            if fans[id].representative().vertex as usize != vertex {
                continue;
            }
            NodeSpec::new(fans[id].size, node.seq)
        } else {
            *node
        };
        remap[vertex] = NodeId(local.nodes.len() as u32);
        original.push(vertex);
        local.nodes.push(node);
    }
    let mut edges = reserved(edge_count)?;
    for (from, to, edge) in c
        .links
        .iter()
        .map(|link| (link.from, link.to, link.edge))
        .chain(c.loops.iter().map(|link| (link.node, link.node, link.edge)))
    {
        work.visit(1)?;
        let mut spec = graph.edges[edge as usize];
        spec.source = remap[from as usize].into();
        spec.target = remap[to as usize].into();
        let origin = match owner[from as usize].or(owner[to as usize]) {
            Some(id) if fans[id].representative().leaf.edge == edge => {
                fans[id].guide(&mut spec, graph.direction, options.routing, work)?;
                EdgeOrigin::Fan(id)
            }
            Some(_) => continue,
            None => EdgeOrigin::Ordinary(edge),
        };
        edges.push(origin);
        local.edges.push(spec);
    }
    let reduced = validate::collect(&local, options, true, work)?
        .pop()
        .ok_or(PRECISION)?;
    let (orientation, _) = prepare_component(&reduced, &local, options, work, g)?;
    let dummies = g.rank.len() - reduced.nodes.len();
    let mut fallbacks = 0;
    let mut reversed = 0;
    let guides = draw_component(g, &reduced, &orientation, &local, options, work)?;
    work.charge(c.nodes.len())?;
    work.charge(edge_count)?;
    let mut result = Drawing {
        nodes: filled(c.nodes.len(), Rect::default())?,
        edges: reserved(edge_count)?,
    };
    for (&vertex, &rect) in original.iter().zip(&guides.nodes) {
        work.visit(1)?;
        result.nodes[vertex] = rect;
    }
    for (edge, mut geometry) in guides.edges {
        work.visit(1)?;
        reversed += usize::from(geometry.reversed_for_ranking);
        let direct = g.direct.get(edge as usize).copied().unwrap_or(false);
        match edges[edge as usize] {
            EdgeOrigin::Ordinary(edge) => {
                fallbacks += usize::from(direct);
                // The guide scene contains proxies in place of the final leaves and captions.
                geometry.corridor_clearance = 0.0;
                result.edges.push((edge, geometry));
            }
            EdgeOrigin::Fan(id) => {
                let fan = &fans[id];
                if direct {
                    fallbacks += fan.members.len();
                }
                let proxy = remap[fan.representative().vertex as usize];
                fan.expand_route(guides.nodes[proxy.0 as usize], &geometry, &mut result, work)?;
            }
        }
    }
    Ok(Some(Folded {
        drawing: result,
        dummies,
        fallbacks,
        reversed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KnotKind, NoopWorkControl, OrderHint, ShapeContourHint, WidthPolicy, layout};

    fn fit(max_width: f64) -> Options {
        Options {
            width_policy: WidthPolicy::FitWidth(
                crate::FitWidthOptions::new(max_width).with_rank_folding(true),
            ),
            ..Options::default()
        }
    }

    fn labelled_fan(incoming: bool) -> Graph {
        let size = Size {
            width: 48.0,
            height: 24.0,
        };
        let nodes = (0..=6).map(|id| NodeSpec::new(size, id)).collect();
        let edges = (1..=6)
            .map(|leaf| {
                let (source, target) = if incoming { (leaf, 0) } else { (0, leaf) };
                let mut edge = EdgeSpec::new(NodeId(source).into(), NodeId(target).into());
                edge.label = Some(Size {
                    width: 22.0,
                    height: 13.0,
                });
                edge
            })
            .collect();
        Graph {
            nodes,
            edges,
            ..Graph::default()
        }
    }

    fn prepare(graph: &Graph, options: &Options, work: &mut Work<'_>) -> (Component, Expanded) {
        let component = validate::collect(graph, options, true, work)
            .unwrap()
            .pop()
            .unwrap();
        let mut expanded = Expanded::default();
        prepare_component(&component, graph, options, work, &mut expanded).unwrap();
        (component, expanded)
    }

    #[cfg(feature = "adaptive")]
    #[test]
    fn folded_outgoing_rows_keep_rank_reading_order() {
        let mut graph = labelled_fan(false);
        for direction in [Direction::Down, Direction::Up] {
            graph.direction = direction;
            let out = layout(&graph, &fit(175.0)).unwrap();
            let leaves = &out.nodes[1..];
            assert!(out.edges.iter().all(|route| route.shared_bus));
            assert!(leaves.windows(2).any(|pair| pair[0].y == pair[1].y));
            assert!(leaves.windows(2).any(|pair| pair[0].y < pair[1].y));
            assert!(leaves.windows(2).all(|pair| {
                pair[0].y < pair[1].y || (pair[0].y == pair[1].y && pair[0].x < pair[1].x)
            }));
        }
    }

    #[test]
    fn folded_fan_guides_join_the_spine_at_the_proxy_face() {
        for (incoming, direction) in [
            (false, Direction::Down),
            (true, Direction::Down),
            (false, Direction::Up),
            (true, Direction::Up),
        ] {
            let mut graph = labelled_fan(incoming);
            graph.direction = direction;
            let options = fit(100.0);
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let (c, mut expanded) = prepare(&graph, &options, &mut work);
            let leaves = leaves(&expanded, &c, &graph, &mut work).unwrap();
            let fan_layout = FanLayout::new(direction, &options);
            let (fans, _) =
                plans(&expanded, &c, &leaves, fan_layout, 100.0, false, &mut work).unwrap();
            assert_eq!(fans.len(), 1);
            let fan = &fans[0];
            let drawing = draw_fans(&mut expanded, &c, &graph, &options, &fans, &mut work)
                .unwrap()
                .unwrap()
                .drawing;
            let seat = fan.representative();
            let leaf = drawing.nodes[seat.vertex as usize];
            let x = leaf.x - seat.rect.x + fan.lane;
            let y = leaf.y - seat.rect.y + if incoming { fan.size.height } else { 0.0 };
            for (_, route) in drawing.edges {
                assert!(
                    route.points.windows(2).any(|pair| {
                        let (dock, spine) = if incoming {
                            (pair[1], pair[0])
                        } else {
                            (pair[0], pair[1])
                        };
                        (dock.x - x).abs() < 1e-9
                            && (dock.y - y).abs() < 1e-9
                            && spine.x == dock.x
                            && spine.axis == Axis::Vertical
                            && spine.kind == KnotKind::GapBoundary
                            && if incoming {
                                spine.y < dock.y
                            } else {
                                spine.y > dock.y
                            }
                    }),
                    "{direction:?}, incoming={incoming}: {:?}",
                    route.points
                );
            }
        }
    }

    #[test]
    fn folded_fan_keeps_the_measured_runways_at_the_hub_and_each_leaf() {
        for incoming in [false, true] {
            for routing in [RoutingStyle::Curved, RoutingStyle::Orthogonal] {
                let mut graph = labelled_fan(incoming);
                let marker = MarkerMetrics {
                    length: 8.0,
                    width: 6.0,
                };
                for (i, edge) in graph.edges.iter_mut().enumerate() {
                    edge.start_marker = marker;
                    edge.end_marker = marker;
                    edge.shaft_width = if i == 4 { 18.0 } else { 2.0 };
                    edge.set_marker_runways([35.0 + 6.0 * i as f64, 67.0 - 4.0 * i as f64]);
                }
                let options = Options {
                    routing,
                    ..fit(135.0)
                };
                let mut control = NoopWorkControl;
                let mut work = Work::new(&mut control);
                let (c, mut expanded) = prepare(&graph, &options, &mut work);
                let folded = fold(&mut expanded, &c, &graph, &options, 135.0, &mut work)
                    .unwrap()
                    .expect("a wide fan should fold");
                assert_eq!(folded.drawing.edges.len(), graph.edges.len());
                for (id, edge) in folded.drawing.edges {
                    assert!(edge.shared_bus);
                    let lead = |tip: RoutePoint, from: &[RoutePoint]| {
                        from.iter()
                            .take_while(|p| p.x == tip.x)
                            .map(|p| (p.y - tip.y).abs())
                            .fold(0.0, f64::max)
                    };
                    let points = edge.points;
                    let start = lead(points[0], &points);
                    let end = points
                        .iter()
                        .rev()
                        .take_while(|p| p.x == points.last().unwrap().x)
                        .map(|p| (p.y - points.last().unwrap().y).abs())
                        .fold(0.0, f64::max);
                    let [source, target] = graph.edges[id as usize].marker_runways();
                    assert!(
                        start + 1e-6 >= source,
                        "incoming={incoming}, {routing:?}, edge {id}"
                    );
                    assert!(
                        end + 1e-6 >= target,
                        "incoming={incoming}, {routing:?}, edge {id}"
                    );
                }
            }
        }
    }

    #[test]
    fn expansion_clears_the_certificate_on_an_ordinary_edge() {
        let mut graph = labelled_fan(false);
        graph.nodes.push(NodeSpec::new(
            Size {
                width: 48.0,
                height: 24.0,
            },
            7,
        ));
        graph.nodes.push(NodeSpec::new(
            Size {
                width: 48.0,
                height: 24.0,
            },
            8,
        ));
        for (from, to) in [(7, 0), (8, 7)] {
            graph
                .edges
                .push(EdgeSpec::new(NodeId(from).into(), NodeId(to).into()));
        }
        let options = fit(135.0);
        let natural = layout(&graph, &Options::default()).unwrap();
        assert!(natural.edges[7].corridor_clearance > 0.0);

        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let (c, mut expanded) = prepare(&graph, &options, &mut work);
        let folded = fold(&mut expanded, &c, &graph, &options, 135.0, &mut work)
            .unwrap()
            .expect("the component should fold");
        let (_, stem) = folded
            .drawing
            .edges
            .iter()
            .find(|(id, _)| *id == 7)
            .unwrap();
        assert!(!stem.shared_bus);
        assert_eq!(stem.corridor_clearance, 0.0);
    }

    #[cfg(feature = "adaptive")]
    #[test]
    fn fit_width_regroups_s102_leaves_across_through_nodes_without_crossings() {
        // S102 has sixteen service branches, three onward to the sink, and two feedback edges.
        let nodes = (0..=17)
            .map(|id| {
                let (width, height) = match id {
                    0 => (174.0, 54.0),
                    17 => (64.0, 64.0),
                    _ => (152.0, 40.0),
                };
                NodeSpec::new(Size { width, height }, id)
            })
            .collect();
        let edge = |from, to, caption: Option<f64>| {
            let mut edge = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
            edge.label = caption.map(|width| Size {
                width,
                height: 18.0,
            });
            edge.end_marker = MarkerMetrics {
                length: 10.0,
                width: 8.0,
            };
            edge
        };
        let edges = (1..=16)
            .map(|service| edge(0, service, Some(25.0)))
            .chain([1, 8, 16].map(|service| edge(service, 17, None)))
            .chain([edge(17, 0, Some(37.0)), edge(17, 0, Some(48.0))])
            .collect();
        let graph = Graph {
            nodes,
            edges,
            ..Graph::default()
        };
        let limit = 520.0;
        let options = fit(limit);
        let out = layout(&graph, &options).unwrap();
        let folded = (2..8).chain(9..16);
        assert!(folded.clone().all(|id| out.edges[id - 1].shared_bus));
        assert!(folded.clone().all(|id| out.nodes[id].x == out.nodes[2].x));
        let mut previous = f64::NEG_INFINITY;
        for id in folded {
            assert!(out.nodes[id].y > previous, "service {id} out of order");
            previous = out.nodes[id].y;
        }
        assert!(
            [1, 8, 16]
                .into_iter()
                .all(|id| !out.edges[id - 1].shared_bus)
        );
        assert_eq!(out.stats.routed_crossings, 0);

        let mut options = options;
        options.spacing.node *= 0.5;
        options.spacing.rank *= 0.75;
        // The regular fold trial keeps ordinary captions in the reduced layered graph.
        options.inline_labels = false;
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let (c, mut expanded) = prepare(&graph, &options, &mut work);
        let leaves = leaves(&expanded, &c, &graph, &mut work).unwrap();
        let fan_layout = FanLayout::new(graph.direction, &options);
        let (contiguous, _) =
            plans(&expanded, &c, &leaves, fan_layout, limit, false, &mut work).unwrap();
        assert_eq!(contiguous.len(), 2);
        let baseline = draw_fans(&mut expanded, &c, &graph, &options, &contiguous, &mut work)
            .unwrap()
            .unwrap();
        let baseline_width = baseline.width(&graph, &mut work).unwrap();
        assert!(
            out.bounds.width < baseline_width,
            "{:.2} >= {baseline_width:.2}",
            out.bounds.width
        );
    }

    #[test]
    fn folded_fan_proxy_does_not_inherit_leaf_contour_or_port_metadata() {
        let mut graph = Graph::default();
        graph.nodes.push(NodeSpec::new(
            Size {
                width: 80.0,
                height: 40.0,
            },
            0,
        ));
        for seq in 1..=12u32 {
            let mut leaf = NodeSpec::new(
                Size {
                    width: 60.0,
                    height: 60.0,
                },
                seq,
            );
            leaf.contour = ShapeContourHint::Diamond;
            leaf.port_span = Some(0.0);
            leaf.split_incoming_ports = true;
            leaf.order_hint = Some(OrderHint {
                rank: 5,
                cross_key: 999.0,
            });
            graph.nodes.push(leaf);
            graph
                .edges
                .push(EdgeSpec::new(NodeId(0).into(), NodeId(seq).into()));
        }
        let options = Options {
            width_policy: WidthPolicy::FitWidth(
                crate::FitWidthOptions::new(240.0)
                    .with_turn_breakpoint(0.0)
                    .with_rank_folding(true),
            ),
            ..Options::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let c = validate::collect(&graph, &options, true, &mut work)
            .unwrap()
            .pop()
            .unwrap();
        let mut expanded = Expanded::default();
        prepare_component(&c, &graph, &options, &mut work, &mut expanded).unwrap();
        let folded = fold(&mut expanded, &c, &graph, &options, 240.0, &mut work)
            .unwrap()
            .expect("wide diamond fan should fold");
        assert_eq!(folded.drawing.nodes.len(), graph.nodes.len());

        #[cfg(feature = "adaptive")]
        {
            let out = layout(&graph, &options).unwrap();
            assert!(out.nodes.iter().all(|r| r.x.is_finite() && r.y.is_finite()));
            assert!(
                out.edges
                    .iter()
                    .flat_map(|e| &e.points)
                    .all(|p| p.x.is_finite() && p.y.is_finite())
            );
        }
    }

    #[test]
    fn may_fold_guards_out_of_bounds_node_ids() {
        let graph = Graph {
            nodes: vec![NodeSpec::new(
                Size {
                    width: 40.0,
                    height: 24.0,
                },
                0,
            )],
            edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(99).into())],
            ..Graph::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        assert!(!may_fold(&graph, &mut work).unwrap());
    }
}
