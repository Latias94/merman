use super::{
    BlockDiagramLayout, BlockDiagramRenderModel, BlockOrthogonalRoute, Clearance, EdgePlacement,
    EdgeStyle, FaceConstraints, LayoutLabel, LayoutPoint, NodeClearance,
    OperationLayoutWorkControl, Point, PortSearch, Rect, RequestSelector, Reservations, Result,
    RouteClearance, RoutePoint, RouteStyle, Side, SolvedRequest, Vec2, Wall, WallSearch,
    block_render_marked_edge_points_for_shapes, captions, contact_work, intersects, knot_point,
    marker_bounds, rect_bounds, route_paint, to_point,
};
use kurbo::{ParamCurve, PathSeg, Shape};
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use merman_render_core::route_paint::ObstacleOwner;
use merman_render_core::svg_edge_parity::curve::curve_basis_bez_path;
use std::ops::ControlFlow;

#[derive(Clone, Copy, Default)]
pub(super) struct GridEdge {
    pub(super) blocked: bool,
    pub(super) markers: [Option<Wall>; 2],
    pub(super) caption: Option<Wall>,
}

impl GridEdge {
    /// Returns fallback walls for an unobstructed grid edge that may reserve space or evict
    /// conflicting orthogonal routes.
    pub(super) fn safe_walls(&self) -> impl Iterator<Item = Wall> {
        (!self.blocked)
            .then(|| self.markers.into_iter().chain([self.caption]).flatten())
            .into_iter()
            .flatten()
    }

    pub(super) fn safe_markers(&self) -> [Option<Wall>; 2] {
        if self.blocked {
            [None; 2]
        } else {
            self.markers
        }
    }

    /// Returns marker walls for a fallback that can still reach the painter.
    pub(super) fn rendered_markers(&self) -> [Option<Wall>; 2] {
        self.markers
    }
}

/// On-demand cache for grid fallback routes and blockage checks.
///
/// Reuses the shared `fixed_index` BVH (filtering to fixed `Node` and `GroupTitle` walls)
/// so diagrams that route all edges orthogonally incur zero duplicate BVH builds and zero
/// unnecessary curved fallback path builds.
pub(super) struct LazyGridEdges<'a> {
    model: &'a BlockDiagramRenderModel,
    layout: &'a BlockDiagramLayout,
    fixed: &'a Bvh<Wall>,
    style: Option<EdgeStyle>,
    clearance: RouteClearance,
    placements: Vec<Option<EdgePlacement>>,
    initial_captions: Vec<bool>,
    cache: Vec<Option<GridEdge>>,
}

impl<'a> LazyGridEdges<'a> {
    #[expect(
        clippy::too_many_arguments,
        reason = "Borrows the shared block layout inputs and fixed BVH for lazy fallback queries."
    )]
    pub(super) fn new(
        model: &'a BlockDiagramRenderModel,
        layout: &'a BlockDiagramLayout,
        placements: &[EdgePlacement],
        placed_loops: &[bool],
        fixed: &'a Bvh<Wall>,
        captions: &[Option<LayoutLabel>],
        (style, clearance): (Option<EdgeStyle>, RouteClearance),
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        work.charge_adapter(work.checked_add(model.edges.len(), placements.len())?)?;
        let mut by_occurrence = work.try_filled(model.edges.len(), None)?;
        for &placement in placements {
            if !placed_loops[placement.occurrence] {
                by_occurrence[placement.occurrence] = Some(placement);
            }
        }
        let mut initial_captions = work.try_vec_with_capacity(captions.len())?;
        initial_captions.extend(captions.iter().map(Option::is_some));
        let cache = work.try_filled(model.edges.len(), None)?;
        Ok(Self {
            model,
            layout,
            fixed,
            style,
            clearance,
            placements: by_occurrence,
            initial_captions,
            cache,
        })
    }

    pub(super) fn has_placement(&self, occurrence: usize) -> bool {
        self.placements.get(occurrence).is_some_and(Option::is_some)
    }

    pub(super) fn is_blocked(
        &mut self,
        occurrence: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        Ok(self.get(occurrence, work)?.blocked)
    }

    pub(super) fn get(
        &mut self,
        occurrence: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<GridEdge> {
        if let Some(cached) = self.cache[occurrence] {
            return Ok(cached);
        }
        let computed = self.compute(occurrence, work)?;
        self.cache[occurrence] = Some(computed);
        Ok(computed)
    }

    /// Inspect one edge's grid fallback with the same terminal insets as the painter.
    fn compute(
        &mut self,
        occurrence: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<GridEdge> {
        let Some(placement) = self.placements[occurrence] else {
            return Ok(GridEdge::default());
        };
        let EdgePlacement { index, bodies, .. } = placement;
        let edge = &self.model.edges[occurrence];
        let markers = placement.markers(edge);
        let mut grid = GridEdge::default();
        if placement.enclosure().is_some() {
            // The compatibility path addresses the ancestor's outer face.
            // Its terminals cannot reserve ink for an interior route.
            grid.blocked = true;
            return Ok(grid);
        }
        let edge_layout = &self.layout.edges[index];
        work.charge_adapter(edge_layout.points.len())?;
        let shapes = bodies.map(|body| &self.layout.shape_geometries[body as usize]);
        for shape in shapes {
            work.charge_adapter(contact_work(shape))?;
        }
        let fallback_points = block_render_marked_edge_points_for_shapes(
            edge,
            edge_layout,
            Some(shapes),
            self.style,
            placement.marker_theme,
        );
        let points = fallback_points.rendered_points;
        work.charge_adapter(points.len())?;
        if fallback_points
            .suppressed_markers
            .into_iter()
            .any(|suppressed| suppressed)
            || !points.first().is_some_and(|first| {
                points
                    .iter()
                    .skip(1)
                    .any(|point| point.x != first.x || point.y != first.y)
            })
            || points
                .iter()
                .any(|point| !point.x.is_finite() || !point.y.is_finite())
        {
            grid.blocked = true;
            return Ok(grid);
        }
        if matches!(self.style, None | Some(EdgeStyle::Curved)) {
            if is_collinear_monotone(&points) {
                if let (Some(first), Some(last)) = (points.first(), points.last())
                    && points.len() >= 2
                    && Footprint::Shaft(to_point(first), to_point(last)).blocked_by(
                        self.fixed,
                        placement,
                        self.clearance,
                        work,
                    )?
                {
                    grid.blocked = true;
                }
            } else {
                work.charge_adapter(points.len())?;
                let path = curve_basis_bez_path(&points);
                for segment in path.segments() {
                    if Footprint::Curve(segment).blocked_by(
                        self.fixed,
                        placement,
                        self.clearance,
                        work,
                    )? {
                        grid.blocked = true;
                        break;
                    }
                }
            }
        } else {
            for leg in points.windows(2) {
                if Footprint::Shaft(to_point(&leg[0]), to_point(&leg[1])).blocked_by(
                    self.fixed,
                    placement,
                    self.clearance,
                    work,
                )? {
                    grid.blocked = true;
                    break;
                }
            }
        }
        if grid.blocked && !placement.is_loop() {
            // Reserve the markers only after routing this shaft around the wall.
            return Ok(grid);
        }
        for (slot, (marker, body)) in markers.into_iter().zip(bodies).enumerate() {
            let Some(marker) = marker.filter(|_| !fallback_points.suppressed_markers[slot]) else {
                continue;
            };
            work.charge_adapter(points.len())?;
            let terminal = if slot == 0 {
                marker_tangent(points.iter().map(to_point))
            } else {
                marker_tangent(points.iter().rev().map(to_point))
            };
            if let Some((first, outward)) = terminal {
                let rect = marker_bounds(marker, first, outward);
                if rect.is_finite() {
                    if !grid.blocked
                        && Footprint::Marker(rect).blocked_by(
                            self.fixed,
                            placement,
                            self.clearance,
                            work,
                        )?
                    {
                        grid.blocked = true;
                    }
                    // The grid path can approach diagonally, so it has no orthogonal face.
                    let contact = first - outward * marker.routing.trim;
                    grid.markers[slot] = Some(Wall::marker(
                        rect,
                        occurrence,
                        body,
                        RoutePoint::new(contact.x, contact.y, Side::Top.axis()),
                    ));
                }
            }
        }
        if self.initial_captions[occurrence] {
            grid.caption = edge_layout
                .label
                .as_ref()
                .map(|label| Wall::label(label, occurrence));
        }
        Ok(grid)
    }

    /// Re-seat both ends after a blocked grid fallback has exhausted the normal routing passes.
    pub(super) fn detour(
        &self,
        selector: &RequestSelector<'_>,
        placement: EdgePlacement,
        walls: &[Wall],
        solved: &mut [Option<SolvedRequest>],
        (style, scratch, recorded): (
            RouteStyle,
            &mut route_paint::RoutePaintScratch,
            Option<&mut Vec<PathSeg>>,
        ),
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<BlockOrthogonalRoute>> {
        let clearance = selector.clearance;
        let occurrence = placement.occurrence;
        let mut reserved = Reservations::default();
        work.charge_adapter(solved.len())?;
        for route in solved.iter().flatten() {
            reserved.reserve(&route.request, clearance.margin, work)?;
        }
        work.charge_adapter(walls.len())?;
        let mut detour_walls = work.try_vec_with_capacity(walls.len())?;
        detour_walls.extend(walls.iter().copied().filter(
            |wall| !matches!(wall.owner, ObstacleOwner::Marker(edge, _) if edge == occurrence),
        ));
        let walls = detour_walls.as_slice();
        let index = WallSearch::build(walls, work)?;
        let search = WallSearch::with_index(walls, &index);
        let mut obstacles = work.try_vec_with_capacity(walls.len())?;
        obstacles.extend(walls.iter().map(|wall| (wall.rect, wall.owner)));
        let obstacles = Clearance::new_with_control(obstacles, work)
            .map_err(|error| work.map_shoal_error(error))?;
        let guard = clearance.paint_guard(&obstacles, placement)?;

        let [a, b] = placement
            .bodies
            .map(|body| selector.bounds[body as usize].center());
        let delta = b - a;
        // A same-side pair can use an exterior corridor even when a facing
        // runway fits in the gap but has no room left for a turn.
        let sides = if delta.x.abs() >= delta.y.abs() {
            [Side::Top, Side::Bottom, Side::Left, Side::Right]
        } else {
            [Side::Left, Side::Right, Side::Top, Side::Bottom]
        };
        let same_side = sides.into_iter().map(|side| [side; 2]);
        let mixed = sides.into_iter().flat_map(|start| {
            sides
                .into_iter()
                .filter(move |&end| start != end)
                .map(move |end| [start, end])
        });
        let mut segments = Vec::new();
        for pair in same_side.chain(mixed) {
            let constraints = FaceConstraints {
                forbidden: pair.map(|side| !(1 << side as u8)),
                ..FaceConstraints::default()
            };
            let Some(request) = selector.choose(
                placement,
                None,
                search,
                PortSearch::Repair(&reserved),
                constraints,
                work,
            )?
            else {
                continue;
            };
            let preference = NodeClearance::bypass(selector.policy.prefers_row_ports());
            if !captions::try_reroute(selector, request, walls, (style, preference), solved, work)?
            {
                continue;
            }
            let route = solved[occurrence]
                .as_ref()
                .expect("detour accepted by routing");
            let mut markers_clear = true;
            for rect in route
                .request
                .ends
                .iter()
                .filter_map(super::Terminal::marker_bounds)
            {
                if Footprint::Marker(rect).blocked_by(self.fixed, placement, clearance, work)? {
                    markers_clear = false;
                    break;
                }
            }
            if !markers_clear {
                solved[occurrence] = None;
                continue;
            }
            let linear = matches!(style, RouteStyle::Rounded(_)).then_some(RouteStyle::Linear);
            for style in std::iter::once(style).chain(linear) {
                segments.clear();
                if let Some(paint) =
                    route.paint(style, Some(guard), scratch, Some(&mut segments), work)?
                {
                    let mut clear = true;
                    for &segment in &segments {
                        if Footprint::Curve(segment)
                            .blocked_by(self.fixed, placement, clearance, work)?
                        {
                            clear = false;
                            break;
                        }
                    }
                    if clear {
                        if let Some(recorded) = recorded {
                            *recorded = segments;
                        }
                        return Ok(Some(paint));
                    }
                }
            }
            solved[occurrence] = None;
        }
        Ok(None)
    }
}

fn is_collinear_monotone(points: &[LayoutPoint]) -> bool {
    match points {
        [] | [_] | [_, _] => true,
        [a, b, c] => {
            let ab = Vec2::new(b.x - a.x, b.y - a.y);
            let bc = Vec2::new(c.x - b.x, c.y - b.y);
            let scale = ab.hypot() * bc.hypot();
            scale.is_finite() && ab.cross(bc).abs() <= 1e-9 * scale && ab.dot(bc) >= 0.0
        }
        _ => false,
    }
}

fn marker_tangent(mut points: impl Iterator<Item = Point>) -> Option<(Point, kurbo::Vec2)> {
    let first = points.next()?;
    // SVG takes the tangent of the first nonzero segment at a repeated endpoint.
    let next = points.find(|&point| point != first)?;
    let delta = next - first;
    let distance = delta.hypot();
    (distance.is_finite() && distance > 0.0).then(|| (first, delta / distance))
}

#[cfg(test)]
#[test]
fn fallback_markers_use_the_first_nonzero_tangent_at_each_end() {
    let start = Point::new(20.0, 4.0);
    let end = Point::new(25.0, 4.0);
    let points = [start, start, end, end];
    let direction = kurbo::Vec2::new(1.0, 0.0);
    assert_eq!(marker_tangent(points.into_iter()), Some((start, direction)));
    assert_eq!(
        marker_tangent(points.into_iter().rev()),
        Some((end, -direction))
    );
}

#[cfg(test)]
#[test]
fn block_marker_only_grid_collision_requires_detour() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use merman_render_core::text::DeterministicTextMeasurer;
    use std::sync::Arc;

    let presentation = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig: {block: {padding: 48}}\n---\nblock\ncolumns 1\nA\nB\nA --> B\n",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = presentation.model() else {
        panic!("expected a Block diagram");
    };
    let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let (layout, _, typography) = crate::block::prepare_block_layout(
        model,
        &presentation.metadata().effective_config,
        None,
        &DeterministicTextMeasurer::default(),
        &meter,
    )
    .unwrap();
    let placement = EdgePlacement {
        occurrence: 0,
        index: 0,
        bodies: [0, 1],
        enclosing_slot: None,
        shared_enclosure: None,
        exterior_composites: [None; 2],
        marker_theme: typography.edge_marker_theme(),
        stroke_width: 1.0,
    };
    let mut work = OperationLayoutWorkControl::new(meter);
    let clearance = RouteClearance::new(0.0, false);
    let inspect = |walls, work: &mut OperationLayoutWorkControl| {
        let fixed = WallSearch::build(walls, work).unwrap();
        LazyGridEdges::new(
            model,
            &layout,
            &[placement],
            &[false],
            &fixed,
            &[None],
            (None, clearance),
            work,
        )
        .unwrap()
        .get(0, work)
        .unwrap()
    };
    let clear = inspect(&[], &mut work);
    assert!(!clear.blocked);
    let marker = clear.markers[1].unwrap().rect;
    let contact = marker.center();
    let obstacle = Rect::new(marker.x0, contact.y - 0.1, marker.x0 + 0.1, contact.y + 0.1);
    let grid = inspect(
        &[Wall {
            rect: obstacle,
            owner: ObstacleOwner::GroupTitle(2),
        }],
        &mut work,
    );
    assert!(grid.markers[1].is_some(), "the shaft must remain clear");
    assert!(grid.blocked);
}

#[cfg(test)]
#[test]
fn block_detour_reuses_own_marker_ports_and_checks_both_marker_footprints() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use merman_render_core::text::DeterministicTextMeasurer;
    use std::sync::Arc;

    let presentation = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig: {block: {padding: 48}}\n---\nblock\ncolumns 1\nA\nB\nA <--> B\n",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = presentation.model() else {
        panic!("expected a Block diagram");
    };
    let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let (layout, _, typography) = crate::block::prepare_block_layout(
        model,
        &presentation.metadata().effective_config,
        None,
        &DeterministicTextMeasurer::default(),
        &meter,
    )
    .unwrap();
    let bounds: Vec<_> = layout
        .shape_geometries
        .iter()
        .map(super::shape_box)
        .collect();
    let group_title_wall = vec![None; bounds.len()];
    let clearance = RouteClearance::new(0.0, false);
    let selector = RequestSelector {
        model,
        layout: &layout,
        bounds: &bounds,
        frames: &bounds,
        group_title_wall: &group_title_wall,
        clearance,
        policy: typography.layout_policy(),
    };
    let placement = EdgePlacement {
        occurrence: 0,
        index: 0,
        bodies: [0, 1],
        enclosing_slot: None,
        shared_enclosure: None,
        exterior_composites: [None; 2],
        marker_theme: typography.edge_marker_theme(),
        stroke_width: 1.0,
    };
    let reroute = |fixed_walls: &[Wall], search_walls: &[Wall]| {
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let fixed = WallSearch::build(fixed_walls, &mut work).unwrap();
        let grid = LazyGridEdges::new(
            model,
            &layout,
            &[placement],
            &[false],
            &fixed,
            &[None],
            (None, clearance),
            &mut work,
        )
        .unwrap();
        let mut solved = [None];
        let mut shaft = Vec::new();
        grid.detour(
            &selector,
            placement,
            search_walls,
            &mut solved,
            (
                RouteStyle::Linear,
                &mut Default::default(),
                Some(&mut shaft),
            ),
            &mut work,
        )
        .unwrap()
        .expect("detour fits");
        let request = &solved[0].as_ref().unwrap().request;
        (request.marker_walls().map(Option::unwrap), shaft)
    };

    let (markers, shaft) = reroute(&[], &[]);
    let (reused, _) = reroute(&[], &markers);
    for (original, reused) in markers.iter().zip(reused) {
        assert_eq!(original.owner, reused.owner);
        assert_eq!(original.rect, reused.rect);
    }
    for marker in markers {
        let title =
            Rect::from_center_size((marker.rect.center().x, marker.rect.y0 + 0.5), (0.5, 0.5));
        assert!(Footprint::Marker(marker.rect).enters(title));
        assert!(
            shaft
                .iter()
                .all(|&leg| !Footprint::Curve(leg).enters(title.inflate(0.5, 0.5)))
        );
        let (detour, _) = reroute(
            &[Wall {
                rect: title,
                owner: ObstacleOwner::GroupTitle(2),
            }],
            &markers,
        );
        assert!(
            detour
                .iter()
                .all(|marker| !Footprint::Marker(marker.rect).enters(title))
        );
    }
}

enum Footprint {
    Shaft(Point, Point),
    Curve(PathSeg),
    Marker(Rect),
}

impl Footprint {
    fn bounds(&self) -> Rect {
        match *self {
            Self::Shaft(a, b) => Rect::from_points(a, b),
            Self::Curve(segment) => segment.bounding_box(),
            Self::Marker(rect) => rect,
        }
    }

    fn enters(&self, rect: Rect) -> bool {
        if !intersects(self.bounds(), rect) {
            return false;
        }
        let (a, b) = match *self {
            Self::Shaft(a, b) => (a, b),
            Self::Curve(PathSeg::Line(line)) => (line.p0, line.p1),
            Self::Curve(segment) => {
                let inside = |point: Point| {
                    rect.x0 < point.x && point.x < rect.x1 && rect.y0 < point.y && point.y < rect.y1
                };
                return inside(segment.start())
                    || inside(segment.end())
                    || kurbo::segments(rect.path_elements(0.0)).any(|side| {
                        let PathSeg::Line(line) = side else {
                            unreachable!()
                        };
                        !segment.intersect_line(line).is_empty()
                    });
            }
            Self::Marker(_) => return true,
        };
        if a.x == b.x || a.y == b.y {
            return true;
        }
        // Orthogonal spans may use a direct diagonal in polyline mode.
        let [x0, x1] = [rect.x0, rect.x1].map(|x| (x - a.x) / (b.x - a.x));
        let [y0, y1] = [rect.y0, rect.y1].map(|y| (y - a.y) / (b.y - a.y));
        x0.min(x1).max(y0.min(y1)).max(0.0) < x0.max(x1).min(y0.max(y1)).min(1.0)
    }

    fn blocked_by(
        &self,
        walls: &Bvh<Wall>,
        placement: EdgePlacement,
        clearance: RouteClearance,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let bounds = self.bounds();
        let stroke = match self {
            Self::Marker(_) => 0.0,
            _ => placement.stroke_width / 2.0,
        };
        let outset = clearance.node_outset(stroke);
        let search_bounds = bounds.inflate(outset, outset);
        work.charge_adapter(1)?;
        let result = walls.visit(|entry| -> Result<ControlFlow<(), bool>> {
            work.charge_adapter(1)?;
            match entry {
                BvhEntry::Node(Bounds {
                    x: [x0, x1],
                    y: [y0, y1],
                }) => Ok(ControlFlow::Continue(intersects(
                    search_bounds,
                    Rect::new(x0, y0, x1, y1),
                ))),
                BvhEntry::Item(wall) => {
                    let pad = match wall.owner {
                        ObstacleOwner::Node(node) if !placement.bodies.contains(&node) => outset,
                        ObstacleOwner::GroupTitle(node) if !placement.bodies.contains(&node) => {
                            clearance.margin
                        }
                        _ => return Ok(ControlFlow::Continue(true)),
                    };
                    if self.enters(wall.rect.inflate(pad, pad)) {
                        Ok(ControlFlow::Break(()))
                    } else {
                        Ok(ControlFlow::Continue(true))
                    }
                }
            }
        })?;
        Ok(result.is_break())
    }
}

pub(super) trait GridEdgeSource {
    fn has_placement(&self, occurrence: usize) -> bool;
    fn get(&mut self, occurrence: usize, work: &mut OperationLayoutWorkControl)
    -> Result<GridEdge>;
}

impl GridEdgeSource for LazyGridEdges<'_> {
    fn has_placement(&self, occurrence: usize) -> bool {
        LazyGridEdges::has_placement(self, occurrence)
    }

    fn get(
        &mut self,
        occurrence: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<GridEdge> {
        LazyGridEdges::get(self, occurrence, work)
    }
}

impl<T: GridEdgeSource + ?Sized> GridEdgeSource for &mut T {
    fn has_placement(&self, occurrence: usize) -> bool {
        (**self).has_placement(occurrence)
    }

    fn get(
        &mut self,
        occurrence: usize,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<GridEdge> {
        (**self).get(occurrence, work)
    }
}

#[cfg(test)]
impl GridEdgeSource for &[GridEdge] {
    fn has_placement(&self, occurrence: usize) -> bool {
        occurrence < self.len()
    }

    fn get(
        &mut self,
        occurrence: usize,
        _work: &mut OperationLayoutWorkControl,
    ) -> Result<GridEdge> {
        Ok(self[occurrence])
    }
}

#[cfg(test)]
impl<const N: usize> GridEdgeSource for &[GridEdge; N] {
    fn has_placement(&self, occurrence: usize) -> bool {
        occurrence < N
    }

    fn get(
        &mut self,
        occurrence: usize,
        _work: &mut OperationLayoutWorkControl,
    ) -> Result<GridEdge> {
        Ok(self[occurrence])
    }
}

/// A safe grid fallback restores its markers and any displaced caption. Remove
/// solved paths that intersect the restored ink, then examine their grid ink too.
/// Each edge can fall back once, and BVH construction and visits share the layout budget.
pub(super) fn restore(
    solved: &mut [Option<SolvedRequest>],
    mut fallback: impl GridEdgeSource,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(solved.len())?;
    if solved
        .iter()
        .enumerate()
        .all(|(edge, route)| route.is_some() || !fallback.has_placement(edge))
    {
        return Ok(());
    }
    let mut pending = work.try_vec_with_capacity(solved.len())?;
    for (edge, route) in solved.iter().enumerate() {
        if route.is_none()
            && fallback.has_placement(edge)
            && fallback.get(edge, work)?.safe_walls().next().is_some()
        {
            pending.push(edge);
        }
    }
    if pending.is_empty() {
        return Ok(());
    }
    let mut footprints = Vec::new();
    for route in solved.iter().flatten() {
        let count = work.checked_add(route.points.len(), 2)?;
        work.charge_adapter(count)?;
        work.try_reserve_vec(&mut footprints, count)?;
        let edge = route.request.placement.occurrence;
        footprints.extend(route.points.windows(2).map(|pair| {
            (
                edge,
                Footprint::Shaft(knot_point(pair[0]), knot_point(pair[1])),
            )
        }));
        footprints.extend(
            route
                .request
                .marker_walls()
                .into_iter()
                .flatten()
                .map(|wall| (edge, Footprint::Marker(wall.rect))),
        );
    }
    let footprints =
        Bvh::build_controlled(footprints, |(_, item)| rect_bounds(item.bounds()), work)
            .map_err(|error| work.map_shoal_error(error))?;
    while let Some(edge) = pending.pop() {
        let grid = fallback.get(edge, work)?;
        for wall in grid.safe_walls() {
            work.charge_adapter(1)?;
            let halo = wall.rect.inflate(margin, margin);
            let _ = footprints.visit(|entry| -> Result<ControlFlow<(), bool>> {
                work.charge_adapter(1)?;
                match entry {
                    BvhEntry::Node(Bounds {
                        x: [x0, x1],
                        y: [y0, y1],
                    }) => Ok(ControlFlow::Continue(intersects(
                        Rect::new(x0, y0, x1, y1),
                        halo,
                    ))),
                    BvhEntry::Item((edge, footprint)) => {
                        if solved[*edge].is_some()
                            && footprint.enters(halo)
                            && fallback.has_placement(*edge)
                            && !fallback.get(*edge, work)?.blocked
                        {
                            work.try_reserve_vec(&mut pending, 1)?;
                            pending.push(*edge);
                            solved[*edge] = None;
                        }
                        Ok(ControlFlow::Continue(true))
                    }
                }
            })?;
        }
    }
    Ok(())
}
