//! Shared obstacle, contact, marker, label, and BVH clearance scene for flat post-routing passes.

mod certificate;

use super::{Component, Drawing, canonical_size, contour_inset, diamond_offset};
use crate::geom::{Bounds, BoundsIndex, Bvh, BvhEntry};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, MarkerMetrics, NodeSpec, Options,
    Point, PortContact, Rect, RoutePoint, RoutingStyle, ShapeContourHint, Side, Size, WorkError,
};
pub(super) use certificate::ShaftEnvelope;
use std::collections::HashSet;
use std::ops::ControlFlow::{self, Break, Continue};
use std::ops::Range;

pub(super) const MAX_SCENE_WALLS: usize = 16 * 1024;
const MAX_SCENE_KNOTS: usize = 2 * MAX_SCENE_WALLS;
// Limit speculative inline-label clearance search to two visits per supported wall on average.
const MAX_CLEARANCE_CHECKS: usize = 2 * MAX_SCENE_WALLS;

#[inline]
pub(super) fn point(knot: RoutePoint) -> Point {
    Point {
        x: knot.x,
        y: knot.y,
    }
}

#[inline]
pub(super) fn edge_nodes(c: &Component, index: usize) -> [usize; 2] {
    if let Some(link) = c.links.get(index) {
        [link.from as usize, link.to as usize]
    } else {
        [c.loops[index - c.links.len()].node as usize; 2]
    }
}

pub(super) fn contour_contact(
    drawing: &Drawing,
    component: &Component,
    direction: Direction,
    node: usize,
    side: Side,
    knot: RoutePoint,
) -> (Point, f64) {
    contact_on_contour(
        drawing.nodes[node],
        &component.nodes[node],
        direction,
        side,
        knot,
    )
}

fn contact_on_contour(
    rect: Rect,
    node: &NodeSpec,
    direction: Direction,
    side: Side,
    knot: RoutePoint,
) -> (Point, f64) {
    let mut at = point(knot);
    let center = rect.center();
    let offset = match side.axis() {
        Axis::Vertical => at.x - center.x,
        Axis::Horizontal => at.y - center.y,
    };
    let inset = contour_inset(*node, direction, side, offset);
    match side {
        Side::Top => at.y += inset,
        Side::Bottom => at.y -= inset,
        Side::Left => at.x += inset,
        Side::Right => at.x -= inset,
    }
    (at, inset)
}

/// Bound the measured box and any shifted diamond in the rectangle's axes.
pub(crate) fn node_envelope(
    rect: Rect,
    contour: ShapeContourHint,
    direction: Direction,
) -> (Bounds, Option<Bounds>) {
    let bounds = Bounds::of(rect);
    let diamond = diamond_offset(contour, direction).map(|offset| Bounds {
        x: bounds.x.map(|x| x + offset.x),
        y: bounds.y.map(|y| y + offset.y),
    });
    let envelope = diamond.map_or(bounds, |d| bounds.union(d));
    let diamond = diamond.filter(|d| d.finite() && d.has_area());
    (envelope, diamond)
}

pub(super) fn path_bounds(points: &[RoutePoint]) -> Bounds {
    let first = point(points[0]);
    let mut bounds = Bounds::between(first, first);
    for &p in &points[1..] {
        bounds.include(point(p));
    }
    bounds
}

pub(super) fn checked_rect(rect: Rect, precision: LayoutError) -> LayoutResult<Bounds> {
    let b = Bounds::of(rect);
    if !b.x[1].is_finite() || !b.y[1].is_finite() {
        return Err(WorkError::ArithmeticOverflow.into());
    }
    if (rect.width > 0.0 && b.x[1] <= b.x[0]) || (rect.height > 0.0 && b.y[1] <= b.y[0]) {
        return Err(precision);
    }
    Ok(b)
}

pub(super) fn checked_centered(
    p: Point,
    size: Size,
    precision: LayoutError,
) -> LayoutResult<Bounds> {
    let b = Bounds::centered(p, size);
    if !b.finite() {
        return Err(WorkError::ArithmeticOverflow.into());
    }
    if (size.width > 0.0 && (p.x <= b.x[0] || b.x[1] <= p.x))
        || (size.height > 0.0 && (p.y <= b.y[0] || b.y[1] <= p.y))
    {
        return Err(precision);
    }
    Ok(b)
}

pub(super) fn blocks_ortho(bounds: Bounds, a: Point, b: Point) -> bool {
    let [x0, x1] = bounds.x;
    let [y0, y1] = bounds.y;
    if a.x == b.x {
        x0 < a.x && a.x < x1 && a.y.min(b.y).max(y0) < a.y.max(b.y).min(y1)
    } else {
        debug_assert_eq!(a.y, b.y);
        y0 < a.y && a.y < y1 && a.x.min(b.x).max(x0) < a.x.max(b.x).min(x1)
    }
}

pub(super) fn along_side(bounds: Bounds, side: Side) -> (f64, f64) {
    match side {
        Side::Right => (bounds.x[0], bounds.x[1]),
        Side::Left => (-bounds.x[1], -bounds.x[0]),
        Side::Bottom => (bounds.y[0], bounds.y[1]),
        Side::Top => (-bounds.y[1], -bounds.y[0]),
    }
}

pub(super) fn hits_diamond(rect: Bounds, diamond: Bounds, strict: bool) -> bool {
    let distance = |[a, b]: [f64; 2], [low, high]: [f64; 2]| {
        let half = (b - a) * 0.5;
        if half <= 0.0 {
            return 0.0;
        }
        let center = a.midpoint(b);
        (center - center.clamp(low, high)).abs() / half
    };
    let sum = distance(diamond.x, rect.x) + distance(diamond.y, rect.y);
    if strict { sum < 1.0 } else { sum <= 1.0 }
}

pub(super) fn hits_segment(
    rect: Bounds,
    bounds: Bounds,
    [reverse_x, reverse_y]: [bool; 2],
) -> bool {
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for ([low, high], [a, b], reverse) in
        [(rect.x, bounds.x, reverse_x), (rect.y, bounds.y, reverse_y)]
    {
        if a == b {
            if a < low || a > high {
                return false;
            }
        } else {
            // Reversing a segment can change rounding at a clipped boundary.
            let (a, b) = if reverse { (b, a) } else { (a, b) };
            let (p, q) = ((low - a) / (b - a), (high - a) / (b - a));
            enter = enter.max(p.min(q));
            leave = leave.min(p.max(q));
        }
    }
    enter <= leave
}

pub(super) fn hits_corner(rect: Bounds, bounds: Bounds, [high_x, high_y]: [bool; 2]) -> bool {
    let x = bounds.x[usize::from(high_x)];
    let y = bounds.y[usize::from(high_y)];
    let dx = (x - x.clamp(rect.x[0], rect.x[1])).abs();
    let dy = (y - y.clamp(rect.y[0], rect.y[1])).abs();
    dx / (bounds.x[1] - bounds.x[0]) + dy / (bounds.y[1] - bounds.y[0]) <= 1.0
}

pub(super) fn orthogonal_turn(
    previous: Point,
    bend: Point,
    next: Point,
    max_radius: f64,
) -> Option<Bounds> {
    let (mut horizontal, mut vertical) = (previous, next);
    if previous.x == bend.x && next.y == bend.y {
        (horizontal, vertical) = (next, previous);
    }
    if horizontal.y != bend.y || vertical.x != bend.x {
        return None;
    }
    let dx = horizontal.x - bend.x;
    let dy = vertical.y - bend.y;
    let radius = dx.abs().min(dy.abs()).min(max_radius);
    (radius > 0.0).then(|| {
        Bounds::between(
            bend,
            Point {
                x: bend.x + radius.copysign(dx),
                y: bend.y + radius.copysign(dy),
            },
        )
    })
}

fn aligned(a: Point, b: Point) -> bool {
    a.x == b.x || a.y == b.y
}

fn between(a: f64, b: f64, c: f64) -> bool {
    a.min(c) <= b && b <= a.max(c)
}

pub(super) fn simplify_knots(
    points: impl Iterator<Item = Point>,
    out: &mut Vec<Point>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    out.clear();
    for p in points {
        work.visit(1)?;
        if out.last() == Some(&p) {
            continue;
        }
        if let &[.., a, b] = out.as_slice()
            && (a.x == b.x && b.x == p.x && between(a.y, b.y, p.y)
                || a.y == b.y && b.y == p.y && between(a.x, b.x, p.x))
        {
            out.pop();
        }
        push(out, p)?;
    }
    Ok(())
}

/// Visits every finite placed label bound on `route`. Returns `Ok(false)` when any
/// center/size pair is mismatched or yields non-finite bounds.
pub(super) fn visit_edge_labels(
    route: &EdgeGeometry,
    spec: &EdgeSpec,
    direction: Direction,
    mut visit: impl FnMut(Bounds) -> LayoutResult<()>,
) -> LayoutResult<bool> {
    let mut complete = true;
    for (center, size) in [
        (route.label_center, spec.label),
        (route.start_label_center, spec.start_label),
        (route.end_label_center, spec.end_label),
    ] {
        match (center, size) {
            (None, None) => {}
            (Some(at), Some(size)) => {
                let bounds = Bounds::centered(at, canonical_size(direction, size));
                if bounds.finite() {
                    visit(bounds)?;
                } else {
                    complete = false;
                }
            }
            _ => complete = false,
        }
    }
    Ok(complete)
}

pub(super) fn consume_budget(
    remaining: &mut usize,
    units: usize,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let Some(left) = remaining.checked_sub(units) else {
        *remaining = 0;
        return Ok(false);
    };
    *remaining = left;
    work.visit(units)?;
    Ok(true)
}

pub(super) fn bvh_clear<T>(
    tree: &Bvh<T>,
    mut remaining: Option<&mut usize>,
    work: &mut Work<'_>,
    may_block: impl Fn(Bounds) -> bool,
    blocks: impl Fn(&T) -> bool,
) -> LayoutResult<bool> {
    let result = tree.visit(|entry| -> LayoutResult<ControlFlow<(), bool>> {
        if let Some(budget) = remaining.as_deref_mut() {
            if !consume_budget(budget, 1, work)? {
                return Ok(Break(()));
            }
        } else {
            work.visit(1)?;
        }
        Ok(match entry {
            BvhEntry::Node(bounds) => Continue(may_block(bounds)),
            BvhEntry::Item(item) if blocks(item) => Break(()),
            BvhEntry::Item(_) => Continue(true),
        })
    })?;
    Ok(result.is_continue())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WallOwner {
    Static,
    Node(u32),
    Edge(u32),
    Marker { edge: u32, end: u8 },
}

#[derive(Clone, Copy)]
pub(super) enum WallShape {
    Area,
    /// Envelope checked for shafts but excluded from label diamond checks (offset diamonds).
    ShaftOnly,
    Diamond {
        strict: bool,
    },
    Segment {
        reverse: [bool; 2],
    },
    Corner {
        high: [bool; 2],
    },
}

pub(super) struct Wall {
    pub(super) bounds: Bounds,
    pub(super) owner: WallOwner,
    pub(super) shape: WallShape,
}

impl Wall {
    fn blocks_label(&self, label: Bounds, own_edge: Option<u32>) -> bool {
        if own_edge.is_some_and(|e| self.owner == WallOwner::Edge(e))
            || !self.bounds.overlaps(label)
        {
            return false;
        }
        match self.shape {
            WallShape::Area => true,
            WallShape::ShaftOnly => false,
            WallShape::Diamond { strict } => hits_diamond(label, self.bounds, strict),
            WallShape::Segment { reverse } => hits_segment(label, self.bounds, reverse),
            WallShape::Corner { high } => hits_corner(label, self.bounds, high),
        }
    }
}

#[derive(Default)]
pub(super) struct Scene {
    walls: Vec<Wall>,
    knots: Vec<Point>,
    total_knots: usize,
    wall_limit: Option<usize>,
    knot_limit: Option<usize>,
}

impl Scene {
    fn bounded() -> Self {
        Self {
            wall_limit: Some(MAX_SCENE_WALLS),
            knot_limit: Some(MAX_SCENE_KNOTS),
            ..Self::default()
        }
    }

    fn add(
        &mut self,
        bounds: Bounds,
        owner: WallOwner,
        shape: WallShape,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if self.wall_limit.is_some_and(|cap| self.walls.len() == cap) || !bounds.finite() {
            return Ok(false);
        }
        work.visit(1)?;
        push(
            &mut self.walls,
            Wall {
                bounds,
                owner,
                shape,
            },
        )?;
        Ok(true)
    }

    fn area(&mut self, bounds: Bounds, work: &mut Work<'_>) -> LayoutResult<bool> {
        self.add(bounds, WallOwner::Static, WallShape::Area, work)
    }

    fn diamond(&mut self, bounds: Bounds, work: &mut Work<'_>) -> LayoutResult<bool> {
        self.add(
            bounds,
            WallOwner::Static,
            WallShape::Diamond { strict: false },
            work,
        )
    }

    fn marker(
        &mut self,
        tip: Point,
        side: Side,
        marker: MarkerMetrics,
        owner: WallOwner,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let Some(bounds) = Bounds::marker_footprint(tip, side, marker) else {
            return Ok(true);
        };
        self.add(bounds, owner, WallShape::Area, work)
    }

    fn stroke(
        &mut self,
        edge: usize,
        points: &[RoutePoint],
        style: RoutingStyle,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if let Some(limit) = self.knot_limit
            && points.len() > limit - self.total_knots
        {
            return Ok(false);
        }
        let edge = u32::try_from(edge).map_err(|_| WorkError::ArithmeticOverflow)?;
        self.total_knots += points.len();
        simplify_knots(points.iter().copied().map(point), &mut self.knots, work)?;
        let bends = style != RoutingStyle::Polyline;
        for i in 1..self.knots.len() {
            let (a, b) = (self.knots[i - 1], self.knots[i]);
            let bounds = Bounds::between(a, b);
            let shape = if bends && !aligned(a, b) {
                WallShape::Area
            } else {
                WallShape::Segment {
                    reverse: [a.x > b.x, a.y > b.y],
                }
            };
            if !self.add(bounds, WallOwner::Edge(edge), shape, work)? {
                return Ok(false);
            }
            if bends
                && let Some(&end) = self.knots.get(i + 1)
                && aligned(a, b)
                && aligned(b, end)
                && !aligned(a, end)
            {
                let bounds = Bounds::between(a, end);
                let shape = WallShape::Corner {
                    high: [b.x > bounds.x[0], b.y > bounds.y[0]],
                };
                if !self.add(bounds, WallOwner::Edge(edge), shape, work)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn add_labels(
        &mut self,
        route: &EdgeGeometry,
        spec: &EdgeSpec,
        direction: Direction,
        owner: WallOwner,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        for (at, size) in [
            (route.label_center, spec.label),
            (route.start_label_center, spec.start_label),
            (route.end_label_center, spec.end_label),
        ] {
            if let (Some(at), Some(size)) = (at, size)
                && !self.add(
                    Bounds::centered(at, canonical_size(direction, size)),
                    owner,
                    WallShape::Area,
                    work,
                )?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Build the bounded clearance scene used to place inline labels in an existing rank gap.
    pub(super) fn for_inline_labels(
        drawing: &Drawing,
        graph: &Graph,
        component: &Component,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Clearance>> {
        let mut scene = Self::bounded();
        scene.walls = reserved(drawing.nodes.len().min(MAX_SCENE_WALLS))?;
        for (index, &rect) in drawing.nodes.iter().enumerate() {
            let (_, diamond) = node_envelope(rect, component.nodes[index].contour, graph.direction);
            let added = match diamond {
                Some(d) => scene.diamond(d, work)?,
                None => scene.area(Bounds::of(rect), work)?,
            };
            if !added {
                return Ok(None);
            }
        }
        for (index, (id, route)) in drawing.edges.iter().enumerate() {
            work.visit(1)?;
            let spec = &graph.edges[*id as usize];
            if !scene.add_labels(route, spec, graph.direction, WallOwner::Static, work)? {
                return Ok(None);
            }
            let [first, .., last] = route.points.as_slice() else {
                return Ok(None);
            };
            let (start_tip, end_tip) = if let Some(&link) = component.links.get(index) {
                (
                    contour_contact(
                        drawing,
                        component,
                        graph.direction,
                        link.from as usize,
                        route.ports.0,
                        *first,
                    )
                    .0,
                    contour_contact(
                        drawing,
                        component,
                        graph.direction,
                        link.to as usize,
                        route.ports.1,
                        *last,
                    )
                    .0,
                )
            } else {
                (point(*first), point(*last))
            };
            if !scene.marker(
                start_tip,
                route.ports.0,
                spec.start_marker,
                WallOwner::Static,
                work,
            )? || !scene.marker(
                end_tip,
                route.ports.1,
                spec.end_marker,
                WallOwner::Static,
                work,
            )? || !scene.stroke(index, &route.points, options.routing, work)?
            {
                return Ok(None);
            }
        }
        Ok(Some(scene.into_clearance(work)?))
    }

    fn into_clearance(self, work: &mut Work<'_>) -> LayoutResult<Clearance> {
        Ok(Clearance {
            walls: Bvh::build_with_work(self.walls, |wall| wall.bounds, work)?,
            placed: BoundsIndex::default(),
            remaining: MAX_CLEARANCE_CHECKS,
        })
    }
}

// Two shafts, one corner, two markers and one center label.
pub(super) const MAX_DOCK_WALLS: usize = 6;

/// A decision pass keeps its fixed obstacles and refits the route tree by edge occurrence.
pub(super) struct DecisionScene {
    fixed: Bvh<Wall>,
    routes: Vec<DecisionNode>,
    walls: Vec<Bounds>,
    leaves: Vec<usize>,
    owner_ends: Vec<usize>,
}

struct DecisionNode {
    bounds: Option<Bounds>,
    parent: Option<usize>,
    end: usize,
    leaf: Option<DecisionLeaf>,
}

#[derive(Clone)]
struct DecisionLeaf {
    owner: usize,
    walls: Range<usize>,
}

struct DecisionSeed {
    bounds: Bounds,
    slot: usize,
    leaf: DecisionLeaf,
}

impl DecisionScene {
    pub(super) fn new(
        drawing: &Drawing,
        component: &Component,
        graph: &Graph,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut scene = Scene {
            walls: reserved(drawing.nodes.len())?,
            ..Scene::default()
        };
        // In a compound level, each child group and its title occupy a single proxy box.
        for (index, &rect) in drawing.nodes.iter().enumerate() {
            let owner = WallOwner::Node(index as u32);
            let (envelope, diamond) =
                node_envelope(rect, component.nodes[index].contour, graph.direction);
            if let Some(d) = diamond {
                if d == envelope {
                    scene.add(d, owner, WallShape::Diamond { strict: true }, work)?;
                } else {
                    scene.add(envelope, owner, WallShape::ShaftOnly, work)?;
                    scene.add(d, owner, WallShape::Diamond { strict: true }, work)?;
                }
            } else {
                scene.add(envelope, owner, WallShape::Area, work)?;
            }
        }
        let fixed = Bvh::build_with_work(scene.walls, |wall| wall.bounds, work)?;
        work.charge(drawing.edges.len())?;
        let mut walls = reserved(drawing.edges.len())?;
        let mut entries = reserved(drawing.edges.len())?;
        let mut owner_ends = reserved(drawing.edges.len())?;
        for (owner, (id, route)) in drawing.edges.iter().enumerate() {
            work.visit(1)?;
            let spec = &graph.edges[*id as usize];
            let [source, target] = edge_nodes(component, owner);
            let first_wall = walls.len();
            if let [first, middle @ .., last] = route.points.as_slice() {
                let start = contour_contact(
                    drawing,
                    component,
                    graph.direction,
                    source,
                    route.ports.0,
                    *first,
                )
                .0;
                let end = contour_contact(
                    drawing,
                    component,
                    graph.direction,
                    target,
                    route.ports.1,
                    *last,
                )
                .0;
                simplify_knots(
                    std::iter::once(start)
                        .chain(middle.iter().copied().map(point))
                        .chain(std::iter::once(end)),
                    &mut scene.knots,
                    work,
                )?;
                let mut add = |bounds: Bounds| -> LayoutResult<()> {
                    work.visit(1)?;
                    if bounds.finite() {
                        push(&mut walls, bounds)?;
                    }
                    Ok(())
                };
                for (i, pair) in scene.knots.windows(2).enumerate() {
                    let (a, b) = (pair[0], pair[1]);
                    add(Bounds::between(a, b))?;
                    if let Some(&c) = scene.knots.get(i + 2)
                        && let Some(bounds) = orthogonal_turn(a, b, c, f64::INFINITY)
                    {
                        add(bounds)?;
                    }
                }
                for bounds in [
                    Bounds::marker_footprint(start, route.ports.0, spec.start_marker),
                    Bounds::marker_footprint(end, route.ports.1, spec.end_marker),
                ]
                .into_iter()
                .flatten()
                {
                    add(bounds)?;
                }
                visit_edge_labels(route, spec, graph.direction, add)?;
            }
            let used = walls.len() - first_wall;
            // Small leaves keep long routes from turning every local query into a shaft scan.
            for (i, chunk) in walls[first_wall..].chunks(MAX_DOCK_WALLS).enumerate() {
                work.visit(chunk.len())?;
                let start = first_wall + i * MAX_DOCK_WALLS;
                let slot = entries.len();
                push(
                    &mut entries,
                    DecisionSeed {
                        bounds: chunk.iter().copied().reduce(Bounds::union).unwrap(),
                        slot,
                        leaf: DecisionLeaf {
                            owner,
                            walls: start..start + chunk.len(),
                        },
                    },
                )?;
            }
            let source_node = component.nodes[source];
            if owner < component.links.len()
                && source_node.allows_local_routing()
                && diamond_offset(source_node.contour, graph.direction).is_some()
                && used < MAX_DOCK_WALLS
            {
                let seed = Bounds::of(drawing.nodes[source]);
                let additional = MAX_DOCK_WALLS - used;
                work.charge(additional)?;
                walls
                    .try_reserve(additional)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                walls.resize(first_wall + MAX_DOCK_WALLS, seed);
                if used == 0 {
                    let slot = entries.len();
                    push(
                        &mut entries,
                        DecisionSeed {
                            bounds: seed,
                            slot,
                            leaf: DecisionLeaf {
                                owner,
                                walls: first_wall..first_wall,
                            },
                        },
                    )?;
                }
            }
            owner_ends.push(entries.len());
        }
        let count = entries.len();
        let capacity = count
            .checked_add(count.saturating_sub(1))
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(capacity)?;
        let mut index = Self {
            fixed,
            routes: reserved(capacity)?,
            walls,
            leaves: filled(count, 0)?,
            owner_ends,
        };
        if !entries.is_empty() {
            index.build_routes(&mut entries, None, work)?;
        }
        Ok(index)
    }

    fn build_routes(
        &mut self,
        entries: &mut [DecisionSeed],
        parent: Option<usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.visit(1)?;
        let at = self.routes.len();
        self.routes.push(DecisionNode {
            bounds: None,
            parent,
            end: at + 1,
            leaf: None,
        });
        if let [entry] = entries {
            self.leaves[entry.slot] = at;
            self.routes[at].bounds = (!entry.leaf.walls.is_empty()).then_some(entry.bounds);
            self.routes[at].leaf = Some(entry.leaf.clone());
            return Ok(());
        }
        work.visit(entries.len())?;
        let bounds = entries
            .iter()
            .map(|entry| entry.bounds)
            .reduce(Bounds::union)
            .unwrap();
        let horizontal = bounds.x[1] - bounds.x[0] >= bounds.y[1] - bounds.y[0];
        let center = |bounds: Bounds| {
            let [lo, hi] = if horizontal { bounds.x } else { bounds.y };
            lo.midpoint(hi)
        };
        let half = entries.len() / 2;
        work.charge(entries.len())?;
        entries.select_nth_unstable_by(half, |a, b| {
            center(a.bounds)
                .total_cmp(&center(b.bounds))
                .then(a.slot.cmp(&b.slot))
        });
        // A balanced split keeps the tree depth bounded by the bit width of the leaf count.
        work.check()?;
        let (left, right) = entries.split_at_mut(half);
        self.build_routes(left, Some(at), work)?;
        self.build_routes(right, Some(at), work)?;
        self.routes[at].end = self.routes.len();
        self.routes[at].bounds = self.branch_bounds(at);
        Ok(())
    }

    fn branch_bounds(&self, at: usize) -> Option<Bounds> {
        let left = &self.routes[at + 1];
        let right = &self.routes[left.end];
        match (left.bounds, right.bounds) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn clear(
        &self,
        bounds: Bounds,
        pair: [usize; 2],
        endpoints: Option<(usize, usize)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let overlaps = |other: Bounds| {
            if endpoints.is_some() {
                bounds.overlaps(other)
            } else {
                bounds.overlaps_strictly(other)
            }
        };
        if !bvh_clear(&self.fixed, None, work, overlaps, |wall| {
            if let WallOwner::Node(node) = wall.owner
                && endpoints.is_some_and(|(source, target)| {
                    node as usize == source || node as usize == target
                })
            {
                return false;
            }
            overlaps(wall.bounds)
                && (endpoints.is_some()
                    || match wall.shape {
                        WallShape::ShaftOnly => false,
                        WallShape::Diamond { strict } => hits_diamond(bounds, wall.bounds, strict),
                        _ => true,
                    })
        })? {
            return Ok(false);
        }
        let mut at = 0;
        while let Some(node) = self.routes.get(at) {
            work.visit(1)?;
            if !node.bounds.is_some_and(overlaps) {
                at = node.end;
                continue;
            }
            if let Some(leaf) = &node.leaf
                && !pair.contains(&leaf.owner)
            {
                work.visit(leaf.walls.len())?;
                if self.walls[leaf.walls.clone()].iter().copied().any(overlaps) {
                    return Ok(false);
                }
            }
            at += 1;
        }
        Ok(true)
    }

    pub(super) fn replace_pair(
        &mut self,
        pair: [(usize, [Option<Bounds>; MAX_DOCK_WALLS]); 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let slots = pair.each_ref().map(|(owner, _)| {
            let start = owner.checked_sub(1).map_or(0, |i| self.owner_ends[i]);
            start..self.owner_ends[*owner]
        });
        // Admit both updates before mutating either route. Each leaf changes at most one
        // root path and the replacement always fits into the first leaf's reserved walls.
        let height = self.routes.len().ilog2() as usize + 1;
        let visits = slots[0]
            .len()
            .checked_add(slots[1].len())
            .and_then(|count| count.checked_mul(height))
            .and_then(|visits| visits.checked_add(2 * MAX_DOCK_WALLS))
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(visits)?;
        for ((_, bounds), slots) in pair.into_iter().zip(slots) {
            let at = self.leaves[slots.start];
            let leaf = self.routes[at]
                .leaf
                .as_mut()
                .expect("route owner has a leaf");
            let mut end = leaf.walls.start;
            let mut envelope: Option<Bounds> = None;
            for bounds in bounds
                .into_iter()
                .flatten()
                .filter(|bounds| bounds.finite())
            {
                self.walls[end] = bounds;
                end += 1;
                envelope = Some(envelope.map_or(bounds, |old| old.union(bounds)));
            }
            leaf.walls.end = end;
            self.refit(at, envelope);
            for slot in slots.skip(1) {
                self.refit(self.leaves[slot], None);
            }
        }
        Ok(())
    }

    fn refit(&mut self, mut at: usize, mut bounds: Option<Bounds>) {
        while self.routes[at].bounds != bounds {
            self.routes[at].bounds = bounds;
            let Some(parent) = self.routes[at].parent else {
                break;
            };
            at = parent;
            bounds = self.branch_bounds(at);
        }
    }
}

pub(super) struct Clearance {
    walls: Bvh<Wall>,
    placed: BoundsIndex,
    remaining: usize,
}

impl Clearance {
    pub(super) fn exhausted(&self) -> bool {
        self.remaining == 0
    }

    pub(super) fn visit(&mut self, work: &mut Work<'_>) -> LayoutResult<bool> {
        consume_budget(&mut self.remaining, 1, work)
    }

    pub(super) fn reset_placements(&mut self) {
        self.placed = BoundsIndex::default();
    }

    pub(super) fn occupy(&mut self, label: Bounds, work: &mut Work<'_>) -> LayoutResult<()> {
        self.placed.insert_with_work(label, work)
    }

    pub(super) fn clear(
        &mut self,
        label: Bounds,
        own_stroke: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let own_edge = u32::try_from(own_stroke).ok();
        if !bvh_clear(
            &self.walls,
            Some(&mut self.remaining),
            work,
            |bounds| label.overlaps(bounds),
            |wall| wall.blocks_label(label, own_edge),
        )? {
            return Ok(false);
        }
        let remaining = &mut self.remaining;
        let blocked = self.placed.visit_overlaps_while(
            label,
            work,
            |work| consume_budget(remaining, 1, work),
            |_, _| Ok(true),
        )?;
        Ok(!blocked)
    }
}

/// Bound each marker at both its box and its contour contact.
pub(super) fn marker_footprints<'a>(
    route: &EdgeGeometry,
    spec: &EdgeSpec,
    direction: Direction,
    endpoint: impl Fn(usize) -> (Rect, &'a NodeSpec),
) -> [Option<Bounds>; 2] {
    let [first, .., last] = route.points.as_slice() else {
        return [None; 2];
    };
    // The port normals give the painter's departure and reverse arrival tangents.
    let footprint = |end, knot, side, marker| {
        let bounds = Bounds::marker_footprint(point(knot), side, marker)?;
        let (rect, node) = endpoint(end);
        if node.contour == ShapeContourHint::Rectangle {
            return Some(bounds);
        }
        let (at, _) = contact_on_contour(rect, node, direction, side, knot);
        Some(bounds.union(Bounds::marker(at, side, marker)))
    };
    [
        footprint(0, *first, route.ports.0, spec.start_marker),
        footprint(1, *last, route.ports.1, spec.end_marker),
    ]
}

#[derive(Clone, Copy)]
enum CertificateOwner {
    Label,
    Marker(u32, PortContact<usize>),
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CertificateStats {
    revoked_by_marker: usize,
    revoked_by_label: usize,
}

#[cfg(test)]
thread_local! {
    static REVOKED: std::cell::Cell<CertificateStats> = const {
        std::cell::Cell::new(CertificateStats { revoked_by_marker: 0, revoked_by_label: 0 })
    };
}

/// Restrict node-only corridor certificates to the final label and marker scene.
pub(super) fn certify_final_clearance(
    drawing: &mut Drawing,
    graph: &Graph,
    component: &Component,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.visit(drawing.edges.len())?;
    if !drawing
        .edges
        .iter()
        .any(|(_, route)| route.corridor_clearance > 0.0)
    {
        return Ok(());
    }
    let mut obstacles = reserved(drawing.edges.len())?;
    let mut marker_keys = HashSet::new();
    for (index, (id, route)) in drawing.edges.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        let labels_fit = visit_edge_labels(route, spec, graph.direction, |bounds| {
            push(&mut obstacles, (bounds, CertificateOwner::Label))
        })?;
        let mut markers_fit = true;
        let nodes = edge_nodes(component, index);
        let markers = marker_footprints(route, spec, graph.direction, |end| {
            let node = nodes[end];
            (drawing.nodes[node], &component.nodes[node])
        });
        let [first, .., last] = route.points.as_slice() else {
            continue;
        };
        for (end, bounds) in markers
            .into_iter()
            .enumerate()
            .filter_map(|(end, bounds)| Some((end, bounds?)))
        {
            work.visit(1)?;
            markers_fit &= bounds.finite();
            let node = nodes[end];
            let (knot, side) = [(*first, route.ports.0), (*last, route.ports.1)][end];
            let (contact, _) =
                contour_contact(drawing, component, graph.direction, node, side, knot);
            let key = PortContact::new(node, contact.x, contact.y);
            if marker_keys.len() == marker_keys.capacity() {
                work.visit(marker_keys.len().max(1))?;
                marker_keys
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
            }
            if marker_keys.insert((key, bounds.x.map(f64::to_bits), bounds.y.map(f64::to_bits))) {
                push(&mut obstacles, (bounds, CertificateOwner::Marker(*id, key)))?;
            }
        }
        if !labels_fit || !markers_fit {
            work.visit(drawing.edges.len())?;
            for (_, r) in &mut drawing.edges {
                r.corridor_clearance = 0.0;
            }
            return Ok(());
        }
    }
    if obstacles.is_empty() {
        return Ok(());
    }
    let tree = (obstacles.len() > 1)
        .then(|| Bvh::build_with_work(std::mem::take(&mut obstacles), |item| item.0, work))
        .transpose()?;
    for (index, (id, route)) in drawing.edges.iter_mut().enumerate() {
        work.visit(1)?;
        let margin = &mut route.corridor_clearance;
        if *margin <= 0.0 {
            continue;
        }
        let spec = &graph.edges[*id as usize];
        let (Some(shaft), [first, .., last]) = (
            ShaftEnvelope::new(&route.points, spec.marker_runways(), work)?,
            route.points.as_slice(),
        ) else {
            *margin = 0.0;
            continue;
        };
        let [source, target] = edge_nodes(component, index);
        let contacts = [
            PortContact::new(source, first.x, first.y),
            PortContact::new(target, last.x, last.y),
        ];
        let limit = |bounds, owner, margin: &mut f64, work: &mut Work<'_>| {
            if !matches!(owner, CertificateOwner::Marker(edge, key)
                if edge == *id || contacts.contains(&key))
            {
                *margin = shaft.limit(bounds, *margin, work)?;
                #[cfg(test)]
                if *margin == 0.0 {
                    REVOKED.with(|counts| {
                        let mut totals = counts.get();
                        match owner {
                            CertificateOwner::Label => totals.revoked_by_label += 1,
                            CertificateOwner::Marker(..) => totals.revoked_by_marker += 1,
                        }
                        counts.set(totals);
                    });
                }
            }
            Ok::<_, LayoutError>(())
        };
        if let Some(tree) = &tree {
            let _ = tree.visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(envelope) => Continue(shaft.may_limit(envelope, *margin, work)?),
                    BvhEntry::Item(&(bounds, owner)) => {
                        limit(bounds, owner, margin, work)?;
                        if *margin == 0.0 {
                            Break(())
                        } else {
                            Continue(true)
                        }
                    }
                })
            })?;
        } else {
            let (bounds, owner) = obstacles[0];
            limit(bounds, owner, margin, work)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeId, NoopWorkControl};

    #[test]
    fn foreign_markers_limit_clearance_at_box_and_contour_contacts() {
        REVOKED.with(std::cell::Cell::take);
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let route = |x, [start, end]: [f64; 2], corridor_clearance| EdgeGeometry {
            points: vec![
                RoutePoint::new(x, start, Axis::Vertical),
                RoutePoint::new(x, end, Axis::Vertical),
            ],
            ports: (Side::Bottom, Side::Top),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance,
            reversed_for_ranking: false,
        };
        let mut drawing = Drawing {
            nodes: vec![
                rect(-2.0, -10.0, 4.0, 10.0),
                rect(-2.0, 53.0, 4.0, 10.0),
                rect(6.0, 14.0, 40.0, 40.0),
                rect(6.0, 100.0, 40.0, 40.0),
            ],
            edges: vec![
                (0, route(0.0, [0.0, 53.0], 2.0)),
                (1, route(10.0, [54.0, 100.0], 0.0)),
            ],
        };
        let mut own = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
        let foreign = EdgeSpec::new(NodeId(2).into(), NodeId(3).into());
        own.start_marker = MarkerMetrics {
            length: 8.0,
            width: 4.0,
        };
        own.end_marker = own.start_marker;
        let mut graph = Graph {
            nodes: drawing
                .nodes
                .iter()
                .enumerate()
                .map(|(id, rect)| {
                    NodeSpec::new(
                        Size {
                            width: rect.width,
                            height: rect.height,
                        },
                        id as u32,
                    )
                })
                .collect(),
            edges: vec![own, foreign],
            ..Graph::default()
        };
        let mut component =
            super::super::validate::collect(&graph, &Options::default(), true, &mut work)
                .unwrap()
                .pop()
                .unwrap();
        certify_final_clearance(&mut drawing, &graph, &component, &mut work).unwrap();
        assert_eq!(drawing.edges[0].1.corridor_clearance, 2.0);

        graph.edges[1].start_marker = MarkerMetrics {
            length: 12.0,
            width: 22.0,
        };
        certify_final_clearance(&mut drawing, &graph, &component, &mut work).unwrap();
        assert_eq!(drawing.edges[0].1.corridor_clearance, 0.99);

        // The inset moves the foreign marker from y=54..66 to y=38..50, into the shaft.
        graph.nodes[2].contour = ShapeContourHint::Diamond;
        component.nodes[2].contour = graph.nodes[2].contour;
        drawing.edges[0].1.corridor_clearance = 2.0;
        certify_final_clearance(&mut drawing, &graph, &component, &mut work).unwrap();
        assert_eq!(drawing.edges[0].1.corridor_clearance, 0.0);
        assert_eq!(REVOKED.with(std::cell::Cell::take).revoked_by_marker, 1);
    }

    #[test]
    fn a_label_that_only_hits_the_centered_crossbar_corner_revokes_the_certificate() {
        REVOKED.with(std::cell::Cell::take);
        let mut graph = Graph {
            nodes: (0..3)
                .map(|id| {
                    NodeSpec::new(
                        Size {
                            width: 20.0,
                            height: 20.0,
                        },
                        id,
                    )
                })
                .collect(),
            edges: vec![
                EdgeSpec::new(NodeId(0).into(), NodeId(1).into()),
                EdgeSpec::new(NodeId(0).into(), NodeId(2).into()),
            ],
            ..Graph::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let component =
            super::super::validate::collect(&graph, &Options::default(), true, &mut work)
                .unwrap()
                .pop()
                .unwrap();
        let route = |x, margin| EdgeGeometry {
            points: vec![
                RoutePoint::new(0.0, 0.0, Axis::Vertical),
                RoutePoint::new(x, 80.0, Axis::Vertical),
            ],
            ports: (Side::Bottom, Side::Top),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: margin,
            reversed_for_ranking: false,
        };
        let mut drawing = Drawing {
            nodes: [(-10.0, -20.0), (190.0, 80.0), (10.0, 80.0)]
                .map(|(x, y)| Rect {
                    x,
                    y,
                    width: 20.0,
                    height: 20.0,
                })
                .to_vec(),
            edges: vec![(0, route(200.0, 4.0)), (1, route(20.0, 0.0))],
        };
        graph.edges[1].label = Some(Size {
            width: 3.0,
            height: 2.0,
        });
        drawing.edges[1].1.label_center = Some(Point { x: 7.5, y: 33.0 });
        certify_final_clearance(&mut drawing, &graph, &component, &mut work).unwrap();
        assert_eq!(drawing.edges[0].1.corridor_clearance, 0.0);
        assert_eq!(REVOKED.with(std::cell::Cell::take).revoked_by_label, 1);
    }

    #[test]
    fn a_linear_shaft_uses_segment_intersection_and_a_curved_shaft_reserves_its_sweep() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let points = [
            RoutePoint::new(0.0, 0.0, Axis::Vertical),
            RoutePoint::new(40.0, 40.0, Axis::Vertical),
        ];
        let hit = Bounds {
            x: [19.0, 21.0],
            y: [19.0, 21.0],
        };
        let corner = Bounds {
            x: [10.0, 12.0],
            y: [25.0, 27.0],
        };
        for (style, fits_corner) in [
            (RoutingStyle::Polyline, true),
            (RoutingStyle::Curved, false),
        ] {
            let mut scene = Scene::bounded();
            assert!(scene.stroke(1, &points, style, &mut work).unwrap());
            assert!(
                scene
                    .marker(
                        point(points[1]),
                        Side::Top,
                        MarkerMetrics {
                            length: 9.0,
                            width: 8.0
                        },
                        WallOwner::Static,
                        &mut work
                    )
                    .unwrap()
            );
            let mut clearance = scene.into_clearance(&mut work).unwrap();
            assert!(!clearance.clear(hit, 0, &mut work).unwrap());
            assert!(clearance.clear(hit, 1, &mut work).unwrap());
            assert_eq!(clearance.clear(corner, 0, &mut work).unwrap(), fits_corner);
            let marker = Bounds {
                x: [41.0, 42.0],
                y: [34.0, 35.0],
            };
            assert!(!clearance.clear(marker, 1, &mut work).unwrap());
        }
    }

    #[test]
    fn compact_shaft_clearance_preserves_direction_at_a_floating_point_contact() {
        let (x, y) = (2.0_f64.powi(512), 2.0_f64.powi(-512));
        let start = RoutePoint::new(-0.0, 0.0, Axis::Vertical);
        let end = RoutePoint::new(10.0 * x, 3.0 * y, Axis::Vertical);
        let label = Bounds {
            x: [0.0, x],
            y: [0.30000000000000004 * y, y],
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let edge = u32::MAX as usize - 1;
        for (points, clear) in [([start, end], true), ([end, start], false)] {
            let mut scene = Scene::bounded();
            assert!(
                scene
                    .stroke(edge, &points, RoutingStyle::Polyline, &mut work)
                    .unwrap()
            );
            let mut index = scene.into_clearance(&mut work).unwrap();
            assert_eq!(index.clear(label, 0, &mut work).unwrap(), clear);
            assert!(index.clear(label, edge, &mut work).unwrap());
        }
        assert!(std::mem::size_of::<Wall>() <= 48);
    }

    #[test]
    fn an_offset_diamond_blocks_its_sloping_boundary_and_leaves_empty_corners_clear() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut scene = Scene::bounded();
        assert!(
            scene
                .diamond(
                    Bounds {
                        x: [13., 33.],
                        y: [-9., 3.]
                    },
                    &mut work
                )
                .unwrap()
        );
        let mut index = scene.into_clearance(&mut work).unwrap();
        for (label, clear) in [
            (
                Bounds {
                    x: [28., 29.],
                    y: [0., 1.],
                },
                false,
            ),
            (
                Bounds {
                    x: [30., 31.],
                    y: [0., 1.],
                },
                true,
            ),
            (
                Bounds {
                    x: [9., 11.],
                    y: [0., 2.],
                },
                true,
            ),
        ] {
            assert_eq!(index.clear(label, 0, &mut work).unwrap(), clear);
        }
    }

    #[test]
    fn exhausting_the_search_budget_does_not_approve_an_unexamined_candidate() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut scene = Scene::bounded();
        for i in 0..20 {
            let x = f64::from(i) * 10.0;
            assert!(
                scene
                    .area(
                        Bounds {
                            x: [x, x + 5.0],
                            y: [0.0, 5.0]
                        },
                        &mut work
                    )
                    .unwrap()
            );
        }
        let mut index = scene.into_clearance(&mut work).unwrap();
        let between = Bounds {
            x: [6.0, 8.0],
            y: [1.0, 2.0],
        };
        assert!(index.clear(between, 0, &mut work).unwrap());
        index.remaining = 1;
        assert!(!index.clear(between, 0, &mut work).unwrap());
        assert!(index.exhausted());
    }

    #[test]
    fn seated_labels_block_closed_contact_across_index_batches() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut clearance = Scene::bounded().into_clearance(&mut work).unwrap();
        for row in 0..19 {
            let y = f64::from(row) * 10.0;
            clearance
                .occupy(
                    Bounds {
                        x: [0.0, 4.0],
                        y: [y, y + 4.0],
                    },
                    &mut work,
                )
                .unwrap();
        }
        for y in [0.0, 90.0, 180.0] {
            let touching = Bounds {
                x: [4.0, 9.0],
                y: [y + 4.0, y + 8.0],
            };
            assert!(!clearance.clear(touching, 0, &mut work).unwrap());
            let separate = Bounds {
                x: [4.0_f64.next_up(), 9.0],
                ..touching
            };
            assert!(clearance.clear(separate, 0, &mut work).unwrap());
        }
    }
}
