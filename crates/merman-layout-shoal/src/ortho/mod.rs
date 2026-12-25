//! Bounded orthogonal routing between fixed lead ends in drawing coordinates.

pub(crate) mod comb;
mod search;
mod visibility;

use crate::RoutingStyle;
use crate::model::{Axis, Point, Rect, RoutePoint, Side};
use crate::work::{LayoutError, LayoutResult, Work, WorkControl, reserved};
use search::{Search, Trails};
use std::cmp::Ordering;
use visibility::{Bounds, CorridorSeeds, Grid, GridBuild, GridQuery, Obstacles};

pub(crate) const DEFAULT_MAX_ORTHO_GRID_NODES: usize = 4_096;

/// One span of an already placed drawing. The caller reserves the terminal
/// leads. Each side faces away from its reserved lead, toward the inner span.
#[derive(Clone, Copy, Debug)]
pub struct OrthogonalSpan {
    /// Fixed inner knot and outward side of the source lead.
    pub start: (RoutePoint, Side),
    /// Fixed inner knot and outward side of the target lead.
    pub end: (RoutePoint, Side),
}

type SpanWalls<'a> = (&'a [Rect], &'a [Rect]);

/// The visibility search used for the spans in a routing request.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub enum SpanRouteMode<'a> {
    /// Seed routes from obstacle faces.
    #[default]
    Visibility,
    /// Prefer the centerlines of clear grid channels before searching obstacle faces.
    Grid,
    /// Prefer padded grid channels, using the hard clearance when padding causes a detour.
    SoftClearance {
        /// Padded guide obstacles that seed preferred channels.
        obstacles: &'a [Rect],
        /// Padded clearance-only obstacles that block soft-clearance channels.
        blockers: &'a [Rect],
    },
}

/// Fixed spans and their routing scene in drawing coordinates.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct SpanRouteRequest<'a> {
    /// Guide obstacles that block routes and seed visibility/grid search lines.
    pub obstacles: &'a [Rect],
    /// Clearance-only obstacles. Both sets block routes, while guides seed the initial search.
    pub blockers: &'a [Rect],
    /// Inclusive drawing limit for every span.
    pub bounds: Option<Rect>,
    /// Separation between edges. Obstacles are padded by half this distance.
    pub edge_separation: f64,
    /// Target routing geometry style (`Orthogonal`, `Polyline`, or `Curved`).
    pub routing: RoutingStyle,
    /// Desired separation between parallel runs. Wall and terminal clearance take precedence.
    pub parallel_spacing: f64,
    /// Existing paths that participate in crossing and spacing costs from the first span.
    pub trails: &'a [&'a [RoutePoint]],
    /// Ordered spans to route against the shared obstacle scene.
    pub spans: &'a [OrthogonalSpan],
    /// Visibility/grid search strategy applied to all spans in this batch.
    pub mode: SpanRouteMode<'a>,
}

impl<'a> SpanRouteRequest<'a> {
    /// Creates a default orthogonal [`SpanRouteRequest`] over `obstacles` and `spans`.
    pub fn new(obstacles: &'a [Rect], spans: &'a [OrthogonalSpan], edge_separation: f64) -> Self {
        Self {
            obstacles,
            blockers: &[],
            bounds: None,
            edge_separation,
            routing: RoutingStyle::Orthogonal,
            parallel_spacing: 0.0,
            trails: &[],
            spans,
            mode: SpanRouteMode::Visibility,
        }
    }
}

/// Routes spans in order with one obstacle index. Successful paths include both fixed knots
/// and affect later spans' costs. Polyline routing may use a clear direct diagonal, while
/// curved routing returns channel knots for the caller's painter.
///
/// The visibility search admits at most 4,096 vertices per span. At the cap the router can
/// keep a valid straight or single-turn shortcut. A span without a route yields `None`.
/// Cancellation and work exhaustion abort the batch.
pub fn route_spans(
    request: &SpanRouteRequest<'_>,
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
    let SpanRouteRequest {
        obstacles: guides,
        blockers,
        bounds,
        edge_separation: edge_sep,
        routing,
        parallel_spacing,
        trails,
        spans,
        mode,
    } = *request;
    let mut work = Work::new(control);
    work.check()?;
    if spans.is_empty() {
        return Ok(Vec::new());
    }
    work.charge(spans.len())?;
    let mut routes = reserved(spans.len())?;
    let mut router = OrthoRouter::with_blockers(
        guides,
        blockers,
        edge_sep,
        DEFAULT_MAX_ORTHO_GRID_NODES,
        &mut work,
    )?;
    if !parallel_spacing.is_finite() || parallel_spacing < 0.0 {
        return Err(LayoutError::InvalidInput("invalid parallel route spacing"));
    }
    router.trails.spacing = parallel_spacing;
    router.trails.seed(trails, &mut work)?;
    let prefer_channels = !matches!(mode, SpanRouteMode::Visibility);
    let mut soft = match mode {
        SpanRouteMode::SoftClearance {
            obstacles,
            blockers,
        } => Some(SoftClearance {
            walls: (obstacles, blockers),
            tight: None,
            edge_sep,
            routing,
        }),
        _ => None,
    };
    for &span in spans {
        let path = if let Some(soft) = &mut soft {
            soft.route(&mut router, span, bounds, &mut work)?
        } else {
            router.route_span(span, bounds, routing, prefer_channels, &mut work)?
        };
        if let Some(points) = &path {
            router.record_route(points, &mut work)?;
        }
        routes.push(path);
    }
    work.finish()?;
    Ok(routes)
}

struct SoftClearance<'a> {
    walls: SpanWalls<'a>,
    tight: Option<OrthoRouter>,
    edge_sep: f64,
    routing: RoutingStyle,
}

impl SoftClearance<'_> {
    fn route(
        &mut self,
        padded: &mut OrthoRouter,
        span: OrthogonalSpan,
        frame: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let endpoints = Bounds::between(at(span.start.0), at(span.end.0));
        let outer_scope = frame.map(Bounds::new).transpose()?;
        if outer_scope.is_some_and(|frame| !frame.encloses(endpoints)) {
            return Ok(None);
        }
        // Allow room for a short elbow past the terminals. Try the same local corridor
        // with both clearances before searching the perimeter of the whole scene.
        let interior = endpoints.pad(padded.trails.spacing.max(padded.exterior_pad));
        let local = Some(clipped_window(interior, frame));
        let path = padded.route_span_scoped(span, local, outer_scope, self.routing, true, work)?;
        if path.is_some() {
            return Ok(path);
        }
        let path = self.route_tight(padded, span, local, outer_scope, work)?;
        if path.is_some() {
            return Ok(path);
        }
        let Some(path) = padded.route_span_scoped(span, frame, None, self.routing, true, work)?
        else {
            return self.route_tight(padded, span, frame, None, work);
        };
        // Some edges must go around a wide block. Compare inside the padded route's
        // envelope, leaving enough room for a tighter route on either side of the terminals.
        work.visit(path.len())?;
        let extent = path.iter().fold(interior, |extent, &knot| {
            let p = at(knot);
            extent.union(Bounds::between(p, p))
        });
        let candidate = self.route_tight(
            padded,
            span,
            Some(clipped_window(extent, frame)),
            outer_scope,
            work,
        )?;
        if let Some(candidate) = candidate
            && search::path_cost(&candidate, span, &padded.trails, work)?
                < search::path_cost(&path, span, &padded.trails, work)?
        {
            return Ok(Some(candidate));
        }
        Ok(Some(path))
    }

    fn route_tight(
        &mut self,
        padded: &mut OrthoRouter,
        span: OrthogonalSpan,
        window: Option<Rect>,
        outer_scope: Option<Bounds>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let tight = match &mut self.tight {
            Some(tight) => tight,
            slot @ None => slot.insert(OrthoRouter::with_blockers(
                self.walls.0,
                self.walls.1,
                self.edge_sep,
                DEFAULT_MAX_ORTHO_GRID_NODES,
                work,
            )?),
        };
        // Only the chosen path may enter the trail index. Both searches see the same
        // accepted paths, with no rebuild or replay.
        std::mem::swap(&mut padded.trails, &mut tight.trails);
        let result = tight.route_span_scoped(span, window, outer_scope, self.routing, true, work);
        std::mem::swap(&mut padded.trails, &mut tight.trails);
        result
    }
}

fn clipped_window(window: Bounds, frame: Option<Rect>) -> Rect {
    let [mut x0, mut x1] = window.x;
    let [mut y0, mut y1] = window.y;
    if let Some(frame) = frame {
        let frame = Bounds::of(frame);
        x0 = x0.max(frame.x[0]);
        x1 = x1.min(frame.x[1]);
        y0 = y0.max(frame.y[0]);
        y1 = y1.min(frame.y[1]);
    }
    Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

/// A single span between two fixed knots. A supplied side points from its knot
/// away from the reserved lead. The span can continue outward or turn at the knot.
/// Bounds, when provided, include their boundary and constrain the whole span.
#[derive(Clone, Copy)]
pub(crate) struct OrthoRequest {
    pub start: RoutePoint,
    pub end: RoutePoint,
    pub start_side: Option<Side>,
    pub end_side: Option<Side>,
    pub bounds: Option<Rect>,
}

/// An occupied or candidate centerline interval. `fixed` is y for a horizontal
/// interval and x for a vertical one. `min` and `max` are along the travel axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OrthoSegment {
    pub axis: Axis,
    pub fixed: f64,
    pub min: f64,
    pub max: f64,
}

impl OrthoSegment {
    pub(crate) fn between(a: RoutePoint, b: RoutePoint) -> Option<Self> {
        Self::from_points(at(a), at(b))
    }

    fn from_points(a: Point, b: Point) -> Option<Self> {
        let axis = match (a.x == b.x, a.y == b.y) {
            (false, true) => Axis::Horizontal,
            (true, false) => Axis::Vertical,
            _ => return None,
        };
        let (a, fixed) = project(axis, a);
        let (b, _) = project(axis, b);
        let (min, max) = (a.min(b), a.max(b));
        (min < max && [min, max, fixed].into_iter().all(f64::is_finite)).then_some(Self {
            axis,
            fixed: zero(fixed),
            min: zero(min),
            max: zero(max),
        })
    }

    /// Visits each maximal coalesced orthogonal run in `points`.
    pub(crate) fn visit_merged(
        points: &[RoutePoint],
        work: &mut Work<'_>,
        mut visit: impl FnMut(Self, &mut Work<'_>) -> LayoutResult<()>,
    ) -> LayoutResult<()> {
        let mut current: Option<Self> = None;
        for pair in points.windows(2) {
            work.visit(1)?;
            if at(pair[0]) == at(pair[1]) {
                continue;
            }
            let Some(leg) = Self::between(pair[0], pair[1]) else {
                if let Some(prev) = current.take() {
                    visit(prev, work)?;
                }
                continue;
            };
            if let Some(prev) = &mut current
                && prev.axis == leg.axis
                && prev.fixed == leg.fixed
            {
                prev.min = prev.min.min(leg.min);
                prev.max = prev.max.max(leg.max);
            } else if let Some(prev) = current.replace(leg) {
                visit(prev, work)?;
            }
        }
        if let Some(prev) = current {
            visit(prev, work)?;
        }
        Ok(())
    }
}

/// Reuses the obstacle index, visibility corridors, and query buffers within one drawing.
pub(crate) struct OrthoRouter {
    obstacles: Obstacles,
    exterior_pad: f64,
    max_ortho_grid_nodes: usize,
    visibility: [Visibility; 2],
    channels: Visibility,
    search: Search,
    trails: Trails,
    scratch_rays: Vec<OrthoSegment>,
}

#[derive(Default)]
struct Visibility {
    corridors: Option<Vec<OrthoSegment>>,
    grid: Grid,
    outer_exceeds_cap: Option<(Bounds, bool, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Centerlines,
    GuideFaces,
    BlockerFaces,
}

enum StageResult {
    Optimal(Vec<RoutePoint>),
    Improved {
        path: Vec<RoutePoint>,
        cost: f64,
        overlaps: bool,
        touches_frame: bool,
    },
    Unchanged,
    ExceedsCap,
}

struct StageQuery<'a> {
    request: OrthoRequest,
    goal: &'a search::Goal,
    bounds: Bounds,
    scope_bounds: Option<Bounds>,
    guarded: bool,
    anchors: [Point; 2],
    lower_bound: f64,
    prefer_channels: bool,
    may_use_frame: bool,
    require_separation: bool,
}

impl OrthoRouter {
    fn route_span(
        &mut self,
        span: OrthogonalSpan,
        bounds: Option<Rect>,
        routing: RoutingStyle,
        prefer_channels: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        self.route_span_scoped(span, bounds, None, routing, prefer_channels, work)
    }

    fn route_span_scoped(
        &mut self,
        span: OrthogonalSpan,
        bounds: Option<Rect>,
        scope_bounds: Option<Bounds>,
        routing: RoutingStyle,
        prefer_channels: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        if routing == RoutingStyle::Polyline
            && let Some(path) = self.direct_polyline(span, bounds, work)?
        {
            return Ok(Some(path));
        }
        self.route_with_preference_scoped(
            OrthoRequest {
                start: span.start.0,
                end: span.end.0,
                start_side: Some(span.start.1),
                end_side: Some(span.end.1),
                bounds,
            },
            scope_bounds,
            prefer_channels,
            work,
        )
    }

    /// Obstacles are inflated by `edge_sep / 2`. A route may touch the inflated
    /// boundary and must stay outside the open interior.
    pub(crate) fn new(
        obstacles: &[Rect],
        edge_sep: f64,
        max_ortho_grid_nodes: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        Self::with_blockers(obstacles, &[], edge_sep, max_ortho_grid_nodes, work)
    }

    /// Sets the hard obstacle halo independently of the accepted-route spacing.
    #[cfg(feature = "grid")]
    pub(crate) fn with_node_clearance(
        obstacles: &[Rect],
        node_clearance: f64,
        max_ortho_grid_nodes: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        Self::with_obstacles(obstacles, &[], node_clearance, max_ortho_grid_nodes, work)
    }

    fn with_blockers(
        guides: &[Rect],
        blockers: &[Rect],
        edge_sep: f64,
        max_ortho_grid_nodes: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.check()?;
        if !edge_sep.is_finite() || edge_sep < 0.0 {
            return Err(LayoutError::InvalidInput(
                "invalid orthogonal edge separation",
            ));
        }
        Self::with_obstacles(guides, blockers, edge_sep / 2.0, max_ortho_grid_nodes, work)
    }

    fn with_obstacles(
        guides: &[Rect],
        blockers: &[Rect],
        margin: f64,
        max_ortho_grid_nodes: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let obstacles = Obstacles::new(guides, blockers, margin, work)?;
        work.finish()?;
        Ok(Self {
            obstacles,
            exterior_pad: margin.max(1.0),
            max_ortho_grid_nodes,
            visibility: Default::default(),
            channels: Default::default(),
            search: Search::default(),
            trails: Trails::default(),
            scratch_rays: Vec::new(),
        })
    }

    pub(crate) fn direct_polyline(
        &self,
        span: OrthogonalSpan,
        frame: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let (start, end) = (at(span.start.0), at(span.end.0));
        let leaves = |side, from: Point, to: Point| match side {
            Side::Top => to.y <= from.y,
            Side::Right => to.x >= from.x,
            Side::Bottom => to.y >= from.y,
            Side::Left => to.x <= from.x,
        };
        if !search::distance(start, end).is_finite()
            || start.x == end.x
            || start.y == end.y
            || !leaves(span.start.1, start, end)
            || !leaves(span.end.1, end, start)
        {
            return Ok(None);
        }
        let frame = frame.map(Bounds::new).transpose()?;
        if frame.is_some_and(|f| !f.contains(start) || !f.contains(end))
            || !self.obstacles.diagonal_is_clear(start, end, work)?
        {
            return Ok(None);
        }
        let mut path = reserved(2)?;
        path.extend([span.start.0, span.end.0]);
        Ok(Some(path))
    }

    /// Returns the complete inner span, including both unchanged endpoint knots.
    pub(crate) fn route(
        &mut self,
        request: OrthoRequest,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        self.route_with_preference(request, false, work)
    }

    /// Finds an alternate span without using any occupied parallel interval.
    #[allow(
        dead_code,
        reason = "Grid and swimlane routing use parallel trail clearance."
    )]
    pub(crate) fn route_clear_of_trails(
        &mut self,
        request: OrthoRequest,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        work.check()?;
        let result = self.route_inner(request, None, false, true, work)?;
        work.finish()?;
        Ok(result)
    }

    #[allow(
        dead_code,
        reason = "Grid and swimlane routing set parallel trail spacing."
    )]
    pub(crate) fn set_trail_spacing(&mut self, spacing: f64) {
        self.trails.spacing = spacing;
    }

    fn route_with_preference(
        &mut self,
        request: OrthoRequest,
        prefer_channels: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        self.route_with_preference_scoped(request, None, prefer_channels, work)
    }

    fn route_with_preference_scoped(
        &mut self,
        request: OrthoRequest,
        scope_bounds: Option<Bounds>,
        prefer_channels: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        work.check()?;
        let result = self.route_inner(request, scope_bounds, prefer_channels, false, work)?;
        work.finish()?;
        Ok(result)
    }

    fn route_inner(
        &mut self,
        request: OrthoRequest,
        scope_bounds: Option<Bounds>,
        prefer_channels: bool,
        require_separation: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let (start, end) = (at(request.start), at(request.end));
        let min_vertices = 1 + usize::from(start.x != end.x) + usize::from(start.y != end.y);
        if self.max_ortho_grid_nodes < min_vertices || !search::distance(start, end).is_finite() {
            return Ok(None);
        }
        let explicit = request.bounds.map(Bounds::new).transpose()?;
        let pad = self.exterior_pad.max(self.trails.spacing);
        let Some(bounds) = explicit
            .or_else(|| self.obstacles.window(start, end, pad))
            .filter(|b| b.contains(start) && b.contains(end))
        else {
            return Ok(None);
        };
        let seeds = [
            (Axis::Horizontal, start),
            (Axis::Vertical, start),
            (Axis::Horizontal, end),
            (Axis::Vertical, end),
        ];
        let count = if start == end { 2 } else { 4 };
        let [Some(h), Some(v), end_h, end_v, ..] =
            self.obstacles.rays(&seeds[..count], bounds, work)?
        else {
            return Ok(None);
        };
        let start_rays = [h, v];
        if start == end {
            let mut path = reserved(2)?;
            path.push(request.start);
            if request.start != request.end {
                path.push(request.end);
            }
            return Ok(Some(path));
        }
        let (Some(h), Some(v)) = (end_h, end_v) else {
            return Ok(None);
        };
        let end_rays = [h, v];
        let goal = search::Goal::new(end, end_rays, request.end_side);
        if !goal.has_terminal_leg()
            || !search::Goal::new(start, start_rays, request.start_side).has_terminal_leg()
        {
            return Ok(None);
        }
        let quick = search::quick(
            request,
            [start_rays, end_rays],
            &self.trails,
            require_separation,
            work,
        )?;
        let lower_bound = goal.lower_bound(start, request.start_side.map(Side::axis));
        let mut cutoff = quick.as_ref().map_or(f64::INFINITY, |p| p.cost);
        if let Some(path) = quick.as_ref().filter(|_| cutoff <= lower_bound) {
            return Ok(Some(path.emit(request)?));
        }
        let mut rays = [start_rays[0]; 12];
        rays[..4].copy_from_slice(&[start_rays[0], start_rays[1], end_rays[0], end_rays[1]]);
        let ray_count = self.offset_rays(&mut rays, [start, end], bounds, work)?;
        let rays = &mut rays[..ray_count];
        let all_faces = self.obstacles.has_blockers();
        let quick_contested = quick.as_ref().is_some_and(|p| p.contested);
        let stage_query = StageQuery {
            request,
            goal: &goal,
            bounds,
            scope_bounds: scope_bounds.filter(|&outer| outer != bounds && outer.encloses(bounds)),
            guarded: explicit.is_some(),
            anchors: [start, end],
            lower_bound,
            prefer_channels,
            may_use_frame: quick.is_none() || quick_contested,
            require_separation,
        };
        let mut best = None;
        let mut compare_blockers = quick_contested;
        if prefer_channels {
            match self.run_stage(
                Stage::Centerlines,
                &stage_query,
                rays,
                (cutoff, false),
                work,
            )? {
                StageResult::Optimal(path) => return Ok(Some(path)),
                StageResult::ExceedsCap => return quick.map(|p| p.emit(request)).transpose(),
                StageResult::Improved {
                    path,
                    cost,
                    overlaps,
                    touches_frame,
                } => {
                    best = Some(path);
                    cutoff = cost;
                    if all_faces {
                        compare_blockers = overlaps || touches_frame;
                    }
                    if !overlaps && !compare_blockers {
                        return Ok(best);
                    }
                }
                StageResult::Unchanged if quick.is_some() && !quick_contested => {
                    return quick.map(|p| p.emit(request)).transpose();
                }
                StageResult::Unchanged => {}
            }
        }
        let refining = prefer_channels && (best.is_some() || quick_contested);
        let blocker_near = |this: &Self, cutoff: f64, work: &mut Work<'_>| {
            this.obstacles
                .has_blocker_near(start, end, (cutoff - lower_bound) / 2.0, work)
        };
        if prefer_channels && all_faces && cutoff.is_finite() {
            let mut need_guide = !blocker_near(self, cutoff, work)?;
            if !need_guide {
                match self.run_stage(
                    Stage::BlockerFaces,
                    &stage_query,
                    rays,
                    (cutoff, refining),
                    work,
                )? {
                    StageResult::Optimal(path) | StageResult::Improved { path, .. } => {
                        return Ok(Some(path));
                    }
                    StageResult::Unchanged => {}
                    StageResult::ExceedsCap => need_guide = true,
                }
            }
            if need_guide
                && let StageResult::Optimal(path) | StageResult::Improved { path, .. } = self
                    .run_stage(
                        Stage::GuideFaces,
                        &stage_query,
                        rays,
                        (cutoff, refining),
                        work,
                    )?
            {
                return Ok(Some(path));
            }
        } else {
            let guide_capped = match self.run_stage(
                Stage::GuideFaces,
                &stage_query,
                rays,
                (cutoff, refining),
                work,
            )? {
                StageResult::Optimal(path) => return Ok(Some(path)),
                StageResult::Improved {
                    path,
                    cost,
                    overlaps,
                    touches_frame,
                } => {
                    best = Some(path);
                    cutoff = cost;
                    if all_faces {
                        compare_blockers = overlaps || touches_frame;
                    }
                    false
                }
                StageResult::Unchanged => false,
                StageResult::ExceedsCap => true,
            };
            if all_faces
                && !guide_capped
                && (!cutoff.is_finite() || (compare_blockers && blocker_near(self, cutoff, work)?))
                && let StageResult::Optimal(path) | StageResult::Improved { path, .. } = self
                    .run_stage(
                        Stage::BlockerFaces,
                        &stage_query,
                        rays,
                        (cutoff, refining),
                        work,
                    )?
            {
                best = Some(path);
            }
        }
        match best {
            Some(path) => Ok(Some(path)),
            None => quick.map(|p| p.emit(request)).transpose(),
        }
    }

    fn run_stage(
        &mut self,
        stage: Stage,
        q: &StageQuery<'_>,
        rays: &mut [OrthoSegment],
        (cutoff, refining_grid): (f64, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<StageResult> {
        let view = match stage {
            Stage::Centerlines => {
                if self.channels.corridors.is_none() {
                    self.channels.corridors =
                        Some(self.obstacles.corridors(CorridorSeeds::Centerlines, work)?);
                }
                &mut self.channels
            }
            Stage::GuideFaces => {
                if self.visibility[0].corridors.is_none() {
                    self.visibility[0].corridors = Some(if q.prefer_channels {
                        self.obstacles.with_grid_faces(
                            self.channels.corridors.as_deref().unwrap_or_default(),
                            work,
                        )?
                    } else {
                        self.obstacles.corridors(CorridorSeeds::All, work)?
                    });
                }
                &mut self.visibility[0]
            }
            Stage::BlockerFaces => {
                if self.visibility[1].corridors.is_none() {
                    if self.visibility[0].corridors.is_none() && q.prefer_channels {
                        // Build guide-band and blocker faces in a single sweep pass when the
                        // intermediate GuideFaces stage was bypassed.
                        self.visibility[1].corridors = Some(self.obstacles.with_all_grid_faces(
                            self.channels.corridors.as_deref().unwrap_or_default(),
                            work,
                        )?);
                    } else {
                        if self.visibility[0].corridors.is_none() {
                            self.visibility[0].corridors =
                                Some(self.obstacles.corridors(CorridorSeeds::All, work)?);
                        }
                        let base = self.visibility[0].corridors.as_deref().unwrap_or_default();
                        self.visibility[1].corridors =
                            Some(self.obstacles.with_blocker_faces(base, work)?);
                    }
                }
                &mut self.visibility[1]
            }
        };
        let corridors = view.corridors.as_deref().unwrap_or_default();
        let cap = self.max_ortho_grid_nodes;
        let (terminals, search_bounds) = if let Some(outer) = q.scope_bounds
            && view.outer_exceeds_cap != Some((outer, q.guarded, cap))
        {
            self.scratch_rays.clear();
            self.scratch_rays
                .try_reserve(rays.len() + 8)
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.scratch_rays.extend_from_slice(rays);
            view.grid.collect_window_border_rays(
                &self.obstacles,
                outer,
                q.bounds,
                q.guarded,
                &mut self.scratch_rays,
                work,
            )?;
            let scoped_query = GridQuery {
                bounds: outer,
                guarded: q.guarded,
                anchors: q.anchors,
                rays: &mut self.scratch_rays,
                cap,
            };
            match view
                .grid
                .build(corridors, &self.obstacles, scoped_query, work)?
            {
                GridBuild::Ready(terminals) => (terminals, Some(q.bounds)),
                GridBuild::MissingTerminal => return Ok(StageResult::Unchanged),
                GridBuild::ExceedsCap => {
                    if view.grid.crossing_cache_exceeds_cap() {
                        view.outer_exceeds_cap = Some((outer, q.guarded, cap));
                    }
                    let fallback_query = GridQuery {
                        bounds: q.bounds,
                        guarded: q.guarded,
                        anchors: q.anchors,
                        rays,
                        cap,
                    };
                    match view
                        .grid
                        .build(corridors, &self.obstacles, fallback_query, work)?
                    {
                        GridBuild::Ready(terminals) => (terminals, None),
                        GridBuild::MissingTerminal => return Ok(StageResult::Unchanged),
                        GridBuild::ExceedsCap => return Ok(StageResult::ExceedsCap),
                    }
                }
            }
        } else {
            let query = GridQuery {
                bounds: q.bounds,
                guarded: q.guarded,
                anchors: q.anchors,
                rays,
                cap,
            };
            match view.grid.build(corridors, &self.obstacles, query, work)? {
                GridBuild::Ready(terminals) => (terminals, None),
                GridBuild::MissingTerminal => return Ok(StageResult::Unchanged),
                GridBuild::ExceedsCap => return Ok(StageResult::ExceedsCap),
            }
        };
        let expansion_limit =
            if cutoff.is_finite() && (refining_grid || stage == Stage::BlockerFaces) {
                4 * rays.len()
            } else {
                usize::MAX
            };
        let Some((path, cost)) = self.search.route(
            (&view.grid, terminals, search_bounds),
            q.request,
            q.goal,
            &self.trails,
            (
                cutoff,
                expansion_limit,
                refining_grid || q.require_separation,
            ),
            work,
        )?
        else {
            return Ok(StageResult::Unchanged);
        };
        if cost <= q.lower_bound {
            return Ok(StageResult::Optimal(path));
        }
        let check_blockers = stage != Stage::BlockerFaces && self.obstacles.has_blockers();
        let overlaps = (stage == Stage::Centerlines || check_blockers)
            && self.trails.overlaps_route(&path, work)?;
        let touches_frame = if check_blockers && !overlaps && q.may_use_frame {
            let turns = path
                .get(1..path.len().saturating_sub(1))
                .unwrap_or_default();
            work.visit(turns.len())?;
            turns
                .iter()
                .any(|p| q.bounds.x.contains(&p.x) || q.bounds.y.contains(&p.y))
        } else {
            false
        };
        Ok(StageResult::Improved {
            path,
            cost,
            overlaps,
            touches_frame,
        })
    }

    fn offset_rays(
        &self,
        rays: &mut [OrthoSegment; 12],
        anchors: [Point; 2],
        bounds: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<usize> {
        let pitch = self.trails.spacing;
        if pitch == 0.0 || self.trails.is_empty() {
            return Ok(4);
        }
        let mut seeds = [(Axis::Horizontal, anchors[0]); 8];
        let mut seed_count = 0;
        for (slot, at) in anchors.into_iter().enumerate() {
            for (axis, ray) in [
                (Axis::Horizontal, rays[2 * slot + 1]),
                (Axis::Vertical, rays[2 * slot]),
            ] {
                let (_, fixed) = project(axis, at);
                for offset in [(fixed - pitch).next_down(), (fixed + pitch).next_up()] {
                    if (ray.min..=ray.max).contains(&offset) {
                        let pt = if axis == Axis::Horizontal {
                            Point { y: offset, ..at }
                        } else {
                            Point { x: offset, ..at }
                        };
                        seeds[seed_count] = (axis, pt);
                        seed_count += 1;
                    }
                }
            }
        }
        let mut count = 4;
        if seed_count > 0 {
            for ray in self
                .obstacles
                .rays(&seeds[..seed_count], bounds, work)?
                .into_iter()
                .flatten()
            {
                rays[count] = ray;
                count += 1;
            }
        }
        Ok(count)
    }

    /// Records the orthogonal legs of one accepted edge.
    pub(crate) fn record_route(
        &mut self,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.trails.record(points, work)
    }

    /// Returns the inclusive cross-axis range through which the entire segment can slide without entering a halo.
    #[cfg(any(test, feature = "grid", feature = "orthogonal-refinement"))]
    pub(crate) fn channel(
        &self,
        segment: OrthoSegment,
        bounds: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[f64; 2]>> {
        work.check()?;
        let motion = other_axis(segment.axis);
        let across = [segment.min, segment.max];
        let result = if ![segment.min, segment.max, segment.fixed]
            .into_iter()
            .all(f64::is_finite)
            || segment.min >= segment.max
        {
            None
        } else if let Some(bounds) = bounds.map(Bounds::new).transpose()? {
            let (slide, extent) = bounds.project(motion);
            if across[0] < extent[0]
                || across[1] > extent[1]
                || segment.fixed < slide[0]
                || segment.fixed > slide[1]
            {
                None
            } else {
                self.obstacles
                    .free_span(motion, segment.fixed, across, slide, work)?
            }
        } else {
            self.obstacles.free_span(
                motion,
                segment.fixed,
                across,
                [f64::NEG_INFINITY, f64::INFINITY],
                work,
            )?
        };
        work.finish()?;
        Ok(result)
    }

    /// Checks a fixed orthogonal trace in batches. A clearance-only query need
    /// not find the two obstacles limiting how far each leg could slide.
    #[cfg(feature = "grid")]
    pub(crate) fn orthogonal_path_is_clear(
        &self,
        path: &[RoutePoint],
        frame: Rect,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let frame = Bounds::new(frame)?;
        const LEGS: usize = 8;
        for (index, chunk) in path.get(1..).unwrap_or_default().chunks(LEGS).enumerate() {
            let mut from = at(path[index * LEGS]);
            let mut legs = [frame; LEGS];
            let mut count = 0;
            for &knot in chunk {
                let to = at(knot);
                if from == to {
                    continue;
                }
                if OrthoSegment::from_points(from, to).is_none()
                    || !frame.contains(from)
                    || !frame.contains(to)
                {
                    return Ok(false);
                }
                legs[count] = Bounds::between(from, to);
                count += 1;
                from = to;
            }
            if count != 0
                && !self
                    .obstacles
                    .orthogonal_legs_are_clear(&legs[..count], work)?
            {
                return Ok(false);
            }
        }
        work.finish()?;
        Ok(true)
    }

    /// Checks a guarded corner or terminal footprint against the scope's obstacle halos.
    #[cfg(feature = "grid")]
    pub(crate) fn area_is_clear(
        &self,
        area: Bounds,
        frame: Bounds,
        terminal: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        work.visit(1)?;
        if !area.finite() || !frame.encloses(area) {
            return Ok(false);
        }
        self.obstacles.area_is_clear(area, terminal, work)
    }
}

fn at(knot: RoutePoint) -> Point {
    Point {
        x: zero(knot.x),
        y: zero(knot.y),
    }
}

fn zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

fn project(axis: Axis, point: Point) -> (f64, f64) {
    match axis {
        Axis::Horizontal => (point.x, point.y),
        Axis::Vertical => (point.y, point.x),
    }
}

fn axis_id(axis: Axis) -> usize {
    usize::from(axis == Axis::Vertical)
}

fn other_axis(axis: Axis) -> Axis {
    match axis {
        Axis::Horizontal => Axis::Vertical,
        Axis::Vertical => Axis::Horizontal,
    }
}

#[track_caller]
fn sort<T>(
    values: &mut [T],
    cmp: impl Fn(&T, &T) -> Ordering,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if values.len() > 1 {
        work.charge_sort(values.len())?;
        values.sort_unstable_by(cmp);
        work.check()?;
    }
    Ok(())
}

fn reset<T: Clone>(
    values: &mut Vec<T>,
    len: usize,
    value: T,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.charge(len)?;
    values.clear();
    values
        .try_reserve(len)
        .map_err(|_| LayoutError::AllocationLimit)?;
    values.resize(len, value);
    Ok(())
}

#[cfg(test)]
mod tests;
