use super::operation::DetourBudget;
use super::pen::{circular_arc, svg_cubic, svg_point};
use super::step::aligned;
use super::{RoutePaintError, RoutePaintWork};
use crate::number_format::{SVG_INTEGER_SNAP_EPS, canonicalize_number};
use crate::route_types::{Endpoint, RoutePoint, Side};
use kurbo::{CubicBez, Line, ParamCurve, PathSeg, Point, Rect, SvgArc, Vec2};
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::PortContact;
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::{LayoutError, NoopWorkControl, WorkControl};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow::{Break, Continue};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObstacleOwner {
    Node(u32),
    GroupTitle(u32),
    EdgeLabel(usize),
    Marker(usize, TerminalContact),
}

/// The exact layout-space point where a route meets its node or group contour.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalContact {
    position: PortContact<Endpoint>,
    side: Option<Side>,
}

#[cfg(not(feature = "layout-shoal"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PortContact<E> {
    endpoint: E,
    coordinates: [u64; 2],
}

#[cfg(not(feature = "layout-shoal"))]
impl<E> PortContact<E> {
    fn new(endpoint: E, x: f64, y: f64) -> Self {
        Self {
            endpoint,
            coordinates: [x, y].map(|value| if value == 0.0 { 0 } else { value.to_bits() }),
        }
    }
}

impl TerminalContact {
    pub fn new(endpoint: Endpoint, point: RoutePoint) -> Self {
        Self {
            position: PortContact::new(endpoint, point.x, point.y),
            side: None,
        }
    }

    pub(super) fn on_side(mut self, side: Side) -> Self {
        self.side = Some(side);
        self
    }

    fn same_position(self, other: Self) -> bool {
        self.position == other.position
    }

    fn point(self) -> Point {
        let [x, y] = self.position.coordinates.map(f64::from_bits);
        Point::new(x, y)
    }
}

impl Hash for TerminalContact {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.position.endpoint).hash(state);
        match self.position.endpoint {
            Endpoint::Node(id) | Endpoint::Group(id) => id.hash(state),
        }
        self.position.coordinates.hash(state);
        self.side.map(|side| side as u8).hash(state);
    }
}

#[cfg(feature = "layout-shoal")]
type Obstacles = Bvh<(Rect, ObstacleOwner)>;
#[cfg(not(feature = "layout-shoal"))]
type Obstacles = Vec<(Rect, ObstacleOwner)>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clearance {
    obstacles: Option<Arc<Obstacles>>,
}

#[cfg(all(feature = "layout-shoal", any(test, feature = "test-support")))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ClearanceStats {
    pub certified_direct: usize,
    pub certified_crossbar: usize,
    pub bvh_builds: usize,
    pub bvh_queries: usize,
}

#[cfg(all(feature = "layout-shoal", any(test, feature = "test-support")))]
thread_local! {
    static STATS: std::cell::Cell<ClearanceStats> = const {
        std::cell::Cell::new(ClearanceStats {
            certified_direct: 0,
            certified_crossbar: 0,
            bvh_builds: 0,
            bvh_queries: 0,
        })
    };
}

#[cfg(all(feature = "layout-shoal", any(test, feature = "test-support")))]
impl ClearanceStats {
    pub fn take() -> Self {
        STATS.with(std::cell::Cell::take)
    }

    pub(super) fn update(update: impl FnOnce(&mut Self)) {
        STATS.with(|stats| {
            let mut counts = stats.get();
            update(&mut counts);
            stats.set(counts);
        });
    }
}

impl Clearance {
    #[cfg(feature = "layout-shoal")]
    pub fn new(boxes: Vec<(Rect, ObstacleOwner)>) -> Result<Self, RoutePaintError> {
        Self::new_with_control(boxes, &mut NoopWorkControl)
            .map_err(|_| RoutePaintError::ClearanceAllocationFailed)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn new_with_control(
        mut boxes: Vec<(Rect, ObstacleOwner)>,
        work: &mut impl WorkControl,
    ) -> Result<Self, LayoutError> {
        work.charge(boxes.len() as u64)?;
        boxes.retain(valid_obstacle);
        if boxes.is_empty() {
            return Ok(Self::default());
        }
        #[cfg(any(test, feature = "test-support"))]
        ClearanceStats::update(|counts| counts.bvh_builds += 1);
        let boxes = Bvh::build_controlled(
            boxes,
            |(rect, _)| Bounds {
                x: [rect.x0, rect.x1],
                y: [rect.y0, rect.y1],
            },
            work,
        )?;
        Ok(Self {
            obstacles: Some(Arc::new(boxes)),
        })
    }

    #[cfg(not(feature = "layout-shoal"))]
    pub fn new(mut boxes: Vec<(Rect, ObstacleOwner)>) -> Result<Self, RoutePaintError> {
        boxes.retain(valid_obstacle);
        if boxes.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self {
            obstacles: Some(Arc::new(boxes)),
        })
    }

    pub fn for_edge(
        &self,
        edge: usize,
        endpoints: (Endpoint, Endpoint),
        paint_to_layout: Vec2,
        stroke_outset: f64,
    ) -> EdgeClearance<'_> {
        EdgeClearance {
            obstacles: self.obstacles.as_deref(),
            edge,
            endpoints,
            terminal_contacts: None,
            label_bounds: None,
            has_terminal_labels: false,
            paint_to_layout,
            stroke_outset,
            node_outset: stroke_outset,
            title_outset: stroke_outset,
            include_endpoint_nodes: false,
            recovery: Recovery::None,
            work: RoutePaintWork::unmetered(),
        }
    }
}

fn valid_obstacle((rect, _): &(Rect, ObstacleOwner)) -> bool {
    rect.is_finite() && rect.x0 < rect.x1 && rect.y0 < rect.y1
}

type DetourVisit<'a> = Option<&'a mut dyn FnMut() -> Result<(), RoutePaintError>>;

pub(super) const MAX_CANDIDATE_BOXES: usize = 16;
pub(super) const BATCH_LEGS: usize = (MAX_CANDIDATE_BOXES - 2) / 2;
pub(super) const MAX_SECTION_BOXES: usize = 2 + 3 * BATCH_LEGS;

#[derive(Clone, Copy)]
pub struct EdgeClearance<'a> {
    obstacles: Option<&'a Obstacles>,
    edge: usize,
    endpoints: (Endpoint, Endpoint),
    terminal_contacts: Option<[TerminalContact; 2]>,
    pub(super) label_bounds: Option<Rect>,
    has_terminal_labels: bool,
    paint_to_layout: Vec2,
    stroke_outset: f64,
    node_outset: f64,
    title_outset: f64,
    include_endpoint_nodes: bool,
    recovery: Recovery,
    work: RoutePaintWork<'a>,
}

#[derive(Clone, Copy)]
enum Recovery {
    None,
    TerminalSiblings,
    HardObstacles,
}

impl<'a> EdgeClearance<'a> {
    /// Sets the centerline clearance from foreign nodes, including the stroke outset.
    pub fn with_node_outset(mut self, outset: f64) -> Result<Self, RoutePaintError> {
        self.validate()?;
        if !outset.is_finite() || outset < 0.0 {
            return Err(RoutePaintError::InvalidGeometry);
        }
        self.node_outset = outset.max(self.stroke_outset);
        Ok(self)
    }

    pub(super) fn validate(self) -> Result<(), RoutePaintError> {
        if !self.paint_to_layout.is_finite()
            || [self.stroke_outset, self.node_outset, self.title_outset]
                .into_iter()
                .any(|outset| !outset.is_finite() || outset < 0.0)
        {
            return Err(RoutePaintError::InvalidGeometry);
        }
        Ok(())
    }

    pub(super) fn with_work(mut self, work: RoutePaintWork<'a>) -> Self {
        self.work = work;
        self
    }

    /// Supplies the painted caption envelope for alternate route segments.
    pub fn with_label_bounds(mut self, bounds: Option<Rect>) -> Self {
        self.label_bounds = bounds;
        self
    }

    /// Keeps route shortcuts from moving the shaft away from its solver-placed end captions.
    pub fn with_terminal_labels(mut self, present: bool) -> Self {
        self.has_terminal_labels = present;
        self
    }

    pub(super) fn can_shortcut_sweep(self) -> bool {
        self.label_bounds.is_none() && !self.has_terminal_labels
    }

    pub(super) fn with_terminal_recovery(mut self, sides: (Side, Side)) -> Option<Self> {
        let [a, b] = self.terminal_contacts?;
        self.terminal_contacts = Some([a.on_side(sides.0), b.on_side(sides.1)]);
        self.recovery = Recovery::TerminalSiblings;
        Some(self)
    }

    pub(super) fn with_relaxed_outsets(self) -> impl Iterator<Item = Self> {
        let stroke_only = (self.node_outset > self.stroke_outset).then_some(Self {
            node_outset: self.stroke_outset,
            ..self
        });
        // Keep soft obstacle ink and its stroke allowance through both outset retries.
        let no_hard_outset = (self.stroke_outset > 0.0).then_some(Self {
            node_outset: 0.0,
            title_outset: 0.0,
            ..self
        });
        std::iter::once(self)
            .chain(stroke_only)
            .chain(no_hard_outset)
    }

    fn query_outset(self) -> f64 {
        self.stroke_outset
            .max(self.node_outset)
            .max(self.title_outset)
    }

    fn query_bounds(self, bounds: Rect) -> Rect {
        let outset = self.query_outset();
        let scale = bounds
            .x0
            .abs()
            .max(bounds.x1.abs())
            .max(bounds.y0.abs())
            .max(bounds.y1.abs())
            .max(self.paint_to_layout.x.abs())
            .max(self.paint_to_layout.y.abs())
            .max(outset)
            .max(1.0);
        // The forward projection can round inward relative to translating and inflating a wall.
        let padding = outset + 8.0 * f64::EPSILON * scale;
        let translated = bounds + self.paint_to_layout;
        if translated.is_finite() && padding.is_finite() {
            translated.inflate(padding, padding)
        } else {
            Rect::new(
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::INFINITY,
            )
        }
    }

    pub(super) fn for_detour(self) -> Self {
        Self {
            include_endpoint_nodes: true,
            ..self
        }
    }

    fn is_endpoint_node(self, id: u32) -> bool {
        self.endpoints.0 == Endpoint::Node(id) || self.endpoints.1 == Endpoint::Node(id)
    }

    fn obstacle_outset(self, owner: ObstacleOwner) -> f64 {
        match owner {
            ObstacleOwner::Node(id) if self.include_endpoint_nodes && self.is_endpoint_node(id) => {
                0.0
            }
            ObstacleOwner::Node(_) => self.node_outset,
            ObstacleOwner::GroupTitle(_) => self.title_outset,
            _ => self.stroke_outset,
        }
    }

    pub(super) fn hard_obstacles_only(mut self) -> Self {
        self.recovery = Recovery::HardObstacles;
        self
    }

    pub(super) fn stroke_outset(self) -> f64 {
        self.stroke_outset
    }

    /// Records the route's contour contacts in the same space as the obstacle inventory.
    pub fn with_terminal_contacts(mut self, contacts: (RoutePoint, RoutePoint)) -> Self {
        self.terminal_contacts = Some([
            TerminalContact::new(self.endpoints.0, contacts.0),
            TerminalContact::new(self.endpoints.1, contacts.1),
        ]);
        self
    }

    #[cfg(test)]
    fn blocked(
        self,
        bounds: Rect,
        enters: impl FnMut(Rect) -> bool,
    ) -> Result<bool, RoutePaintError> {
        self.query(bounds, None, |_| true, enters)
    }

    fn is_own_obstacle(self, owner: ObstacleOwner, rect: Rect, outset: f64) -> bool {
        match owner {
            ObstacleOwner::Node(id) => !self.include_endpoint_nodes && self.is_endpoint_node(id),
            ObstacleOwner::EdgeLabel(edge) => {
                edge == self.edge || matches!(self.recovery, Recovery::HardObstacles)
            }
            ObstacleOwner::Marker(edge, contact) => {
                edge == self.edge
                    || matches!(self.recovery, Recovery::HardObstacles)
                    || self.terminal_contacts.is_some_and(|ends| {
                        ends.into_iter().any(|end| {
                            end.same_position(contact)
                                || (matches!(self.recovery, Recovery::TerminalSiblings)
                                    && end.position.endpoint == contact.position.endpoint
                                    && end.side == contact.side
                                    && contact.side.is_some()
                                    && rect.inflate(outset, outset).contains(end.point()))
                        })
                    })
            }
            ObstacleOwner::GroupTitle(_) => false,
        }
    }

    #[cfg(test)]
    pub(super) fn collect_candidates(
        self,
        bounds: Rect,
        out: &mut Vec<Rect>,
    ) -> Result<(), RoutePaintError> {
        self.collect_candidates_multi(&[bounds], out)
    }

    pub(super) fn collect_candidates_multi(
        self,
        boxes: &[Rect],
        out: &mut Vec<Rect>,
    ) -> Result<(), RoutePaintError> {
        out.clear();
        self.validate()?;
        let Some(obstacles) = self.obstacles else {
            return Ok(());
        };
        let Some((&first, rest)) = boxes.split_first() else {
            return Ok(());
        };
        debug_assert!(boxes.len() <= MAX_SECTION_BOXES);
        let mut union_query = self.query_bounds(first);
        let mut queries = [Rect::ZERO; MAX_SECTION_BOXES];
        let queries = &mut queries[..boxes.len()];
        queries[0] = union_query;
        for (query, &bounds) in queries[1..].iter_mut().zip(rest) {
            let expanded = self.query_bounds(bounds);
            *query = expanded;
            union_query = union_query.union(expanded);
        }
        let mut visit = |rect: Rect,
                         owner: Option<ObstacleOwner>|
         -> Result<std::ops::ControlFlow<(), bool>, RoutePaintError> {
            self.work.debit(1)?;
            if !overlaps(rect, union_query) || !queries.iter().any(|&q| overlaps(rect, q)) {
                return Ok(Continue(false));
            }
            let Some(owner) = owner else {
                return Ok(Continue(true));
            };
            let outset = self.obstacle_outset(owner);
            if self.is_own_obstacle(owner, rect, outset) {
                return Ok(Continue(false));
            }
            let inflated = (rect - self.paint_to_layout).inflate(outset, outset);
            if boxes.iter().any(|&bounds| overlaps(inflated, bounds)) {
                RoutePaintWork::try_reserve_route(out, 1)?;
                out.push(inflated);
            }
            Ok(Continue(true))
        };

        #[cfg(feature = "layout-shoal")]
        {
            #[cfg(any(test, feature = "test-support"))]
            ClearanceStats::update(|counts| counts.bvh_queries += 1);
            let _ = obstacles.visit(|entry| match entry {
                BvhEntry::Node(bounds) => {
                    let [x0, x1] = bounds.x;
                    let [y0, y1] = bounds.y;
                    visit(Rect::new(x0, y0, x1, y1), None)
                }
                BvhEntry::Item(&(rect, owner)) => visit(rect, Some(owner)),
            })?;
            Ok(())
        }
        #[cfg(not(feature = "layout-shoal"))]
        {
            for &(rect, owner) in obstacles {
                let _ = visit(rect, Some(owner))?;
            }
            Ok(())
        }
    }

    fn query(
        self,
        bounds: Rect,
        mut detour_visit: DetourVisit<'_>,
        mut near_curve: impl FnMut(Rect) -> bool,
        mut enters: impl FnMut(Rect) -> bool,
    ) -> Result<bool, RoutePaintError> {
        self.validate()?;
        let Some(obstacles) = self.obstacles else {
            return Ok(false);
        };
        let query = self.query_bounds(bounds);
        let mut visit = |rect: Rect,
                         owner: Option<ObstacleOwner>|
         -> Result<std::ops::ControlFlow<(), bool>, RoutePaintError> {
            if let Some(visit) = detour_visit.as_deref_mut() {
                visit()?;
            } else {
                self.work.debit(1)?;
            }
            if !overlaps(rect, query) {
                return Ok(Continue(false));
            }
            if !near_curve(rect) {
                return Ok(Continue(false));
            }
            if let Some(owner) = owner {
                let outset = self.obstacle_outset(owner);
                if self.is_own_obstacle(owner, rect, outset) {
                    return Ok(Continue(false));
                }
                if enters((rect - self.paint_to_layout).inflate(outset, outset)) {
                    return Ok(Break(()));
                }
            }
            Ok(Continue(true))
        };

        #[cfg(feature = "layout-shoal")]
        {
            #[cfg(any(test, feature = "test-support"))]
            ClearanceStats::update(|counts| counts.bvh_queries += 1);
            let result = obstacles.visit(|entry| match entry {
                BvhEntry::Node(bounds) => {
                    let [x0, x1] = bounds.x;
                    let [y0, y1] = bounds.y;
                    visit(Rect::new(x0, y0, x1, y1), None)
                }
                BvhEntry::Item(&(rect, owner)) => visit(rect, Some(owner)),
            })?;
            Ok(result.is_break())
        }
        #[cfg(not(feature = "layout-shoal"))]
        {
            for &(rect, owner) in obstacles {
                if visit(rect, Some(owner))?.is_break() {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }

    pub(super) fn blocks_cubic(self, curve: CubicBez) -> Result<bool, RoutePaintError> {
        if !curve.is_finite() {
            return Err(RoutePaintError::InvalidGeometry);
        }
        let curve = svg_cubic(curve);
        self.query_cubic(curve, None, |rect| cubic_enters(curve, rect))
    }

    fn query_cubic(
        self,
        curve: CubicBez,
        detour_visit: DetourVisit<'_>,
        enters: impl FnMut(Rect) -> bool,
    ) -> Result<bool, RoutePaintError> {
        let bounds = control_bounds(curve);
        let mut sections = None;
        self.query(
            bounds,
            detour_visit,
            |rect| {
                sections
                    .get_or_insert_with(|| self.cubic_hulls(curve, bounds))
                    .iter()
                    .any(|&hull| !hull.is_finite() || overlaps(hull, rect))
            },
            enters,
        )
    }

    pub(super) fn allows_sweep_shortcut(
        self,
        curve: CubicBez,
        budget: &mut DetourBudget<'_>,
    ) -> Result<bool, RoutePaintError> {
        if !curve.is_finite() {
            return Err(RoutePaintError::InvalidGeometry);
        }
        let straight = aligned(curve.p0, curve.p3);
        let curve = svg_cubic(curve);
        let (from, to) = (curve.p0, curve.p3);
        let mut charge_visit = || budget.visit_shortcut();
        let mut attempt = || {
            charge_visit()?;
            Ok(!self.query_line(from, to, Some(&mut charge_visit))?
                && (straight
                    || !self.query_cubic(curve, Some(&mut charge_visit), |rect| {
                        cubic_enters(curve, rect)
                    })?))
        };
        match attempt() {
            Err(RoutePaintError::DetourBudgetExceeded) => Ok(false),
            result => result,
        }
    }

    fn cubic_hulls(self, curve: CubicBez, bounds: Rect) -> [Rect; 3] {
        // Short end sections separate the terminal rows from the broad middle of a fan curve.
        // Each subcurve stays in its control hull. Pad the hulls for subdivision and translation
        // roundoff so obstacles close to a boundary still reach the exact intersection test.
        let padding = self.query_outset() + self.cubic_hull_padding(bounds);
        self.cubic_sections(curve, bounds, |hull| {
            (hull + self.paint_to_layout).inflate(padding, padding)
        })
    }

    pub(super) fn sweep_boxes(self, curve: CubicBez) -> [Rect; 3] {
        let curve = svg_cubic(curve);
        let bounds = control_bounds(curve);
        let padding = self.cubic_hull_padding(bounds);
        let boxes = self.cubic_sections(curve, bounds, |hull| hull.inflate(padding, padding));
        if boxes.iter().all(|bounds| bounds.is_finite()) {
            boxes
        } else {
            [bounds; 3]
        }
    }

    pub(super) fn cubic_hull_padding(self, bounds: Rect) -> f64 {
        let magnitude = bounds
            .x0
            .abs()
            .max(bounds.x1.abs())
            .max(bounds.y0.abs())
            .max(bounds.y1.abs())
            .max(self.paint_to_layout.x.abs())
            .max(self.paint_to_layout.y.abs())
            .max(self.node_outset.abs())
            .max(1.0);
        64.0 * f64::EPSILON * magnitude
    }

    fn cubic_sections(
        self,
        curve: CubicBez,
        bounds: Rect,
        padded: impl Fn(Rect) -> Rect,
    ) -> [Rect; 3] {
        let monotone = |a, b, c, d| (a <= b && b <= c && c <= d) || (a >= b && b >= c && c >= d);
        if self.stroke_outset >= 0.0
            && bounds.is_finite()
            && monotone(curve.p0.x, curve.p1.x, curve.p2.x, curve.p3.x)
            && monotone(curve.p0.y, curve.p1.y, curve.p2.y, curve.p3.y)
        {
            // Each coordinate derivative is a Bernstein sum of differences with one sign.
            // Endpoints bound each section. Use a shorter end section when its inner
            // cut advances more than the stroke outset on both axes.
            let cut = |endpoint, t, fallback| {
                let point = curve.eval(t);
                let advance: Vec2 = point - endpoint;
                if advance.x.abs().min(advance.y.abs()) > self.stroke_outset {
                    point
                } else {
                    curve.eval(fallback)
                }
            };
            let a = cut(curve.p0, 1.0 / 32.0, 1.0 / 16.0);
            let b = cut(curve.p3, 31.0 / 32.0, 15.0 / 16.0);
            if a.is_finite() && b.is_finite() {
                let hull = |start, end| padded(Rect::from_points(start, end));
                let hulls = [hull(curve.p0, a), hull(a, b), hull(b, curve.p3)];
                if hulls.iter().all(|hull| hull.is_finite()) {
                    return hulls;
                }
            }
        }
        [0.0..0.0625, 0.0625..0.9375, 0.9375..1.0]
            .map(|range| padded(control_bounds(curve.subsegment(range))))
    }

    pub(super) fn blocks_line(self, from: Point, to: Point) -> Result<bool, RoutePaintError> {
        self.query_line(from, to, None)
    }

    pub(super) fn blocks_path(self, points: &[Point]) -> Result<bool, RoutePaintError> {
        const LEGS: usize = MAX_CANDIDATE_BOXES;
        for (index, rest) in points.get(1..).unwrap_or_default().chunks(LEGS).enumerate() {
            let start = index * LEGS;
            let path = &points[start..start + rest.len() + 1];
            if path.len() == 2 {
                if self.blocks_line(path[0], path[1])? {
                    return Ok(true);
                }
                continue;
            }
            let mut snapped = [Point::ORIGIN; LEGS + 1];
            let snapped = &mut snapped[..path.len()];
            for (snapped, &point) in snapped.iter_mut().zip(path) {
                if !point.is_finite() {
                    return Err(RoutePaintError::InvalidGeometry);
                }
                *snapped = svg_point(point);
            }
            let path = snapped;
            let mut legs = [Rect::ZERO; LEGS];
            let legs = &mut legs[..rest.len()];
            let mut bounds = Rect::from_points(path[0], path[0]);
            for (leg, pair) in legs.iter_mut().zip(path.windows(2)) {
                let extent = Rect::from_points(pair[0], pair[1]);
                bounds = bounds.union(extent);
                *leg = self.query_bounds(extent);
            }
            if self.query(
                bounds,
                None,
                |rect| legs.iter().any(|&leg| overlaps(rect, leg)),
                |rect| {
                    path.windows(2)
                        .any(|pair| line_enters(pair[0], pair[1], rect))
                },
            )? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn query_line(
        self,
        from: Point,
        to: Point,
        detour_visit: DetourVisit<'_>,
    ) -> Result<bool, RoutePaintError> {
        if !from.is_finite() || !to.is_finite() {
            return Err(RoutePaintError::InvalidGeometry);
        }
        let [from, to] = [from, to].map(svg_point);
        self.query(
            Rect::from_points(from, to),
            detour_visit,
            |_| true,
            |rect| line_enters(from, to, rect),
        )
    }

    fn blocks_detour_leg(
        self,
        from: Point,
        to: Point,
        budget: &mut DetourBudget<'_>,
    ) -> Result<bool, RoutePaintError> {
        budget.visit()?;
        self.query_line(from, to, Some(&mut || budget.visit()))
    }

    fn clear_elbow(
        self,
        from: Point,
        to: Point,
        budget: &mut DetourBudget<'_>,
    ) -> Result<Option<Point>, RoutePaintError> {
        if aligned(from, to) {
            return Ok(None);
        }
        for elbow in [Point::new(from.x, to.y), Point::new(to.x, from.y)] {
            if !self.blocks_detour_leg(from, elbow, budget)?
                && !self.blocks_detour_leg(elbow, to, budget)?
            {
                return Ok(Some(elbow));
            }
        }
        Ok(None)
    }

    pub(super) fn detour(
        mut self,
        from: Point,
        to: Point,
        orthogonal: bool,
        budget: &mut DetourBudget<'_>,
    ) -> Result<Vec<Point>, RoutePaintError> {
        // Ports may lie on their node boundary, but a replacement leg cannot cut through it.
        self = self.for_detour();
        let work = budget.work;
        if let Some(elbow) = self.clear_elbow(from, to, budget)? {
            let mut path = Vec::new();
            work.reserve_route(&mut path, 2)?;
            path.extend([elbow, to]);
            return Ok(path);
        }
        let [a, b] = [from, to].map(svg_point);
        let mut bounds = Rect::from_points(a, b);
        let mut points = Vec::new();
        loop {
            points.clear();
            work.reserve_route(&mut points, 1)?;
            points.push(from);
            let mut hull: Option<Rect> = None;
            let mut may_overlap = false;
            let mut allocation = Ok(());
            let occupied = self.query(
                bounds,
                Some(&mut || budget.visit()),
                |_| true,
                |rect| {
                    if line_enters(a, a, rect) || line_enters(b, b, rect) {
                        return true;
                    }
                    hull = Some(hull.map_or(rect, |hull| {
                        may_overlap |= overlaps(hull, rect);
                        hull.union(rect)
                    }));
                    allocation = work.reserve_route(&mut points, 4);
                    if allocation.is_err() {
                        return true;
                    }
                    points.extend(escape_corners(rect));
                    false
                },
            )?;
            allocation?;
            if occupied {
                return Err(RoutePaintError::NoClearDetour);
            }
            if let Some(hull) = hull.filter(|_| may_overlap) {
                // Corners of an inflated rectangle may be buried in other rectangles.
                // Try the whole envelope before exploring the individual boxes. Visibility
                // still checks every leg against the original obstacles.
                let [nw, sw, ne, se] = escape_corners(hull);
                if let Some(path) =
                    self.visible_path(&[from, nw, sw, ne, se], to, orthogonal, budget)?
                {
                    return Ok(path);
                }
            }
            if let Some(path) = self.visible_path(&points, to, orthogonal, budget)? {
                return Ok(path);
            }
            let expanded = hull.map_or(bounds, |hull| bounds.union(hull));
            if expanded == bounds {
                return Err(RoutePaintError::NoClearDetour);
            }
            bounds = expanded;
        }
    }

    fn visible_path(
        self,
        points: &[Point],
        to: Point,
        orthogonal: bool,
        budget: &mut DetourBudget<'_>,
    ) -> Result<Option<Vec<Point>>, RoutePaintError> {
        // Rectilinear visibility can use either elbow between obstacle corners. Store
        // the chosen elbow with the parent so the final path uses the checked legs.
        let connect = |from, to, budget: &mut _| {
            if orthogonal && !aligned(from, to) {
                self.clear_elbow(from, to, budget)
            } else {
                Ok((!self.blocks_detour_leg(from, to, budget)?).then_some(to))
            }
        };
        let work = budget.work;
        work.debit(points.len())?;
        let mut pending = VecDeque::new();
        pending
            .try_reserve(points.len())
            .map_err(|_| RoutePaintError::ShaftAllocationFailed)?;
        pending.push_back(0);
        let mut parents = Vec::new();
        RoutePaintWork::try_reserve_route(&mut parents, points.len())?;
        parents.resize(points.len(), None);
        while let Some(index) = pending.pop_front() {
            let from = points[index];
            if let Some(elbow) = connect(from, to, budget)? {
                let mut path = Vec::new();
                work.reserve_route(&mut path, 2)?;
                path.push(to);
                if elbow != to {
                    path.push(elbow);
                }
                let mut current = index;
                while let Some((parent, elbow)) = parents[current] {
                    work.debit(1)?;
                    work.reserve_route(&mut path, 2)?;
                    let point = points[current];
                    path.push(point);
                    if elbow != point {
                        path.push(elbow);
                    }
                    current = parent;
                }
                path.reverse();
                return Ok(Some(path));
            }
            for (next, parent) in parents.iter_mut().enumerate().skip(1) {
                budget.visit()?;
                if parent.is_none()
                    && let Some(elbow) = connect(from, points[next], budget)?
                {
                    *parent = Some((index, elbow));
                    pending.push_back(next);
                }
            }
        }
        Ok(None)
    }

    pub(super) fn candidates_block_cubic(
        self,
        candidates: &[Rect],
        curve: CubicBez,
    ) -> Result<bool, RoutePaintError> {
        if !curve.is_finite() {
            return Err(RoutePaintError::InvalidGeometry);
        }
        let curve = svg_cubic(curve);
        let bounds = control_bounds(curve);
        for &rect in candidates {
            self.work.debit(1)?;
            if overlaps(bounds, rect) && cubic_enters(curve, rect) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn candidates_block_quarter(
        self,
        candidates: &[Rect],
        svg: SvgArc,
        covered: impl FnOnce(Rect) -> bool,
    ) -> Result<bool, RoutePaintError> {
        let arc = circular_arc(&svg)?;
        let bounds = arc.map_or(Rect::from_points(svg.from, svg.to), |(_, bounds)| bounds);
        if !covered(bounds) {
            return self.query(
                bounds,
                None,
                |_| true,
                |rect| quarter_enters(svg, arc, rect),
            );
        }
        for &rect in candidates {
            self.work.debit(1)?;
            if overlaps(bounds, rect) && quarter_enters(svg, arc, rect) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn candidates_block_line(
        self,
        candidates: &[Rect],
        from: Point,
        to: Point,
    ) -> Result<bool, RoutePaintError> {
        if !from.is_finite() || !to.is_finite() {
            return Err(RoutePaintError::InvalidGeometry);
        }
        let [from, to] = [from, to].map(svg_point);
        let bounds = Rect::from_points(from, to);
        for &rect in candidates {
            self.work.debit(1)?;
            if overlaps(bounds, rect) && line_enters(from, to, rect) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn escape_corners(rect: Rect) -> [Point; 4] {
    // An obstacle boundary just below or above an integer must not snap into its interior.
    let outward = |value, direction| {
        let snapped = canonicalize_number(value);
        if (snapped - value) * direction < 0.0 {
            if direction < 0.0 {
                (snapped - SVG_INTEGER_SNAP_EPS).next_down()
            } else {
                (snapped + SVG_INTEGER_SNAP_EPS).next_up()
            }
        } else {
            snapped
        }
    };
    let left = outward(rect.x0, -1.0);
    let right = outward(rect.x1, 1.0);
    let top = outward(rect.y0, -1.0);
    let bottom = outward(rect.y1, 1.0);
    [
        Point::new(left, top),
        Point::new(left, bottom),
        Point::new(right, top),
        Point::new(right, bottom),
    ]
}

fn quarter_enters(svg: SvgArc, geometry: Option<(kurbo::Arc, Rect)>, obstacle: Rect) -> bool {
    let Some((arc, bounds)) = geometry else {
        return line_enters(svg.from, svg.to, obstacle);
    };
    if line_enters(svg.from, svg.from, obstacle) || line_enters(svg.to, svg.to, obstacle) {
        return true;
    }
    let clipped = obstacle.intersect(bounds);
    if clipped.width() <= 0.0 || clipped.height() <= 0.0 {
        return false;
    }
    let center = arc.center;
    let radius = arc.radii.x;
    let near = Point::new(
        center.x.clamp(clipped.x0, clipped.x1),
        center.y.clamp(clipped.y0, clipped.y1),
    );
    let far = Vec2::new(
        (center.x - clipped.x0)
            .abs()
            .max((center.x - clipped.x1).abs()),
        (center.y - clipped.y0)
            .abs()
            .max((center.y - clipped.y1).abs()),
    );
    (near - center).hypot() < radius && far.hypot() > radius
}

pub(super) fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}

pub(super) fn control_bounds(curve: CubicBez) -> Rect {
    Rect::from_points(curve.p0, curve.p3)
        .union_pt(curve.p1)
        .union_pt(curve.p2)
}

pub(super) fn line_enters(from: Point, to: Point, rect: Rect) -> bool {
    if from.x == to.x {
        return rect.x0 < from.x
            && from.x < rect.x1
            && from.y.min(to.y) < rect.y1
            && from.y.max(to.y) > rect.y0;
    }
    if from.y == to.y {
        return rect.y0 < from.y
            && from.y < rect.y1
            && from.x.min(to.x) < rect.x1
            && from.x.max(to.x) > rect.x0;
    }
    let mut near: f64 = 0.0;
    let mut far: f64 = 1.0;
    for (start, delta, min, max) in [
        (from.x, to.x - from.x, rect.x0, rect.x1),
        (from.y, to.y - from.y, rect.y0, rect.y1),
    ] {
        let a = (min - start) / delta;
        let b = (max - start) / delta;
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    near < far
}

pub(super) fn cubic_enters(curve: CubicBez, rect: Rect) -> bool {
    let inside = |p: Point| rect.x0 < p.x && p.x < rect.x1 && rect.y0 < p.y && p.y < rect.y1;
    if inside(curve.p0) || inside(curve.p3) {
        return true;
    }
    let corners = [
        Point::new(rect.x0, rect.y0),
        Point::new(rect.x1, rect.y0),
        Point::new(rect.x1, rect.y1),
        Point::new(rect.x0, rect.y1),
    ];
    let segment = PathSeg::Cubic(curve);
    let mut breaks = [0.; 14];
    breaks[1] = 1.;
    let mut count = 2;
    for (first, next) in corners.iter().zip(corners.iter().cycle().skip(1)) {
        for hit in segment.intersect_line(Line::new(*first, *next)) {
            if 0. < hit.segment_t && hit.segment_t < 1. {
                breaks[count] = hit.segment_t;
                count += 1;
            }
        }
    }
    breaks[..count].sort_unstable_by(f64::total_cmp);
    breaks[..count]
        .windows(2)
        .any(|t| inside(curve.eval(t[0].midpoint(t[1]))))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::route_paint::operation::UNMETERED_DETOUR_LIMIT;

    #[test]
    fn translation_roundoff_keeps_obstacles_in_direct_and_batched_queries() {
        let node = Rect::new(101.0, 20.0, 102.0, 30.0);
        let tree = Clearance::new(vec![(node, ObstacleOwner::Node(2))]).unwrap();
        let translation = Vec2::new(100.0, 0.0);
        let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), translation, 0.75);
        let x = 0.25_f64.next_up();
        let (from, to) = (Point::new(x, 10.0), Point::new(x, 40.0));
        let bounds = Rect::from_points(from, to);
        let mut candidates = Vec::new();
        guard
            .collect_candidates_multi(&[Rect::ZERO, bounds], &mut candidates)
            .unwrap();
        assert_eq!(
            (guard.blocks_line(from, to).unwrap(), candidates),
            (true, vec![(node - translation).inflate(0.75, 0.75)])
        );
        assert!(guard.blocks_path(&[Point::ORIGIN, from, to]).unwrap());
    }

    #[test]
    fn long_axis_aligned_lines_enter_thin_obstacles_without_dividing() {
        let far = (1_u64 << 54) as f64;
        let horizontal = Rect::new(0.0, -1.0, 1.0, 1.0);
        let vertical = Rect::new(-1.0, 0.0, 1.0, 1.0);
        for (from, to, rect) in [
            (Point::new(-far, 0.0), Point::new(far, 0.0), horizontal),
            (Point::new(0.0, -far), Point::new(0.0, far), vertical),
        ] {
            assert!(line_enters(from, to, rect));
            assert!(line_enters(to, from, rect));
        }
        assert!(!line_enters(
            Point::new(-far, 1.0),
            Point::new(far, 1.0),
            horizontal
        ));
        assert!(!line_enters(
            Point::new(-1.0, 0.0),
            Point::new(1.0, 2.0),
            horizontal
        ));
    }

    #[cfg(all(feature = "layout-shoal", feature = "resources"))]
    #[test]
    fn strict_fillet_charges_bvh_nodes_and_items() {
        use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
        use crate::route_paint::{
            CurveTerminals, RoutePaintMode, RoutePaintRequest, RoutePaintScratch, RouteStyle,
        };
        use crate::route_types::{Axis, Marker};
        use merman_model::OperationPhase;

        let tree = Clearance::new(vec![(
            Rect::new(39.0, 8.0, 40.0, 9.0),
            ObstacleOwner::Node(2),
        )])
        .unwrap();
        let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.5);
        let request = RoutePaintRequest {
            points: &[
                RoutePoint::new(0.0, 0.0, Axis::Horizontal),
                RoutePoint::new(50.0, 0.0, Axis::Vertical),
                RoutePoint::new(50.0, 50.0, Axis::Vertical),
            ],
            sides: (Side::Right, Side::Top),
            style: RouteStyle::Rounded(10.0),
            markers: (Marker::default(), Marker::default()),
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: Some(guard),
        };
        let mut scratch = RoutePaintScratch::default();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let baseline = OperationWorkMeter::new(policy);
        let plain = RoutePaintRequest {
            clearance: None,
            ..request
        }
        .paint_svg(
            &mut scratch,
            RoutePaintMode::Strict,
            RoutePaintWork::new(&baseline, OperationPhase::Layout),
        )
        .unwrap();
        let full = OperationWorkMeter::new(policy);
        let painted = request
            .paint_svg(
                &mut scratch,
                RoutePaintMode::Strict,
                RoutePaintWork::new(&full, OperationPhase::Layout),
            )
            .unwrap();
        assert_eq!(painted.d, plain.d);
        assert!(full.used() > baseline.used());
        let limited = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, baseline.used())
                .unwrap(),
        );
        let work = RoutePaintWork::new(&limited, OperationPhase::Layout);
        assert!(matches!(
            request.paint_svg(&mut scratch, RoutePaintMode::Strict, work),
            Err(RoutePaintError::Work(
                merman_layout_shoal::WorkError::Interrupted
            ))
        ));
        assert!(painted.d.contains("A10,10"), "{}", painted.d);
    }

    #[test]
    fn degenerate_quarter_and_stub_check_the_strict_node_interior() {
        use crate::route_paint::pen::svg_quarter;

        let node = Rect::new(4.0, 6.0, 14.0, 16.0);
        let tree = Clearance::new(vec![(node, ObstacleOwner::Node(2))]).unwrap();
        let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.0);
        for (from, to, expected) in [
            (Point::new(8.0, 10.0), Point::new(8.0, 10.0), true),
            (Point::new(4.0, 10.0), Point::new(4.0, 10.0), false),
            (Point::new(0.0, 10.0), Point::new(16.0, 10.0), true),
        ] {
            let mut candidates = Vec::new();
            guard
                .collect_candidates(Rect::from_points(from, to), &mut candidates)
                .unwrap();
            assert_eq!(
                guard.candidates_block_quarter(
                    &candidates,
                    svg_quarter(from, to, 0.0, true),
                    |_| true
                ),
                Ok(expected)
            );
        }
    }

    #[test]
    fn detour_escapes_overlapping_inflated_boxes_with_buried_corners() {
        let inner = Rect::new(35.0, -2.0, 65.0, 2.0);
        let left = Rect::new(25.0, -9.0, 44.0, 9.0);
        let right = Rect::new(56.0, -9.0, 75.0, 9.0);
        // 200 duplicates create 800 buried corners (exceeding the 4096-visit budget without the
        // hull-envelope shortcut) while keeping linear scans without BVH well within budget.
        let tree = Clearance::new(
            std::iter::repeat_n(inner, 200)
                .chain([left, right])
                .map(|rect| (rect, ObstacleOwner::Node(2)))
                .collect(),
        )
        .unwrap();
        let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.0);
        let from = Point::ORIGIN;
        let to = Point::new(100.0, 0.0);
        let path = guard
            .detour(
                from,
                to,
                true,
                &mut DetourBudget::new(RoutePaintWork::unmetered(), false),
            )
            .unwrap();
        assert_eq!(path.last(), Some(&to));
        let mut start = from;
        for end in path {
            assert!(aligned(start, end));
            for obstacle in [inner, left, right] {
                assert!(
                    !line_enters(start, end, obstacle.inflate(1.0, 1.0)),
                    "{start:?} → {end:?}"
                );
            }
            start = end;
        }
    }

    #[test]
    fn detour_search_stops_at_the_shared_visit_limit() {
        let middle = Rect::new(45., 10., 95., 50.);
        let walls = [
            Rect::new(116., -2., 124., 6.),
            Rect::new(16., 54., 24., 66.),
        ];
        let tree = Clearance::new(
            std::iter::repeat_n(middle, UNMETERED_DETOUR_LIMIT)
                .chain(walls)
                .map(|rect| (rect, ObstacleOwner::EdgeLabel(1)))
                .collect(),
        )
        .unwrap();
        let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.);
        let mut budget = DetourBudget::new(RoutePaintWork::unmetered(), false);
        let from = Point::new(20., 0.);
        let to = Point::new(120., 60.);
        assert_eq!(
            guard.detour(from, to, false, &mut budget),
            Err(RoutePaintError::DetourBudgetExceeded),
        );
        assert_eq!(
            guard.detour(from, to, false, &mut budget),
            Err(RoutePaintError::DetourBudgetExceeded),
        );
    }

    #[test]
    fn nested_spatial_branches_match_brute_force_and_prune_distant_leaves() {
        let boxes: Vec<_> = (0..512)
            .map(|index| {
                let x = (index % 32) as f64 * 30.0;
                let y = (index / 32) as f64 * 20.0;
                (
                    Rect::new(x, y, x + 9., y + 5.),
                    ObstacleOwner::GroupTitle(index),
                )
            })
            .collect();
        let tree = Clearance::new(boxes.clone()).unwrap();
        let route = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.);
        for query in [
            Rect::new(5., 0., 8., 3.),
            Rect::new(94., 22., 131., 49.),
            Rect::new(392., 72., 779., 74.),
            Rect::new(1000., 10., 1010., 70.),
        ] {
            let mut actual = 0;
            assert!(
                !route
                    .blocked(query, |_| {
                        actual += 1;
                        false
                    })
                    .unwrap()
            );
            assert_eq!(
                actual,
                boxes.iter().filter(|(r, _)| overlaps(query, *r)).count()
            );
        }
        let obstacle = boxes[0].0;
        let distant = CubicBez::new((0., 20.), (0., 12.), (12., 0.), (20., 0.));
        assert!(overlaps(
            obstacle,
            Rect::from_points(distant.p0, distant.p3)
        ));
        assert!(!route.blocks_cubic(distant).unwrap());
    }

    #[test]
    fn cubic_hulls_prune_wide_fans_without_missing_contacts() {
        let offset = Vec2::new(-20., 300.);
        let curve = CubicBez::new((0., 45.), (0., 60.), (50_000., 63.), (50_000., 78.));
        let nodes: Vec<_> = (0..250)
            .map(|index| {
                let x = f64::from(index) * 200. + 120.;
                (
                    Rect::new(x, 0., x + 152., 45.) + offset,
                    ObstacleOwner::Node(index as u32 + 2),
                )
            })
            .collect();
        let tree = Clearance::new(nodes.clone()).unwrap();
        let route = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), offset, 1.);
        let mut broad = 0;
        let mut narrow = 0;
        route
            .blocked(control_bounds(curve), |_| {
                broad += 1;
                false
            })
            .unwrap();
        route
            .query_cubic(curve, None, |_| {
                narrow += 1;
                false
            })
            .unwrap();
        assert!(
            broad > 200 && narrow < 10,
            "candidate boxes {broad} → {narrow}"
        );
        #[cfg(feature = "layout-shoal")]
        {
            let bounds = control_bounds(curve);
            let hulls = route.cubic_hulls(curve, bounds);
            let mut remaining = 64_usize;
            let mut visit = || {
                remaining = remaining
                    .checked_sub(1)
                    .ok_or(RoutePaintError::DetourBudgetExceeded)?;
                Ok(())
            };
            assert_eq!(
                route.query(
                    bounds,
                    Some(&mut visit),
                    |rect| hulls.iter().any(|&hull| overlaps(hull, rect)),
                    |_| false,
                ),
                Ok(false),
            );
        }

        for curve in [
            curve,
            CubicBez::new(curve.p3, curve.p2, curve.p1, curve.p0),
            CubicBez::new((0., 47.), (1_000., 31.), (400., 92.), (1_200., 48.)),
        ] {
            let curve = svg_cubic(curve);
            for (rect, owner) in nodes.iter().copied().chain(
                [0.0, 0.03, 0.03125, 0.0625, 0.5, 0.9375, 0.96875, 0.97, 1.0].map(|t| {
                    let point = curve.eval(t) + offset;
                    (
                        Rect::from_center_size(point, (1., 1.)),
                        ObstacleOwner::GroupTitle(0),
                    )
                }),
            ) {
                let tree = Clearance::new(vec![(rect, owner)]).unwrap();
                let route = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), offset, 1.);
                let expected =
                    route.blocked(control_bounds(curve), |rect| cubic_enters(curve, rect));
                let mut candidates = Vec::new();
                route
                    .collect_candidates_multi(&route.sweep_boxes(curve), &mut candidates)
                    .unwrap();
                assert_eq!(
                    route.blocks_cubic(curve),
                    expected,
                    "{curve:?} near {rect:?}"
                );
                assert_eq!(
                    route.candidates_block_cubic(&candidates, curve),
                    expected,
                    "batched {curve:?} near {rect:?}"
                );
            }
        }
    }

    #[test]
    fn batched_sweep_checks_snapped_endpoints_with_an_open_stroke_boundary() {
        let curve = CubicBez::new((0., 0.), (0., 20.), (80., 40.), (80., 60. - 0.5e-6));
        let offset = Vec2::new(16_384., -512.);
        let outset = 0.75;
        for (bottom, blocked) in [(60.75, false), (60.75 - 0.25e-6, true)] {
            let obstacle = Rect::new(79., bottom, 82., 65.) + offset;
            let tree = Clearance::new(vec![(obstacle, ObstacleOwner::EdgeLabel(1))]).unwrap();
            let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), offset, outset);
            let mut candidates = Vec::new();
            guard
                .collect_candidates_multi(&guard.sweep_boxes(curve), &mut candidates)
                .unwrap();
            assert_eq!(
                guard.candidates_block_cubic(&candidates, curve),
                Ok(blocked)
            );
        }
    }

    #[test]
    fn collect_candidates_multi_distinguishes_node_and_title_outsets() {
        let tree = Clearance::new(vec![
            (
                Rect::new(102.0, 0.0, 140.0, 40.0),
                ObstacleOwner::GroupTitle(0),
            ),
            (Rect::new(202.0, 0.0, 240.0, 40.0), ObstacleOwner::Node(9)),
            (
                Rect::new(500.0, 500.0, 540.0, 540.0),
                ObstacleOwner::Node(10),
            ),
        ])
        .unwrap();
        let route = tree
            .for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.0)
            .with_node_outset(4.0)
            .unwrap();
        let boxes = [
            Rect::new(80.0, 10.0, 100.0, 30.0),
            Rect::new(180.0, 10.0, 200.0, 30.0),
        ];
        let mut candidates = Vec::new();
        route
            .collect_candidates_multi(&boxes, &mut candidates)
            .unwrap();
        // Title at x=102 with stroke_outset=1.0 inflates to x0=101.0 (> 100.0, clear).
        // Node at x=202 with node_outset=4.0 inflates to x0=198.0 (< 200.0, collected).
        // Distant node at x=500 is pruned.
        assert_eq!(candidates, vec![Rect::new(198.0, -4.0, 244.0, 44.0)]);
    }
}
