use super::{PaintCharge, RoutePaintError};
use crate::route_types::{Endpoint, RoutePoint, Side};
use kurbo::{CubicBez, Line, ParamCurve, PathSeg, Point, Rect, Vec2};
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::{LayoutError, NoopWorkControl, WorkControl};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow::{Break, Continue};
use std::sync::Arc;

const DETOUR_WORK_LIMIT: usize = 4096;

pub(super) struct DetourBudget<'a> {
    remaining: usize,
    allow_shortcuts: bool,
    pub(super) work: PaintCharge<'a>,
}

impl Default for DetourBudget<'_> {
    fn default() -> Self {
        Self::new(false, PaintCharge::default())
    }
}

impl<'a> DetourBudget<'a> {
    pub(super) fn new(allow_shortcuts: bool, work: PaintCharge<'a>) -> Self {
        Self {
            remaining: DETOUR_WORK_LIMIT,
            allow_shortcuts,
            work,
        }
    }

    pub(super) fn can_try_shortcut(&self) -> bool {
        // Leave most of the shared work for recovering a blocked solved leg.
        self.allow_shortcuts && self.remaining > DETOUR_WORK_LIMIT * 7 / 8
    }

    fn visit_shortcut(&mut self) -> Result<(), RoutePaintError> {
        if !self.can_try_shortcut() {
            return Err(RoutePaintError::DetourBudgetExceeded);
        }
        self.visit_local()
    }

    fn visit(&mut self) -> Result<(), RoutePaintError> {
        self.visit_local()?;
        self.work.charge(1)
    }

    fn visit_local(&mut self) -> Result<(), RoutePaintError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(RoutePaintError::DetourBudgetExceeded)?;
        Ok(())
    }
}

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
    endpoint: Endpoint,
    coordinates: [u64; 2],
    side: Option<Side>,
}

impl TerminalContact {
    pub fn new(endpoint: Endpoint, point: RoutePoint) -> Self {
        let coordinate_key = |value: f64| if value == 0.0 { 0 } else { value.to_bits() };
        Self {
            endpoint,
            coordinates: [point.x, point.y].map(coordinate_key),
            side: None,
        }
    }

    pub(super) fn on_side(mut self, side: Side) -> Self {
        self.side = Some(side);
        self
    }

    fn same_position(self, other: Self) -> bool {
        self.endpoint == other.endpoint && self.coordinates == other.coordinates
    }

    fn point(self) -> Point {
        let [x, y] = self.coordinates.map(f64::from_bits);
        Point::new(x, y)
    }
}

impl Hash for TerminalContact {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.endpoint).hash(state);
        match self.endpoint {
            Endpoint::Node(id) | Endpoint::Group(id) => id.hash(state),
        }
        self.coordinates.hash(state);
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
        work.charge_with_checkpoint(boxes.len())?;
        boxes.retain(valid_obstacle);
        if boxes.is_empty() {
            return Ok(Self::default());
        }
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
            recovery: Recovery::None,
            work: PaintCharge::default(),
        }
    }
}

fn valid_obstacle((rect, _): &(Rect, ObstacleOwner)) -> bool {
    rect.is_finite() && rect.x0 < rect.x1 && rect.y0 < rect.y1
}

type DetourVisit<'a> = Option<&'a mut dyn FnMut() -> Result<(), RoutePaintError>>;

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
    recovery: Recovery,
    work: PaintCharge<'a>,
}

#[derive(Clone, Copy)]
enum Recovery {
    None,
    TerminalSiblings,
    HardObstacles,
}

impl<'a> EdgeClearance<'a> {
    /// Sets the centerline clearance from foreign nodes, including the stroke outset.
    pub fn with_node_outset(mut self, outset: f64) -> Self {
        self.node_outset = outset.max(self.stroke_outset);
        self
    }

    pub(super) fn with_visit_charge(mut self, work: PaintCharge<'a>) -> Self {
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

    pub(super) fn with_terminal_recovery(mut self, sides: (Side, Side)) -> Self {
        self.terminal_contacts = self
            .terminal_contacts
            .map(|[a, b]| [a.on_side(sides.0), b.on_side(sides.1)]);
        self.recovery = Recovery::TerminalSiblings;
        self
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
            ObstacleOwner::Node(id) => {
                self.endpoints.0 == Endpoint::Node(id) || self.endpoints.1 == Endpoint::Node(id)
            }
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
                                    && end.endpoint == contact.endpoint
                                    && end.side == contact.side
                                    && contact.side.is_some()
                                    && rect.inflate(outset, outset).contains(end.point()))
                        })
                    })
            }
            ObstacleOwner::GroupTitle(_) => false,
        }
    }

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
        const MAX_BOXES: usize = 8;
        out.clear();
        let Some(obstacles) = self.obstacles else {
            return Ok(());
        };
        let Some((&first, rest)) = boxes.split_first() else {
            return Ok(());
        };
        debug_assert!(boxes.len() <= MAX_BOXES);
        let max_outset = self.node_outset;
        let mut union_query = (first + self.paint_to_layout).inflate(max_outset, max_outset);
        let mut queries = [Rect::ZERO; MAX_BOXES];
        let queries = &mut queries[..boxes.len()];
        queries[0] = union_query;
        for (query, &bounds) in queries[1..].iter_mut().zip(rest) {
            let expanded = (bounds + self.paint_to_layout).inflate(max_outset, max_outset);
            *query = expanded;
            union_query = union_query.union(expanded);
        }
        let mut visit = |rect: Rect,
                         owner: Option<ObstacleOwner>|
         -> Result<std::ops::ControlFlow<(), bool>, RoutePaintError> {
            self.work.charge(1)?;
            if !overlaps(rect, union_query) || !queries.iter().any(|&q| overlaps(rect, q)) {
                return Ok(Continue(false));
            }
            let Some(owner) = owner else {
                return Ok(Continue(true));
            };
            let outset = if matches!(owner, ObstacleOwner::Node(_)) {
                self.node_outset
            } else {
                self.stroke_outset
            };
            if self.is_own_obstacle(owner, rect, outset) {
                return Ok(Continue(false));
            }
            let inflated = (rect - self.paint_to_layout).inflate(outset, outset);
            if boxes.iter().any(|&bounds| overlaps(inflated, bounds)) {
                PaintCharge::try_reserve(out, 1)?;
                out.push(inflated);
            }
            Ok(Continue(true))
        };

        #[cfg(feature = "layout-shoal")]
        {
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
        let Some(obstacles) = self.obstacles else {
            return Ok(false);
        };
        let max_outset = self.node_outset;
        let query = (bounds + self.paint_to_layout).inflate(max_outset, max_outset);
        let mut visit = |rect: Rect,
                         owner: Option<ObstacleOwner>|
         -> Result<std::ops::ControlFlow<(), bool>, RoutePaintError> {
            if let Some(charge) = detour_visit.as_deref_mut() {
                charge()?;
            }
            self.work.charge(1)?;
            if !overlaps(rect, query) {
                return Ok(Continue(false));
            }
            let outset = if matches!(owner, Some(ObstacleOwner::Node(_))) {
                self.node_outset
            } else {
                self.stroke_outset
            };
            let own = owner.is_some_and(|owner| self.is_own_obstacle(owner, rect, outset));
            if own || !near_curve(rect) {
                return Ok(Continue(false));
            }
            if owner.is_some() && enters((rect - self.paint_to_layout).inflate(outset, outset)) {
                return Ok(Break(()));
            }
            Ok(Continue(true))
        };

        #[cfg(feature = "layout-shoal")]
        {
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
        let (from, to) = (curve.p0, curve.p3);
        let budget_work = budget.work;
        let mut charge_visit = || budget.visit_shortcut();
        let mut attempt = || {
            budget_work.charge(1)?;
            charge_visit()?;
            Ok(!self.query_line(from, to, Some(&mut charge_visit))?
                && (super::aligned(from, to)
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
        let padding = self.node_outset + 64.0 * f64::EPSILON * magnitude;
        let padded = |hull: Rect| (hull + self.paint_to_layout).inflate(padding, padding);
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
        const LEGS: usize = 4;
        for (index, rest) in points.get(1..).unwrap_or_default().chunks(LEGS).enumerate() {
            let start = index * LEGS;
            let path = &points[start..start + rest.len() + 1];
            if path.len() == 2 {
                if self.blocks_line(path[0], path[1])? {
                    return Ok(true);
                }
                continue;
            }
            let mut legs = [Rect::ZERO; LEGS];
            let legs = &mut legs[..rest.len()];
            let mut bounds = Rect::from_points(path[0], path[0]);
            for (leg, pair) in legs.iter_mut().zip(path.windows(2)) {
                let extent = Rect::from_points(pair[0], pair[1]);
                bounds = bounds.union(extent);
                *leg = (extent + self.paint_to_layout).inflate(self.node_outset, self.node_outset);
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
        self.query_line(from, to, Some(&mut || budget.visit_local()))
    }

    fn clear_elbow(
        self,
        from: Point,
        to: Point,
        budget: &mut DetourBudget<'_>,
    ) -> Result<Option<Point>, RoutePaintError> {
        if super::aligned(from, to) {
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
        self,
        from: Point,
        to: Point,
        orthogonal: bool,
        budget: &mut DetourBudget<'_>,
    ) -> Result<Vec<Point>, RoutePaintError> {
        let work = budget.work;
        if let Some(elbow) = self.clear_elbow(from, to, budget)? {
            let mut path = Vec::new();
            work.reserve(&mut path, 2)?;
            path.extend([elbow, to]);
            return Ok(path);
        }
        let mut bounds = Rect::from_points(from, to);
        let mut points = Vec::new();
        loop {
            points.clear();
            work.reserve(&mut points, 1)?;
            points.push(from);
            let mut expanded = bounds;
            let mut allocation = Ok(());
            let occupied = self.query(
                bounds,
                Some(&mut || budget.visit_local()),
                |_| true,
                |rect| {
                    if line_enters(from, from, rect) || line_enters(to, to, rect) {
                        return true;
                    }
                    expanded = expanded.union(rect);
                    allocation = work.reserve(&mut points, 4);
                    if allocation.is_err() {
                        return true;
                    }
                    points.extend([
                        Point::new(rect.x0, rect.y0),
                        Point::new(rect.x0, rect.y1),
                        Point::new(rect.x1, rect.y0),
                        Point::new(rect.x1, rect.y1),
                    ]);
                    false
                },
            )?;
            allocation?;
            if occupied {
                return Err(RoutePaintError::NoClearDetour);
            }
            if let Some(path) = self.visible_path(&points, to, orthogonal, budget)? {
                return Ok(path);
            }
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
            if orthogonal && !super::aligned(from, to) {
                self.clear_elbow(from, to, budget)
            } else {
                Ok((!self.blocks_detour_leg(from, to, budget)?).then_some(to))
            }
        };
        let work = budget.work;
        work.charge(points.len())?;
        let mut pending = VecDeque::new();
        pending
            .try_reserve(points.len())
            .map_err(|_| RoutePaintError::ShaftAllocationFailed)?;
        pending.push_back(0);
        let mut parents = Vec::new();
        PaintCharge::try_reserve(&mut parents, points.len())?;
        parents.resize(points.len(), None);
        while let Some(index) = pending.pop_front() {
            let from = points[index];
            if let Some(elbow) = connect(from, to, budget)? {
                let mut path = Vec::new();
                work.reserve(&mut path, 2)?;
                path.push(to);
                if elbow != to {
                    path.push(elbow);
                }
                let mut current = index;
                while let Some((parent, elbow)) = parents[current] {
                    work.charge(1)?;
                    work.reserve(&mut path, 2)?;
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
        charge: bool,
    ) -> Result<bool, RoutePaintError> {
        if charge {
            self.work.charge(candidates.len())?;
        }
        let bounds = control_bounds(curve);
        Ok(candidates
            .iter()
            .any(|&rect| overlaps(bounds, rect) && cubic_enters(curve, rect)))
    }

    pub(super) fn candidates_block_quarter(
        self,
        candidates: &[Rect],
        start: Point,
        corner: Point,
        end: Point,
        charge: bool,
    ) -> Result<bool, RoutePaintError> {
        if charge {
            self.work.charge(candidates.len())?;
        }
        Ok(candidates
            .iter()
            .any(|&rect| quarter_enters(start, corner, end, rect)))
    }

    pub(super) fn candidates_block_line(
        self,
        candidates: &[Rect],
        from: Point,
        to: Point,
    ) -> Result<bool, RoutePaintError> {
        self.work.charge(candidates.len())?;
        let bounds = Rect::from_points(from, to);
        Ok(candidates
            .iter()
            .any(|&rect| overlaps(bounds, rect) && line_enters(from, to, rect)))
    }
}

pub(super) fn quarter_enters(start: Point, corner: Point, end: Point, obstacle: Rect) -> bool {
    let arc = Rect::from_points(start, end);
    let clipped = obstacle.intersect(arc);
    if clipped.width() <= 0.0 || clipped.height() <= 0.0 {
        return false;
    }
    let center = start + (end - corner);
    let radius = (start - corner).hypot();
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
    let mut near: f64 = 0.0;
    let mut far: f64 = 1.0;
    for (start, delta, min, max) in [
        (from.x, to.x - from.x, rect.x0, rect.x1),
        (from.y, to.y - from.y, rect.y0, rect.y1),
    ] {
        if delta == 0.0 {
            if start <= min || start >= max {
                return false;
            }
        } else {
            let a = (min - start) / delta;
            let b = (max - start) / delta;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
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

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn controlled_fillet_charges_bvh_nodes_and_items() {
        use crate::route_paint::{
            CurveTerminals, RoutePaintRequest, RoutePaintScratch, RouteStyle,
        };
        use crate::route_types::{Axis, Marker};
        use merman_layout_shoal::WorkError;

        struct Limit(usize);
        impl WorkControl for Limit {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }

            fn charge(&mut self, units: usize) -> Result<(), WorkError> {
                self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
                Ok(())
            }
        }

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
        assert!(matches!(
            request.paint_svg_controlled(&mut scratch, &mut Limit(1)),
            Err(RoutePaintError::Work(WorkError::Interrupted))
        ));
        let mut exact = Limit(2);
        let painted = request
            .paint_svg_controlled(&mut scratch, &mut exact)
            .unwrap();
        assert_eq!(exact.0, 0);
        assert!(painted.d.contains("A10,10"), "{}", painted.d);
    }

    #[test]
    fn detour_search_stops_at_the_shared_visit_limit() {
        let middle = Rect::new(45., 10., 95., 50.);
        let walls = [
            Rect::new(116., -2., 124., 6.),
            Rect::new(16., 54., 24., 66.),
        ];
        let tree = Clearance::new(
            std::iter::repeat_n(middle, DETOUR_WORK_LIMIT)
                .chain(walls)
                .map(|rect| (rect, ObstacleOwner::EdgeLabel(1)))
                .collect(),
        )
        .unwrap();
        let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.);
        let mut budget = DetourBudget::default();
        let from = Point::new(20., 0.);
        let to = Point::new(120., 60.);
        assert_eq!(
            guard.detour(from, to, false, &mut budget),
            Err(RoutePaintError::DetourBudgetExceeded),
        );
        assert_eq!(budget.remaining, 0);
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
            let mut budget = DetourBudget {
                remaining: 64,
                ..DetourBudget::default()
            };
            assert_eq!(
                route.query(
                    bounds,
                    Some(&mut || budget.visit()),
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
                assert_eq!(
                    route.blocks_cubic(curve),
                    route.blocked(control_bounds(curve), |rect| cubic_enters(curve, rect)),
                    "{curve:?} near {rect:?}",
                );
            }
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
            .with_node_outset(4.0);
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
