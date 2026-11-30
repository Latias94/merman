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

/// Routes fixed spans in drawing coordinates with one obstacle index.
///
/// Obstacles receive half the edge separation on each side. `bounds`, when
/// supplied, is an inclusive limit for all spans. The visibility search admits
/// at most 4,096 vertices per span. If the cap prevents the search, the router
/// keeps a valid straight or single-turn shortcut when available, even if it
/// incurs a crossing or overlap penalty. The result contains `None` for any
/// span where no route is found. Successful paths include both fixed knots and
/// affect later spans' crossing and overlap cost. Cancellation and work
/// exhaustion abort the batch with an error.
pub fn route_orthogonal_spans(
    obstacles: &[Rect],
    bounds: Option<Rect>,
    edge_sep: f64,
    spans: &[OrthogonalSpan],
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
    route_fixed_spans(
        obstacles,
        bounds,
        edge_sep,
        spans,
        RoutingStyle::Orthogonal,
        control,
    )
}

/// Routes fixed spans with the same walls and terminal leads as [`route_orthogonal_spans`].
/// Polyline routing may use a direct diagonal in a clear corridor. Curved routing
/// returns channel knots for the caller's curve painter.
pub fn route_fixed_spans(
    obstacles: &[Rect],
    bounds: Option<Rect>,
    edge_sep: f64,
    spans: &[OrthogonalSpan],
    routing: RoutingStyle,
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
    route_separated_spans(
        obstacles,
        bounds,
        edge_sep,
        (0.0, &[]),
        spans,
        routing,
        control,
    )
}

/// Routes fixed spans while giving closely spaced parallel runs the same cost as overlap.
/// The provided tracks take part in the spacing and crossing costs from the first span.
/// When the available space is too narrow, wall and terminal clearance take precedence.
#[doc(hidden)]
pub fn route_separated_spans(
    obstacles: &[Rect],
    bounds: Option<Rect>,
    edge_sep: f64,
    tracks: (f64, &[&[RoutePoint]]),
    spans: &[OrthogonalSpan],
    routing: RoutingStyle,
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
    route_separated_spans_with_blockers(
        (obstacles, &[]),
        bounds,
        edge_sep,
        tracks,
        spans,
        routing,
        control,
    )
}

/// Routes spans with guides and clearance-only obstacles. Both kinds block
/// visibility. Begin with runs seeded by guides. Consider clearance-only faces
/// when the bounded guide grid leaves room to improve the route.
#[doc(hidden)]
pub fn route_separated_spans_with_blockers(
    obstacles: (&[Rect], &[Rect]),
    bounds: Option<Rect>,
    edge_sep: f64,
    tracks: (f64, &[&[RoutePoint]]),
    spans: &[OrthogonalSpan],
    routing: RoutingStyle,
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
    route_span_batch(
        obstacles,
        bounds,
        edge_sep,
        tracks,
        spans,
        (routing, false),
        control,
    )
}

/// Routes around placed grid cells via the centers of unobstructed gaps. When no
/// uncontested centerline route exists, the obstacle-face search can improve it.
#[doc(hidden)]
pub fn route_grid_spans_with_blockers(
    obstacles: (&[Rect], &[Rect]),
    bounds: Option<Rect>,
    edge_sep: f64,
    tracks: (f64, &[&[RoutePoint]]),
    spans: &[OrthogonalSpan],
    routing: RoutingStyle,
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
    route_span_batch(
        obstacles,
        bounds,
        edge_sep,
        tracks,
        spans,
        (routing, true),
        control,
    )
}

fn route_span_batch(
    (guides, blockers): (&[Rect], &[Rect]),
    bounds: Option<Rect>,
    edge_sep: f64,
    (parallel_spacing, tracks): (f64, &[&[RoutePoint]]),
    spans: &[OrthogonalSpan],
    (routing, prefer_channels): (RoutingStyle, bool),
    control: &mut impl WorkControl,
) -> Result<Vec<Option<Vec<RoutePoint>>>, LayoutError> {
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
    for track in tracks {
        work.visit(1)?;
        router.record_route(track, &mut work)?;
    }
    for &span in spans {
        let path = if routing == RoutingStyle::Polyline
            && let Some(path) = router.direct_polyline(span, bounds, &mut work)?
        {
            Some(path)
        } else {
            let request = OrthoRequest {
                start: span.start.0,
                end: span.end.0,
                start_side: Some(span.start.1),
                end_side: Some(span.end.1),
                bounds,
            };
            router.route_with_preference(request, prefer_channels, &mut work)?
        };
        if let Some(points) = &path {
            router.record_route(points, &mut work)?;
        }
        routes.push(path);
    }
    work.finish()?;
    Ok(routes)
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
}

/// Reuses the obstacle index, visibility corridors, and query buffers within one drawing.
pub(crate) struct OrthoRouter {
    obstacles: Obstacles,
    exterior_pad: f64,
    max_ortho_grid_nodes: usize,
    visibility: [Visibility; 2],
    channels: [Visibility; 2],
    search: Search,
    trails: Trails,
}

#[derive(Default)]
struct Visibility {
    corridors: Option<Vec<OrthoSegment>>,
    grid: Grid,
}

impl OrthoRouter {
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
        let margin = edge_sep * 0.5;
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
        })
    }

    pub(crate) fn direct_polyline(
        &self,
        span: OrthogonalSpan,
        frame: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let start = at(span.start.0);
        let end = at(span.end.0);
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
        if frame.is_some_and(|frame| !frame.contains(start) || !frame.contains(end))
            || !self.obstacles.diagonal_is_clear(start, end, work)?
        {
            return Ok(None);
        }
        let mut path = reserved(2)?;
        path.extend([span.start.0, span.end.0]);
        Ok(Some(path))
    }

    /// Returns the complete inner span, including both unchanged endpoint knots.
    /// A cap below the minimum for the endpoint geometry declines the span.
    /// If the grid exceeds the cap, a valid shortcut is returned when available.
    /// The caller can retain its previous route if no route is found.
    pub(crate) fn route(
        &mut self,
        request: OrthoRequest,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        self.route_with_preference(request, false, work)
    }

    fn route_with_preference(
        &mut self,
        request: OrthoRequest,
        prefer_channels: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        work.check()?;
        let result = self.route_inner(request, prefer_channels, work)?;
        work.finish()?;
        Ok(result)
    }

    fn route_inner(
        &mut self,
        request: OrthoRequest,
        prefer_channels: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let cap = self.max_ortho_grid_nodes;
        let start = at(request.start);
        let end = at(request.end);
        let min_vertices = 1 + usize::from(start.x != end.x) + usize::from(start.y != end.y);
        if cap < min_vertices || !search::distance(start, end).is_finite() {
            return Ok(None);
        }
        let explicit = request.bounds.map(Bounds::new).transpose()?;
        let pad = self.exterior_pad.max(self.trails.spacing);
        let bounds = explicit.or_else(|| self.obstacles.window(start, end, pad));
        let Some(bounds) = bounds.filter(|b| b.contains(start) && b.contains(end)) else {
            return Ok(None);
        };
        let Some(start_rays) = self.obstacles.rays(start, bounds, work)? else {
            return Ok(None);
        };
        if start == end {
            let mut path = reserved(2)?;
            path.push(request.start);
            if request.start != request.end {
                path.push(request.end);
            }
            return Ok(Some(path));
        }
        let Some(end_rays) = self.obstacles.rays(end, bounds, work)? else {
            return Ok(None);
        };
        let goal = search::Goal::new(end, end_rays, request.end_side);
        if !goal.has_terminal_leg()
            || !search::Goal::new(start, start_rays, request.start_side).has_terminal_leg()
        {
            return Ok(None);
        }
        let quick = search::quick(request, [start_rays, end_rays], &self.trails, work)?;
        let lower_bound = goal.lower_bound(start, request.start_side.map(Side::axis));
        let mut cutoff = quick.as_ref().map_or(f64::INFINITY, |path| path.cost);
        if let Some(path) = quick.as_ref().filter(|_| cutoff <= lower_bound) {
            return Ok(Some(path.emit(request)?));
        }
        let mut rays = [start_rays[0]; 12];
        rays[..4].copy_from_slice(&[start_rays[0], start_rays[1], end_rays[0], end_rays[1]]);
        let ray_count = self.offset_rays(&mut rays, [start, end], bounds, work)?;
        let all_faces = self.obstacles.has_blockers();
        let mut best = None;
        let quick_contested = quick.as_ref().is_some_and(|path| path.contested);
        let mut compare_blockers = quick_contested;
        let may_use_frame = quick.is_none() || quick_contested;
        let modes: &[_] = if prefer_channels {
            &[CorridorSeeds::Centerlines, CorridorSeeds::All]
        } else {
            &[CorridorSeeds::All]
        };
        let mut centerline_uncontested = quick.is_some() && !quick_contested;
        for &seeds in modes {
            let centerlines = seeds == CorridorSeeds::Centerlines;
            let (views, grid_channels) = if centerlines {
                (&mut self.channels, None)
            } else {
                let channels = prefer_channels
                    .then(|| self.channels[0].corridors.as_deref().unwrap_or_default());
                (&mut self.visibility, channels)
            };
            let guided_refinement = grid_channels.is_some() && all_faces && cutoff.is_finite();
            let blocker_first = guided_refinement
                && self.obstacles.has_blocker_near(
                    start,
                    end,
                    (cutoff - lower_bound) / 2.0,
                    work,
                )?;
            let stages: &[usize] = if centerlines || !all_faces {
                &[0]
            } else if blocker_first {
                &[1, 0]
            } else if guided_refinement {
                &[0]
            } else {
                &[0, 1]
            };
            let mut blocker_grid_capped = false;
            for &index in stages {
                if blocker_first && index == 0 && !blocker_grid_capped {
                    break;
                }
                if index != 0
                    && !blocker_first
                    && cutoff.is_finite()
                    && (!compare_blockers
                        || !self.obstacles.has_blocker_near(
                            start,
                            end,
                            (cutoff - lower_bound) / 2.0,
                            work,
                        )?)
                {
                    break;
                }
                if views[0].corridors.is_none() {
                    views[0].corridors = Some(if let Some(channels) = grid_channels {
                        self.obstacles.with_grid_faces(channels, work)?
                    } else {
                        self.obstacles.corridors(seeds, work)?
                    });
                }
                if index != 0 && views[index].corridors.is_none() {
                    views[index].corridors = Some(self.obstacles.with_blocker_faces(
                        views[0].corridors.as_deref().unwrap_or_default(),
                        work,
                    )?);
                }
                let view = &mut views[index];
                let query = GridQuery {
                    bounds,
                    guarded: explicit.is_some(),
                    anchors: [start, end],
                    rays: &mut rays[..ray_count],
                    cap,
                };
                let terminals = match view.grid.build(
                    view.corridors.as_deref().unwrap_or_default(),
                    &self.obstacles,
                    query,
                    work,
                )? {
                    GridBuild::Ready(terminals) => terminals,
                    GridBuild::MissingTerminal => continue,
                    GridBuild::ExceedsCap if centerlines => {
                        // Subsequent guide faces only add vertices to these channels.
                        return quick.map(|path| path.emit(request)).transpose();
                    }
                    GridBuild::ExceedsCap if blocker_first && index == 1 => {
                        blocker_grid_capped = true;
                        continue;
                    }
                    // Adding blocker faces cannot remove vertices from this grid.
                    GridBuild::ExceedsCap => break,
                };
                let refining_grid = grid_channels.is_some() && (best.is_some() || quick_contested);
                let expansion_limit = if cutoff.is_finite() && (refining_grid || index != 0) {
                    // Try one local detour per terminal ray and departure direction when
                    // refining a valid route. A disconnected guide grid without a shortcut
                    // still gets the full bounded search over blocker faces.
                    4 * ray_count
                } else {
                    usize::MAX
                };
                let Some((path, cost)) = self.search.route(
                    (&view.grid, terminals),
                    request,
                    &goal,
                    &self.trails,
                    (cutoff, expansion_limit, refining_grid),
                    work,
                )?
                else {
                    continue;
                };
                if cost <= lower_bound {
                    return Ok(Some(path));
                }
                let check_blockers = index == 0 && all_faces;
                let overlaps =
                    (centerlines || check_blockers) && self.trails.overlaps_route(&path, work)?;
                if check_blockers {
                    // A span forced to the frame can still benefit from an interior blocker face.
                    let turns = path
                        .get(1..path.len().saturating_sub(1))
                        .unwrap_or_default();
                    compare_blockers = overlaps
                        || if may_use_frame {
                            work.visit(turns.len())?;
                            turns.iter().any(|point| {
                                bounds.x.contains(&point.x) || bounds.y.contains(&point.y)
                            })
                        } else {
                            false
                        };
                }
                if centerlines {
                    centerline_uncontested = !overlaps && !compare_blockers;
                }
                best = Some(path);
                cutoff = cost;
            }
            if centerlines && centerline_uncontested {
                break;
            }
        }
        match best {
            Some(path) => Ok(Some(path)),
            None => quick.map(|path| path.emit(request)).transpose(),
        }
    }

    fn offset_rays(
        &self,
        rays: &mut [OrthoSegment; 12],
        anchors: [Point; 2],
        bounds: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<usize> {
        let pitch = self.trails.spacing;
        let mut count = 4;
        if pitch == 0.0 || self.trails.is_empty() {
            return Ok(count);
        }
        // A narrow pair of terminal rays can otherwise leave the visibility graph
        // without a lane between the ports and the punched-out scope boundary.
        for (slot, at) in anchors.into_iter().enumerate() {
            for (axis, ray) in [
                (Axis::Horizontal, rays[2 * slot + 1]),
                (Axis::Vertical, rays[2 * slot]),
            ] {
                let (_, fixed) = project(axis, at);
                for offset in [(fixed - pitch).next_down(), (fixed + pitch).next_up()] {
                    if (ray.min..=ray.max).contains(&offset) {
                        let point = match axis {
                            Axis::Horizontal => Point { y: offset, ..at },
                            Axis::Vertical => Point { x: offset, ..at },
                        };
                        if let Some(ray) = self.obstacles.ray(axis, point, bounds, work)? {
                            rays[count] = ray;
                            count += 1;
                        }
                    }
                }
            }
        }
        Ok(count)
    }

    /// Records the orthogonal legs of one accepted edge. Call after stitching
    /// its spans to account for the whole edge together.
    pub(crate) fn record_route(
        &mut self,
        points: &[RoutePoint],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.trails.record(points, work)
    }

    /// Returns the inclusive cross-axis range through which the entire segment
    /// can slide without entering a halo. Unbounded sides are infinite if no
    /// drawing bounds constrain them. The caller also checks the adjoining legs.
    pub(crate) fn channel(
        &self,
        segment: OrthoSegment,
        bounds: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[f64; 2]>> {
        work.check()?;
        let motion = other_axis(segment.axis);
        let across = [segment.min, segment.max];
        let span = [f64::NEG_INFINITY, f64::INFINITY];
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
            self.obstacles
                .free_span(motion, segment.fixed, across, span, work)?
        };
        work.finish()?;
        Ok(result)
    }

    /// Checks a guarded corner or terminal footprint against the scope's obstacle halos.
    /// A terminal can pass through the halo of its own body.
    pub(crate) fn area_is_clear(
        &self,
        area: Bounds,
        frame: Bounds,
        terminal: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        work.visit(1)?;
        if !area.finite()
            || area.x[0] < frame.x[0]
            || area.x[1] > frame.x[1]
            || area.y[0] < frame.y[0]
            || area.y[1] > frame.y[1]
        {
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
