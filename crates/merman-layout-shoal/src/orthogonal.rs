//! Improve completed routes within their layout scope while retaining contacts and marker leads.

mod channels;

use crate::flat::ComponentCache;
use crate::geom::{Bounds, Bvh, BvhEntry, CrossingLeg};
use crate::ortho::{OrthoRequest, OrthoRouter, OrthoSegment};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, EdgeGeometry, EdgeSpec, Endpoint, Graph, LayoutError, LayoutOutput, MIN_MARKER_LEAD,
    Options, Point, Rect, RoutePoint, RoutingStyle, Side, Size, Solved,
};
use std::ops::ControlFlow::Continue;

const MAX_ROUTES: usize = 256;
const MAX_BODIES: usize = 512;

pub(crate) fn refine(
    graph: &Graph,
    drawing: &mut Solved,
    options: &Options,
    work: &mut Work<'_>,
    mut cache: Option<&mut ComponentCache>,
) -> LayoutResult<()> {
    if options.routing != RoutingStyle::Orthogonal
        || options.caps.max_ortho_grid_nodes == 0
        || graph.edges.len() > MAX_ROUTES
        || graph.nodes.len().saturating_add(graph.groups.len()) > MAX_BODIES
    {
        return Ok(());
    }
    if let Some(cache) = cache.as_deref_mut()
        && let Some(refinement) = cache.replay_refinement(graph, &drawing.output, options, work)?
    {
        refinement.apply(drawing);
        return Ok(());
    }
    let trial = work.compare(|trial| measured_refinement(graph, drawing, options, trial));
    let Some(Some(refinement)) = (match trial {
        Ok(result) => result,
        Err(LayoutError::Unroutable(_) | LayoutError::AllocationLimit) => None,
        Err(error) => return Err(error),
    }) else {
        return Ok(());
    };
    if let Some(cache) = cache {
        cache.remember_refinement(graph, &drawing.output, options, &refinement, work)?;
    }
    refinement.apply(drawing);
    Ok(())
}

type Changes = Vec<Option<Vec<RoutePoint>>>;

#[derive(Debug)]
pub(crate) struct Refinement {
    pub(crate) changes: Changes,
    pub(crate) crossings: RefinementCrossings,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RefinementCrossings {
    Removed(u64),
    Measured(u64),
}

impl Refinement {
    fn apply(self, drawing: &mut Solved) {
        for (geom, change) in drawing.output.edges.iter_mut().zip(self.changes) {
            if let Some(points) = change {
                geom.points = points;
                geom.corridor_clearance = 0.0;
            }
        }
        let crossings = &mut drawing.output.stats.routed_crossings;
        match self.crossings {
            // A packed flat scene can be replayed by either layout entrypoint. Apply the
            // reduction to this solve's count, which may be deferred in geometry-only solves.
            RefinementCrossings::Removed(removed) => *crossings = crossings.saturating_sub(removed),
            RefinementCrossings::Measured(total) => {
                *crossings = total;
                drawing.exact_crossings = true;
            }
        }
    }
}

fn measured_refinement(
    graph: &Graph,
    solved: &mut Solved,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Refinement>> {
    let (mut changes, removed) = route(graph, &solved.output, options, work)?;
    if !changes.iter().any(Option::is_some) {
        return Ok(None);
    }
    solved.measure_crossings(graph, options.routing, work)?;
    let drawing = &mut solved.output;
    if graph.groups.is_empty() && graph.lane_order.is_empty() {
        return Ok(Some(Refinement {
            changes,
            crossings: RefinementCrossings::Removed(removed),
        }));
    }
    let before = drawing.stats.routed_crossings;
    let swap = |drawing: &mut LayoutOutput, changes: &mut Changes| {
        for (edge, points) in drawing.edges.iter_mut().zip(changes) {
            if let Some(points) = points {
                std::mem::swap(&mut edge.points, points);
            }
        }
    };
    work.charge(changes.len())?;
    swap(drawing, &mut changes);
    let after = crate::scoped_crossings(
        graph,
        drawing,
        options.routing,
        before.saturating_add(1),
        work,
    );
    swap(drawing, &mut changes);
    let after = after?;
    Ok((after <= before).then_some(Refinement {
        changes,
        crossings: RefinementCrossings::Measured(after),
    }))
}

fn route(
    graph: &Graph,
    drawing: &LayoutOutput,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<(Changes, u64)> {
    let root = graph.groups.len();
    work.charge(graph.edges.len() + root + 1)?;
    let mut scopes = filled(root + 1, Vec::<usize>::new())?;
    let mut fixed = filled(graph.edges.len(), false)?;
    let mut truncated = filled(graph.edges.len(), false)?;
    let mut pinned_knots = reserved(drawing.border_stitches.len())?;
    for stitch in &drawing.border_stitches {
        work.visit(1)?;
        fixed[stitch.edge.0 as usize] = true;
        pinned_knots.push((stitch.edge.0 as usize, stitch.point as usize));
    }
    work.charge_sort(pinned_knots.len())?;
    pinned_knots.sort_unstable();
    work.check()?;
    for t in &drawing.truncated_routes {
        work.visit(1)?;
        fixed[t.edge.0 as usize] = true;
        truncated[t.edge.0 as usize] = true;
    }
    let mut all_nudge_edges = Vec::new();
    let mut has_extra_nudge = false;
    for (edge, spec) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        let eligible_nudge = !truncated[edge]
            && !drawing.edges[edge].shared_bus
            && spec.source != spec.target
            && drawing.edges[edge].points.len() >= 4;
        let mut in_scope = false;
        if let (Endpoint::Node(s), Endpoint::Node(t)) = (spec.source, spec.target) {
            let (ss, ts) = (
                graph.nodes[s.0 as usize].parent,
                graph.nodes[t.0 as usize].parent,
            );
            if !fixed[edge]
                && !drawing.edges[edge].shared_bus
                && s != t
                && ss == ts
                && unlabelled(spec)
            {
                push(&mut scopes[ss.map_or(root, |g| g.0 as usize)], edge)?;
                in_scope = true;
            }
        }
        if eligible_nudge {
            push(&mut all_nudge_edges, edge)?;
            has_extra_nudge |= !in_scope;
        }
    }
    if scopes.iter().all(Vec::is_empty) && (!has_extra_nudge || all_nudge_edges.len() < 2) {
        return Ok((filled(graph.edges.len(), None)?, 0));
    }
    let mut routes = Routes::new(&drawing.edges, work)?;
    let mut removed_crossings = 0;
    let walls = obstacles(graph, drawing, work)?;
    let wall_bvh = if drawing.groups.is_empty() {
        None
    } else {
        work.charge(walls.len())?;
        let mut wb = reserved(walls.len())?;
        wb.extend(walls.iter().copied().map(Bounds::of));
        Some(Bvh::from_bounds(wb, work)?)
    };
    let root_bounds = root_bounds(drawing);
    let margin = options.spacing.edge * 0.5;
    let (mut local, mut child_bounds) = (Vec::new(), Vec::new());
    for (scope, edges) in scopes.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let bounds = drawing.groups.get(scope).map_or(root_bounds, |g| g.rect);
        let scope_walls: &[Rect] = if let Some(wall_bvh) = &wall_bvh {
            local.clear();
            child_bounds.clear();
            let parent = (scope != root).then_some(crate::GroupId(scope as u32));
            for g in &drawing.groups {
                work.visit(1)?;
                if g.parent == parent {
                    push(&mut local, g.rect)?;
                    push(&mut child_bounds, Bounds::of(g.rect))?;
                }
            }
            let query = Bounds::of(bounds).pad(margin);
            let _ = wall_bvh.visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(b) => Continue(b.overlaps(query)),
                    BvhEntry::Item(&wall) => {
                        if wall.overlaps(query) {
                            work.visit(child_bounds.len())?;
                            if !child_bounds.iter().any(|c| c.encloses(wall)) {
                                push(
                                    &mut local,
                                    Rect {
                                        x: wall.x[0],
                                        y: wall.y[0],
                                        width: wall.x[1] - wall.x[0],
                                        height: wall.y[1] - wall.y[0],
                                    },
                                )?;
                            }
                        }
                        Continue(true)
                    }
                })
            })?;
            &local
        } else {
            &walls
        };
        let mut router = OrthoRouter::new(
            scope_walls,
            options.spacing.edge,
            options.caps.max_ortho_grid_nodes,
            work,
        )?;
        for &edge in edges {
            let geom = &drawing.edges[edge];
            let old = &geom.points;
            if let Some(cand) = propose(
                &mut router,
                &graph.edges[edge],
                geom,
                Some(bounds),
                options.spacing.edge,
                work,
            )? && !same_route(old, &cand, work)?
                && extent_preserved(old, &cand, root_bounds, work)?
            {
                let cand = Candidate::new(cand, work)?;
                let before =
                    routes.quality(edge, routes.edge_bounds[edge], routes.view(edge), work)?;
                let after = routes.quality(edge, cand.bounds, cand.view(), work)?;
                if after.overlaps <= before.overlaps && after.better_than(before) {
                    removed_crossings += before.crossings - after.crossings;
                    routes.replace(edge, cand, work)?;
                }
            }
            router.record_route(routes.points(edge), work)?;
        }
        removed_crossings += channels::Scene {
            router: &router,
            graph,
            drawing,
            bounds,
            spacing: options.spacing.edge,
            pinned_knots: &[],
            respect_groups: false,
        }
        .nudge(edges, &mut routes, work)?;
    }
    if has_extra_nudge && all_nudge_edges.len() >= 2 {
        let router = OrthoRouter::new(
            &walls,
            options.spacing.edge,
            options.caps.max_ortho_grid_nodes,
            work,
        )?;
        removed_crossings += channels::Scene {
            router: &router,
            graph,
            drawing,
            bounds: root_bounds,
            spacing: options.spacing.edge,
            pinned_knots: &pinned_knots,
            respect_groups: !drawing.groups.is_empty(),
        }
        .nudge(&all_nudge_edges, &mut routes, work)?;
    }
    Ok((routes.changes, removed_crossings))
}

fn root_bounds(drawing: &LayoutOutput) -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        width: drawing.bounds.width,
        height: drawing.bounds.height,
    }
}

fn same_route(a: &[RoutePoint], b: &[RoutePoint], work: &mut Work<'_>) -> LayoutResult<bool> {
    if a.len() != b.len() {
        return Ok(false);
    }
    work.visit(a.len())?;
    Ok(a == b)
}

fn extent_preserved(
    old: &[RoutePoint],
    new: &[RoutePoint],
    bounds: Rect,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let touches = |pts: &[RoutePoint]| {
        pts.iter().fold(0u8, |f, p| {
            f | u8::from(p.x == bounds.x)
                | (u8::from(p.y == bounds.y) << 1)
                | (u8::from(p.x == bounds.x + bounds.width) << 2)
                | (u8::from(p.y == bounds.y + bounds.height) << 3)
        })
    };
    work.visit(old.len() + new.len())?;
    Ok(touches(old) & !touches(new) == 0)
}

fn unlabelled(spec: &EdgeSpec) -> bool {
    spec.label.is_none() && spec.start_label.is_none() && spec.end_label.is_none()
}

fn obstacles(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Rect>> {
    work.charge(drawing.nodes.len() + drawing.groups.len() + drawing.edges.len())?;
    let mut walls = reserved(drawing.nodes.len())?;
    walls.extend_from_slice(&drawing.nodes);
    for (spec, group) in graph.groups.iter().zip(&drawing.groups) {
        if let (Some(size), Some(center)) = (spec.title, group.title_center) {
            push(&mut walls, label(center, size))?;
        }
    }
    for (spec, geom) in graph.edges.iter().zip(&drawing.edges) {
        for (size, center) in [
            (spec.label, geom.label_center),
            (spec.start_label, geom.start_label_center),
            (spec.end_label, geom.end_label_center),
        ] {
            if let (Some(size), Some(center)) = (size, center) {
                push(&mut walls, label(center, size))?;
            }
        }
        let runways = spec.marker_runways();
        let widths = spec.port_widths();
        for (end, (side, contact)) in [
            (geom.ports.0, geom.points.first()),
            (geom.ports.1, geom.points.last()),
        ]
        .into_iter()
        .enumerate()
        {
            let width = widths[end];
            if width > 0.0
                && let Some(&contact) = contact
            {
                let runway = runways[end].max(MIN_MARKER_LEAD);
                let mut dist = runway * 0.5;
                if !graph.lane_order.is_empty() {
                    let next = if end == 0 {
                        geom.points.get(1)
                    } else {
                        geom.points.iter().rev().nth(1)
                    };
                    if next.is_some_and(|p| match side {
                        Side::Top => p.y > contact.y,
                        Side::Right => p.x < contact.x,
                        Side::Bottom => p.y < contact.y,
                        Side::Left => p.x > contact.x,
                    }) {
                        dist = -dist;
                    }
                }
                let at = offset(contact, side, dist);
                let (width, height) = if side.axis() == Axis::Horizontal {
                    (runway, width)
                } else {
                    (width, runway)
                };
                push(&mut walls, label(point(at), Size { width, height }))?;
            }
        }
    }
    Ok(walls)
}

fn label(center: Point, size: Size) -> Rect {
    Rect {
        x: center.x - size.width * 0.5,
        y: center.y - size.height * 0.5,
        width: size.width,
        height: size.height,
    }
}

fn point(knot: RoutePoint) -> Point {
    Point {
        x: knot.x,
        y: knot.y,
    }
}

fn offset(knot: RoutePoint, side: Side, distance: f64) -> RoutePoint {
    let (dx, dy) = match side {
        Side::Left => (-distance, 0.0),
        Side::Right => (distance, 0.0),
        Side::Top => (0.0, -distance),
        Side::Bottom => (0.0, distance),
    };
    RoutePoint::new(knot.x + dx, knot.y + dy, side.axis())
}

fn distance(from: RoutePoint, to: RoutePoint, side: Side) -> Option<f64> {
    match side {
        Side::Left if from.y == to.y => Some(from.x - to.x),
        Side::Right if from.y == to.y => Some(to.x - from.x),
        Side::Top if from.x == to.x => Some(from.y - to.y),
        Side::Bottom if from.x == to.x => Some(to.y - from.y),
        _ => None,
    }
}

fn lead(
    mut knots: impl Iterator<Item = RoutePoint>,
    side: Side,
    runway: f64,
    margin: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<RoutePoint>> {
    let Some(contact) = knots.next() else {
        return Ok(None);
    };
    let required = runway.max(MIN_MARKER_LEAD) + margin;
    let mut last = 0.0;
    for knot in knots {
        work.visit(1)?;
        let Some(at) = distance(contact, knot, side) else {
            break;
        };
        if at < last {
            break;
        }
        if at >= required {
            return Ok(Some(offset(contact, side, required)));
        }
        last = at;
    }
    Ok(None)
}

fn propose(
    router: &mut OrthoRouter,
    spec: &EdgeSpec,
    geom: &EdgeGeometry,
    bounds: Option<Rect>,
    spacing: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [first, .., last] = geom.points.as_slice() else {
        return Ok(None);
    };
    let knots = geom.points.iter().copied();
    let (start_side, end_side) = geom.ports;
    let [start_runway, end_runway] = spec.marker_runways();
    let Some(start) = lead(knots.clone(), start_side, start_runway, spacing * 0.5, work)? else {
        return Ok(None);
    };
    let Some(end) = lead(knots.rev(), end_side, end_runway, spacing * 0.5, work)? else {
        return Ok(None);
    };
    if point(start) == point(end) {
        return Ok(None);
    }
    let req = OrthoRequest {
        start,
        end,
        start_side: Some(start_side),
        end_side: Some(end_side),
        bounds,
    };
    let Some(mut route) = router.route(req, work)? else {
        return Ok(None);
    };
    work.charge(route.len() + 2)?;
    route
        .try_reserve(2)
        .map_err(|_| LayoutError::AllocationLimit)?;
    route.insert(
        0,
        RoutePoint {
            axis: start_side.axis(),
            ..*first
        },
    );
    route.push(RoutePoint {
        axis: end_side.axis(),
        ..*last
    });
    // The span router keeps its fixed endpoint knots. With the port leads restored,
    // each axis must describe the preceding leg of the complete route.
    let mut previous = route[0];
    for next in &mut route[1..] {
        if previous.x != next.x {
            next.axis = Axis::Horizontal;
        } else if previous.y != next.y {
            next.axis = Axis::Vertical;
        }
        previous = *next;
    }
    Ok(Some(route))
}

#[derive(Clone, Copy, Default)]
struct Quality {
    crossings: u64,
    overlaps: usize,
    bends: usize,
    length: f64,
}

impl Quality {
    fn better_than(&self, other: Self) -> bool {
        (self.crossings, self.overlaps, self.bends, self.length)
            < (other.crossings, other.overlaps, other.bends, other.length)
    }
}

struct Routes<'a> {
    original: &'a [EdgeGeometry],
    changes: Changes,
    edge_bounds: Vec<Bounds>,
    projections: Vec<Projection>,
    index: Bvh<usize>,
    indexed_bounds: Vec<Bounds>,
    dirty: Vec<usize>,
    is_dirty: Vec<bool>,
}

impl<'a> Routes<'a> {
    fn build_index(bounds: &[Bounds], work: &mut Work<'_>) -> LayoutResult<Bvh<usize>> {
        work.charge(bounds.len())?;
        let mut ids = reserved(bounds.len())?;
        ids.extend(0..bounds.len());
        Bvh::build_with_work(ids, |&edge| bounds[edge], work)
    }

    fn new(original: &'a [EdgeGeometry], work: &mut Work<'_>) -> LayoutResult<Self> {
        let n = original.len();
        let (mut edge_bounds, mut projections) = (reserved(n)?, reserved(n)?);
        for edge in original {
            let (bounds, projection) = Projection::new(&edge.points, work)?;
            edge_bounds.push(bounds);
            projections.push(projection);
        }
        let mut indexed_bounds = reserved(n)?;
        indexed_bounds.extend_from_slice(&edge_bounds);
        let index = Self::build_index(&edge_bounds, work)?;
        Ok(Self {
            original,
            changes: filled(n, None)?,
            edge_bounds,
            projections,
            index,
            indexed_bounds,
            dirty: Vec::new(),
            is_dirty: filled(n, false)?,
        })
    }

    fn points(&self, edge: usize) -> &[RoutePoint] {
        self.changes[edge]
            .as_deref()
            .unwrap_or(&self.original[edge].points)
    }

    fn view(&self, edge: usize) -> RouteView<'_> {
        RouteView {
            points: self.points(edge),
            projection: &self.projections[edge],
        }
    }

    fn replace(
        &mut self,
        edge: usize,
        candidate: Candidate,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.edge_bounds[edge] = candidate.bounds;
        self.projections[edge] = candidate.projection;
        self.changes[edge] = Some(candidate.points);
        if !self.indexed_bounds[edge].encloses(candidate.bounds) && !self.is_dirty[edge] {
            self.is_dirty[edge] = true;
            push(&mut self.dirty, edge)?;
            if self.dirty.len() >= 32.max(self.edge_bounds.len() / 8) {
                self.index = Self::build_index(&self.edge_bounds, work)?;
                self.indexed_bounds.clear();
                self.indexed_bounds.extend_from_slice(&self.edge_bounds);
                for edge in self.dirty.drain(..) {
                    self.is_dirty[edge] = false;
                }
            }
        }
        Ok(())
    }

    fn visit_overlaps(
        &self,
        query: Bounds,
        work: &mut Work<'_>,
        mut visit: impl FnMut(usize, &mut Work<'_>) -> LayoutResult<()>,
    ) -> LayoutResult<()> {
        let _ = self.index.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match entry {
                BvhEntry::Node(b) => Continue(b.overlaps(query)),
                BvhEntry::Item(&other) => {
                    if !self.is_dirty[other] && query.overlaps(self.edge_bounds[other]) {
                        visit(other, work)?;
                    }
                    Continue(true)
                }
            })
        })?;
        for &other in &self.dirty {
            work.visit(1)?;
            if query.overlaps(self.edge_bounds[other]) {
                visit(other, work)?;
            }
        }
        Ok(())
    }

    fn quality(
        &self,
        edge: usize,
        bounds: Bounds,
        route: RouteView<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Quality> {
        let mut quality = route.projection.shape;
        self.visit_overlaps(bounds, work, |other, work| {
            if other != edge {
                let (c, o) = intersections(route, self.view(other), work)?;
                quality.crossings += c;
                quality.overlaps += o;
            }
            Ok(())
        })?;
        Ok(quality)
    }
}

struct Candidate {
    points: Vec<RoutePoint>,
    bounds: Bounds,
    projection: Projection,
}

impl Candidate {
    fn new(points: Vec<RoutePoint>, work: &mut Work<'_>) -> LayoutResult<Self> {
        let (bounds, projection) = Projection::new(&points, work)?;
        Ok(Self {
            points,
            bounds,
            projection,
        })
    }

    fn view(&self) -> RouteView<'_> {
        RouteView {
            points: &self.points,
            projection: &self.projection,
        }
    }
}

#[derive(Clone, Copy)]
struct RouteView<'a> {
    points: &'a [RoutePoint],
    projection: &'a Projection,
}

#[derive(Clone, Copy)]
enum ProjectedLeg {
    Orthogonal(OrthoSegment),
    Diagonal,
    Point,
}

struct Projection {
    legs: ProjectedLegs,
    shape: Quality,
}

const INLINE_LEGS: usize = 8;

#[allow(clippy::large_enum_variant)]
enum ProjectedLegs {
    Inline {
        data: [ProjectedLeg; INLINE_LEGS],
        len: usize,
    },
    Long(Vec<ProjectedLeg>),
}

impl ProjectedLegs {
    fn new(len: usize) -> LayoutResult<Self> {
        if len <= INLINE_LEGS {
            Ok(Self::Inline {
                data: [ProjectedLeg::Point; INLINE_LEGS],
                len,
            })
        } else {
            Ok(Self::Long(reserved(len)?))
        }
    }

    fn store(&mut self, index: usize, leg: ProjectedLeg) {
        match self {
            Self::Inline { data, .. } => data[index] = leg,
            Self::Long(legs) => legs.push(leg),
        }
    }

    fn as_slice(&self) -> &[ProjectedLeg] {
        match self {
            Self::Inline { data, len } => &data[..*len],
            Self::Long(legs) => legs,
        }
    }
}

impl Projection {
    fn new(points: &[RoutePoint], work: &mut Work<'_>) -> LayoutResult<(Bounds, Self)> {
        let mut bounds = Bounds {
            x: [f64::INFINITY, f64::NEG_INFINITY],
            y: [f64::INFINITY, f64::NEG_INFINITY],
        };
        let mut legs = ProjectedLegs::new(points.len().saturating_sub(1))?;
        let (mut shape, mut prev) = (Quality::default(), None);
        work.visit(1)?;
        if let Some(&first) = points.first() {
            bounds.include(point(first));
        }
        for (index, pair) in points.windows(2).enumerate() {
            work.visit(1)?;
            let [a, b] = [pair[0], pair[1]];
            bounds.include(point(b));
            let leg = if point(a) == point(b) {
                ProjectedLeg::Point
            } else if let Some(line) = OrthoSegment::between(a, b) {
                let dir = (line.axis, a.x < b.x || a.y < b.y);
                shape.bends += usize::from(prev.is_some_and(|p| p != dir));
                prev = Some(dir);
                shape.length += line.max - line.min;
                ProjectedLeg::Orthogonal(line)
            } else {
                shape.bends += 2;
                shape.length += (a.x - b.x).abs() + (a.y - b.y).abs();
                prev = None;
                ProjectedLeg::Diagonal
            };
            legs.store(index, leg);
        }
        Ok((bounds, Self { legs, shape }))
    }
}

fn intersections(
    a: RouteView<'_>,
    b: RouteView<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<(u64, usize)> {
    const BATCH: usize = 128;
    let peer_legs = b.projection.legs.as_slice();
    if peer_legs.is_empty() {
        return Ok((0, 0));
    }
    let (mut crossed, mut overlaps) = (false, 0);
    for (i, &main) in a.projection.legs.as_slice().iter().enumerate() {
        for (chunk, peers) in peer_legs.chunks(BATCH).enumerate() {
            work.visit(peers.len())?;
            for (j, &peer) in peers.iter().enumerate() {
                let may_cross_at_knot = match (main, peer) {
                    (ProjectedLeg::Orthogonal(a), ProjectedLeg::Orthogonal(b))
                        if a.axis == b.axis =>
                    {
                        overlaps +=
                            usize::from(a.fixed == b.fixed && a.min < b.max && b.min < a.max);
                        !crossed && a.fixed == b.fixed && a.min <= b.max && b.min <= a.max
                    }
                    (ProjectedLeg::Orthogonal(a), ProjectedLeg::Orthogonal(b)) => {
                        if a.min < b.fixed && b.fixed < a.max && b.min < a.fixed && a.fixed < b.max
                        {
                            crossed = true;
                        }
                        !crossed
                            && a.min <= b.fixed
                            && b.fixed <= a.max
                            && b.min <= a.fixed
                            && a.fixed <= b.max
                    }
                    (ProjectedLeg::Point, _) | (_, ProjectedLeg::Point) => false,
                    _ => !crossed,
                };
                if may_cross_at_knot {
                    let j = chunk * BATCH + j;
                    crossed = crossing_leg(a.points, i, work)?
                        .crossing(crossing_leg(b.points, j, work)?)
                        .is_some();
                }
            }
        }
    }
    Ok((u64::from(crossed), overlaps))
}

fn crossing_leg(points: &[RoutePoint], i: usize, work: &mut Work<'_>) -> LayoutResult<CrossingLeg> {
    let (start, end) = (point(points[i]), point(points[i + 1]));
    for &p in &points[i + 2..] {
        work.visit(1)?;
        if point(p) != end {
            return Ok(CrossingLeg {
                start,
                end,
                next: Some(point(p)),
            });
        }
    }
    Ok(CrossingLeg {
        start,
        end,
        next: None,
    })
}

#[cfg(test)]
mod tests;
