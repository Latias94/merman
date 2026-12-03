//! Route edges over the grid's placed shapes in drawing coordinates.

use super::edge_geometry::BlockOrthogonalRoute;
use super::{
    BlockRectangleKind, BlockShapeBoundary, BlockShapeGeometry, BlockTypographyThemePlan,
    block_label_is_effectively_empty, decode_block_label_html, resolve_block_node_sources,
};
use crate::Result;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{BlockDiagramLayout, LayoutLabel, LayoutPoint};
use crate::resources::OperationWorkMeter;
use kurbo::{PathSeg, Point, Rect, Vec2};
use merman_layout_shoal::geom::Bounds;
use merman_layout_shoal::{Axis, Rect as Obstacle, RoutePoint, Side, Spacing};
use merman_model::families::block::{BlockDiagramRenderModel, BlockEdge, BlockEdgeThickness};
use merman_render_core::graph_layout::{Endpoint, Marker};
use merman_render_core::number_format::canonicalize_number;
use merman_render_core::route_paint::{
    self, Clearance, EdgeClearance, ObstacleOwner, RouteStyle, TerminalContact,
};
#[cfg(test)]
use merman_render_core::svg_edge_parity::markers::BaseEdgeMarkerKind;
use merman_render_structured::block::{
    BlockEdgeMarkerGeometry, BlockEdgeMarkerTheme, BlockLayoutPolicy, BlockLoopFootprint,
    BlockLoopPorts, SHOAL_CAPTION_OUTSET, block_render_marked_edge_points_for_shapes,
};
use merman_theme_contract::v2::EdgeStyle;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::sync::Arc;

mod captions;
mod containment;
mod facing;
mod fallback;
mod loops;
mod obstacles;
mod occupancy;
mod paint;
mod ports;
mod requests;
mod routing;
mod scene;
mod separation;
mod terminals;

#[cfg(test)]
mod tests;

#[cfg(test)]
use obstacles::span_obstacles;
use occupancy::{Candidate, RouteOccupancy};
use paint::SolvedRequest;
use ports::{Reservations, spread_face_terminals};
#[cfg(test)]
use ports::{face_contacts, retry_contacts};
use requests::{
    FaceConstraints, LabelPass, PortSearch, Request, RequestSelector, clear_pair,
    label_clears_markers,
};
use routing::{NodeClearance, RouteClearance, solve_requests};
use scene::{Wall, WallSearch, fixed_walls};
use terminals::{Anchor, Terminal, marker_bounds, runway};

const CORNER_RADIUS: f64 = 10.0;
const SIDES: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];

#[derive(Clone, Copy)]
struct EdgePlacement {
    occurrence: usize,
    index: usize,
    bodies: [u32; 2],
    enclosing_slot: Option<usize>,
    shared_enclosure: Option<u32>,
    exterior_composites: [Option<u32>; 2],
    marker_theme: BlockEdgeMarkerTheme,
    stroke_width: f64,
}

fn edge_stroke_width(edge: &BlockEdge, typography: &BlockTypographyThemePlan) -> f64 {
    let width = match typography.native() {
        Some(style) => canonicalize_number(match edge.thickness {
            BlockEdgeThickness::Normal => style.form.connector_width,
            BlockEdgeThickness::Thick => style.form.connector_width * 2.0,
        }),
        None if edge.thickness == BlockEdgeThickness::Thick => 3.5,
        None => typography
            .css_binding()
            .edge_stroke_width_px
            .map(f64::abs)
            .unwrap_or(1.0),
    };
    if width.is_finite() {
        width.max(0.0)
    } else {
        0.0
    }
}

impl EdgePlacement {
    fn is_loop(self) -> bool {
        self.bodies[0] == self.bodies[1]
    }

    fn enclosure(self) -> Option<u32> {
        self.enclosing_slot.map(|slot| self.bodies[slot])
    }

    fn markers(self, edge: &BlockEdge) -> [Option<BlockEdgeMarkerGeometry>; 2] {
        [true, false].map(|start| BlockEdgeMarkerGeometry::for_edge(edge, start, self.marker_theme))
    }

    fn marker_count(self, model: &BlockDiagramRenderModel) -> usize {
        self.markers(&model.edges[self.occurrence])
            .iter()
            .flatten()
            .count()
    }

    fn exterior_walls(self, bounds: &[Rect]) -> [Option<Wall>; 2] {
        self.exterior_composites.map(|body| {
            body.map(|body| Wall {
                rect: bounds[body as usize],
                owner: ObstacleOwner::Node(body),
            })
        })
    }
}

#[cfg(test)]
fn edge_marker_geometry(edge: &BlockEdge, start: bool) -> Option<BlockEdgeMarkerGeometry> {
    BlockEdgeMarkerGeometry::for_edge(edge, start, BlockEdgeMarkerTheme::CLASSIC)
}

fn normal(side: Side) -> Vec2 {
    match side {
        Side::Top => Vec2::new(0.0, -1.0),
        Side::Right => Vec2::new(1.0, 0.0),
        Side::Bottom => Vec2::new(0.0, 1.0),
        Side::Left => Vec2::new(-1.0, 0.0),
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

fn shape_box(shape: &BlockShapeGeometry) -> Rect {
    let (x0, y0, x1, y1) = shape.rendered_extents();
    Rect::new(x0, y0, x1, y1)
}

fn is_composite(shape: &BlockShapeGeometry) -> bool {
    matches!(
        shape.boundary,
        BlockShapeBoundary::Rectangle {
            kind: BlockRectangleKind::Composite,
            ..
        }
    )
}

fn across_coordinate(point: Point, side: Side) -> f64 {
    match side {
        Side::Top | Side::Bottom => point.x,
        Side::Left | Side::Right => point.y,
    }
}

fn face_span(bounds: Rect, side: Side) -> [f64; 2] {
    match side {
        Side::Top | Side::Bottom => [bounds.x0, bounds.x1],
        Side::Left | Side::Right => [bounds.y0, bounds.y1],
    }
}

fn contact_work(shape: &BlockShapeGeometry) -> usize {
    match &shape.boundary {
        BlockShapeBoundary::Polygon { points, .. } => points.len().max(1),
        _ => 1,
    }
}

fn minimum_pitch(margin: f64) -> f64 {
    Spacing::default().min_port_pitch.max(2.0 * margin)
}

fn parallel_spacing(margin: f64) -> f64 {
    Spacing::default().edge.max(margin + 6.0)
}

fn rect_bounds(rect: Rect) -> Bounds {
    Bounds {
        x: [rect.x0, rect.x1],
        y: [rect.y0, rect.y1],
    }
}

fn label_box(label: &LayoutLabel) -> Rect {
    Rect::from_center_size((label.x, label.y), (label.width, label.height))
}

fn knot_point(p: RoutePoint) -> Point {
    Point::new(p.x, p.y)
}
fn to_point(p: &LayoutPoint) -> Point {
    Point::new(p.x, p.y)
}
fn layout_point(point: Point) -> LayoutPoint {
    LayoutPoint {
        x: point.x,
        y: point.y,
    }
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

#[cfg(test)]
fn prepare(
    model: &BlockDiagramRenderModel,
    layout: &mut BlockDiagramLayout,
    typography: &BlockTypographyThemePlan,
    meter: &Arc<OperationWorkMeter>,
) -> Result<Vec<Option<BlockOrthogonalRoute>>> {
    prepare_with_shafts(model, layout, typography, meter, None)
}

type EdgeLayoutUpdate = (usize, Option<Vec<LayoutPoint>>, Option<LayoutLabel>);

pub(super) fn prepare_with_shafts(
    model: &BlockDiagramRenderModel,
    layout: &mut BlockDiagramLayout,
    typography: &BlockTypographyThemePlan,
    meter: &Arc<OperationWorkMeter>,
    recorded: Option<&mut Vec<Vec<PathSeg>>>,
) -> Result<Vec<Option<BlockOrthogonalRoute>>> {
    if layout.edges.is_empty() || layout.nodes.len() != layout.shape_geometries.len() {
        return Ok(Vec::new());
    }
    let mut shafts = Vec::new();
    let (routes, updates) = OperationLayoutWorkControl::scope(Arc::clone(meter), |work| {
        prepare_with_shafts_in_scope(
            model,
            layout,
            typography,
            recorded.is_some().then_some(&mut shafts),
            work,
        )
    })?;
    if let Some(recorded) = recorded {
        *recorded = shafts;
    }
    for (index, points, caption) in updates {
        let edge = &mut layout.edges[index];
        if let Some(points) = points {
            edge.points = points;
        }
        if let Some(caption) = caption {
            edge.label = Some(caption);
        }
    }
    Ok(routes)
}

fn prepare_with_shafts_in_scope(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    typography: &BlockTypographyThemePlan,
    mut recorded: Option<&mut Vec<Vec<PathSeg>>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(Vec<Option<BlockOrthogonalRoute>>, Vec<EdgeLayoutUpdate>)> {
    work.charge_adapter(work.checked_add(layout.nodes.len(), layout.edges.len())?)?;
    let source_records = work.with_direct_meter(|meter| {
        resolve_block_node_sources(model, &layout.node_records, meter)
    })?;
    work.charge_adapter(model.blocks_flat.len())?;
    let mut record_bodies = work.try_filled(model.blocks_flat.len(), None)?;
    for (ordinal, &record) in layout.node_records.iter().enumerate() {
        let index = u32::try_from(ordinal).map_err(|_| work.record_arithmetic_overflow())?;
        record_bodies[record] = Some(index);
    }
    work.charge_adapter(model.edges.len())?;
    let marker_theme = typography.edge_marker_theme();
    let mut placements = work.try_vec_with_capacity(model.edges.len())?;
    placements.extend(layout.edge_occurrences.iter().enumerate().filter_map(
        |(index, &occurrence)| {
            let edge = &model.edges[occurrence];
            let nodes = [
                record_bodies[*source_records.get(edge.start.as_str())?]?,
                record_bodies[*source_records.get(edge.end.as_str())?]?,
            ];
            Some(EdgePlacement {
                occurrence,
                index,
                bodies: nodes,
                enclosing_slot: None,
                shared_enclosure: None,
                exterior_composites: [None; 2],
                marker_theme,
                stroke_width: edge_stroke_width(edge, typography),
            })
        },
    ));
    let is_composite_body = |body: u32| is_composite(&layout.shape_geometries[body as usize]);
    if layout.shape_geometries.iter().any(is_composite) {
        let ancestry = containment::ancestry(model, &record_bodies, layout.nodes.len(), work)?;
        work.charge_adapter(placements.len())?;
        for placement in &mut placements {
            placement.enclosing_slot = ancestry
                .enclosing_slot(placement.bodies)
                .filter(|&slot| is_composite_body(placement.bodies[slot]));
            if placement.enclosing_slot.is_none() {
                placement.shared_enclosure =
                    ancestry.shared_enclosure(placement.bodies, is_composite_body, work)?;
                if !placement.is_loop() {
                    placement.exterior_composites = placement
                        .bodies
                        .map(|body| is_composite_body(body).then_some(body));
                    placement.exterior_composites.sort_unstable();
                }
            }
        }
    }
    let edge_style = typography.native().map(|style| style.form.edge_style);
    let route_style = match edge_style {
        None | Some(EdgeStyle::Curved) => RouteStyle::Rounded(CORNER_RADIUS),
        Some(style) => RouteStyle::from_theme(style),
    };
    let mut bounds = work.try_vec_with_capacity(layout.shape_geometries.len())?;
    for (shape, &record) in layout.shape_geometries.iter().zip(&layout.node_records) {
        work.charge_adapter(contact_work(shape))?;
        let mut rect = shape_box(shape);
        if !is_composite(shape) {
            let source = &model.blocks_flat[record];
            work.charge_adapter(source.styles.len().saturating_add(source.classes.len()))?;
            let outset = typography
                .authored_node_stroke_width(source)
                .unwrap_or_default()
                / 2.0;
            if outset > 0.0 {
                rect = rect.inflate(outset, outset);
            }
        }
        bounds.push(rect);
    }
    let Some(mut walls) = fixed_walls(model, layout, &bounds, typography, work)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut group_title_wall = work.try_filled(layout.nodes.len(), None)?;
    for wall in &walls {
        if let ObstacleOwner::GroupTitle(node) = wall.owner {
            group_title_wall[node as usize] = Some(wall.rect);
        }
    }
    let stroke_width = typography
        .css_binding()
        .edge_stroke_width_px
        .unwrap_or(2.0)
        .max(0.0);
    let edge_sep = 2.0 * stroke_width.max(SHOAL_CAPTION_OUTSET);
    if !edge_sep.is_finite() {
        return Ok((Vec::new(), Vec::new()));
    }
    let margin = edge_sep / 2.0;
    let policy = typography.layout_policy();
    // Keep the compatibility search's existing corridors. Native spans can
    // reserve the shaft stroke on top of the shared node clearance.
    let clearance = RouteClearance::new(margin, policy.uses_rough_shaft())
        .with_stroked_search(policy.uses_native_corridors());
    let mut frames = Vec::new();
    if placements
        .iter()
        .any(|placement| placement.enclosure().is_some() || placement.shared_enclosure.is_some())
    {
        work.charge_adapter(bounds.len())?;
        frames = work.try_vec_with_capacity(bounds.len())?;
        frames.extend(
            layout
                .shape_geometries
                .iter()
                .zip(&bounds)
                .map(|(shape, &rect)| containment::frame(shape, rect, margin)),
        );
    }
    let node_wall_count = walls.len();
    work.charge_adapter(work.checked_mul(model.edges.len(), 2)?)?;
    let mut captions = work.try_filled(model.edges.len(), None)?;
    let mut solved = work.try_vec_with_capacity(model.edges.len())?;
    solved.resize_with(model.edges.len(), || None);
    let mut occupancy = RouteOccupancy::new(model.edges.len(), work)?;
    let reserved = &mut occupancy.draft;
    facing::place(
        &placements,
        model,
        layout,
        &bounds,
        &mut walls,
        reserved,
        &mut captions,
        &mut solved,
        (clearance, typography.padding()),
        work,
    )?;
    if placements.iter().all(|placement| {
        solved[placement.occurrence].is_some() && layout.edges[placement.index].label.is_none()
    }) {
        let mut scratch = route_paint::RoutePaintScratch::default();
        if let Some(shafts) = recorded
            .as_deref_mut()
            .filter(|_| !policy.uses_rough_shaft())
        {
            work.charge_adapter(model.edges.len())?;
            *shafts = work.try_vec_with_capacity(model.edges.len())?;
            shafts.resize_with(model.edges.len(), Vec::new);
        } else {
            recorded = None;
        }
        work.charge_adapter(placements.len())?;
        for placement in placements {
            let occurrence = placement.occurrence;
            let route = solved[occurrence].as_ref().expect("admitted facing route");
            let shaft = recorded
                .as_deref_mut()
                .map(|shafts| &mut shafts[occurrence]);
            let ancestor = placement.enclosure().map(|body| bounds[body as usize]);
            let painted = route.paint(route_style, None, &mut scratch, shaft, work)?;
            if let Some(painted) = painted
                && occupancy.admit(
                    placement,
                    Candidate::Solved(route, painted, None),
                    ancestor,
                    placement.marker_count(model),
                    work,
                )?
            {
                continue;
            }
            return Err(no_clear_route(model, placement));
        }
        return Ok(occupancy.finish());
    }
    let loop_plans = loops::place(
        &placements,
        model,
        layout,
        (&bounds, &frames),
        &walls,
        (clearance, route_style),
        work,
    )?;
    let mut placed_loops = work.try_filled(model.edges.len(), false)?;
    for (placement, plan) in &loop_plans {
        work.charge_adapter(1)?;
        placed_loops[placement.occurrence] = true;
        let wall_count = plan.walls(placement.occurrence, 0.0).count();
        work.try_reserve_vec(&mut walls, wall_count)?;
        for wall in plan.walls(placement.occurrence, 0.0) {
            work.charge_adapter(1)?;
            walls.push(wall);
        }
    }
    let draft_wall_count = walls.len();
    let fixed_index = WallSearch::build(&walls, work)?;
    let mut grid = fallback::LazyGridEdges::new(
        model,
        layout,
        &placements,
        &placed_loops,
        &fixed_index,
        &captions,
        (edge_style, clearance),
        work,
    )?;
    let selector = RequestSelector {
        model,
        layout,
        bounds: &bounds,
        frames: &frames,
        group_title_wall: &group_title_wall,
        clearance,
        policy,
    };
    let mut requests = work.try_vec_with_capacity(placements.len())?;
    let mut candidate = work.try_filled(model.edges.len(), false)?;
    for &placement in &placements {
        work.charge_adapter(1)?;
        if !placement.is_loop()
            && solved[placement.occurrence].is_none()
            && let Some(request) = selector.choose(
                placement,
                None,
                WallSearch::with_index(&walls, &fixed_index),
                PortSearch::Draft(reserved),
                FaceConstraints::default(),
                work,
            )?
        {
            candidate[placement.occurrence] = true;
            requests.push(request);
        }
    }
    let mut seating_walls = walls;
    work.charge_adapter(model.edges.len())?;
    for (occurrence, (is_candidate, route)) in candidate.into_iter().zip(&solved).enumerate() {
        if !is_candidate && route.is_none() && grid.has_placement(occurrence) {
            let fallback_edge = grid.get(occurrence, work)?;
            work.try_reserve_vec(&mut seating_walls, 3)?;
            seating_walls.extend(fallback_edge.safe_walls());
        }
    }
    let spilled_forbidden = ports::spill_crowded_faces(
        &requests,
        &bounds,
        WallSearch::with_index(&seating_walls, &fixed_index),
        &mut grid,
        margin,
        work,
    )?;
    let mut kept_requests = work.try_vec_with_capacity(requests.len())?;
    let mut rejected: Vec<(Request, [u8; 2])> = Vec::new();
    for (request, forbidden) in requests.into_iter().zip(spilled_forbidden) {
        if forbidden == [0, 0] {
            kept_requests.push(request);
        } else {
            work.try_reserve_vec(&mut rejected, 1)?;
            rejected.push((request, forbidden));
        }
    }
    requests = kept_requests;
    spread_face_terminals(
        &mut requests,
        &layout.shape_geometries,
        &bounds,
        WallSearch::with_index(&seating_walls, &fixed_index),
        clearance,
        work,
    )?;
    let mut admitted = work.try_vec_with_capacity(requests.len())?;
    // Draft selection and port spreading have already checked the fixed walls.
    // Admission checks the added grid footprints, exterior walls, and live reservations.
    let added_walls = WallSearch::scan(&seating_walls[draft_wall_count..]);
    for request in requests {
        if request.clear(
            added_walls.with_exterior(request.placement, &bounds),
            reserved,
            clearance,
            work,
        )? {
            reserved.reserve(&request, margin, work)?;
            admitted.push(request);
        } else {
            work.try_reserve_vec(&mut rejected, 1)?;
            rejected.push((request, [0, 0]));
        }
    }
    for (original, forbidden) in rejected {
        let mut chosen = selector.choose(
            original.placement,
            None,
            WallSearch::with_index(&seating_walls, &fixed_index),
            PortSearch::Retry(reserved),
            FaceConstraints {
                forbidden,
                preferred: [None, None],
            },
            work,
        )?;
        if chosen.is_none() && forbidden != [0, 0] {
            chosen = selector.choose(
                original.placement,
                None,
                WallSearch::with_index(&seating_walls, &fixed_index),
                PortSearch::Retry(reserved),
                FaceConstraints::default(),
                work,
            )?;
        }
        if let Some(request) = chosen {
            reserved.reserve(&request, margin, work)?;
            work.try_reserve_vec(&mut admitted, 1)?;
            admitted.push(request);
        } else {
            let fallback_edge = grid.get(original.placement.occurrence, work)?;
            work.try_reserve_vec(&mut seating_walls, 3)?;
            seating_walls.extend(fallback_edge.safe_walls());
        }
    }
    let levels = admitted.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(admitted.len(), levels)?)?;
    if policy.prefers_row_ports() {
        routing::order_elastic_requests(&mut admitted, bounds.len(), work)?;
        solve_requests(
            admitted,
            &seating_walls,
            (clearance, route_style),
            NodeClearance::Soft,
            (&frames, &bounds),
            &mut solved,
            work,
        )?;
    } else {
        // Inner branches take their short corridors first. A farther branch can then leave the
        // shared face before crossing over to its lane.
        admitted.sort_unstable_by(|a, b| {
            a.score()
                .total_cmp(&b.score())
                .then_with(|| a.placement.occurrence.cmp(&b.placement.occurrence))
        });
        // Defer a later branch when a bypass already precedes it on the same fan face.
        let face_budget = work.checked_mul(admitted.len(), 2)?;
        work.charge_adapter(face_budget)?;
        let mut bypass_faces: HashSet<(u32, u8, Option<u32>, usize)> =
            work.try_hash_set(face_budget)?;
        let mut bypasses = Vec::new();
        let mut direct = Vec::new();
        for request in admitted {
            let faces = [0, 1].map(|slot| {
                (
                    request.placement.bodies[slot],
                    request.ends[slot].side as u8,
                    request.placement.enclosure(),
                    slot,
                )
            });
            let defer = faces.iter().any(|face| bypass_faces.contains(face))
                || grid.is_blocked(request.placement.occurrence, work)?;
            if defer {
                bypass_faces.extend(faces);
                work.try_reserve_vec(&mut bypasses, 1)?;
                bypasses.push(request);
            } else {
                work.try_reserve_vec(&mut direct, 1)?;
                direct.push(request);
            }
        }
        let draft_wall_start = seating_walls.len();
        let bypass_markers = work.checked_mul(bypasses.len(), 2)?;
        work.charge_adapter(bypass_markers)?;
        work.try_reserve_vec(&mut seating_walls, bypass_markers)?;
        seating_walls.extend(bypasses.iter().flat_map(Request::marker_walls).flatten());
        solve_requests(
            direct,
            &seating_walls,
            (clearance, route_style),
            NodeClearance::Hard,
            (&frames, &bounds),
            &mut solved,
            work,
        )?;
        seating_walls.truncate(draft_wall_start);
        let solved_markers = work.checked_mul(solved.len(), 2)?;
        work.charge_adapter(solved_markers)?;
        work.try_reserve_vec(&mut seating_walls, solved_markers)?;
        seating_walls.extend(
            solved
                .iter()
                .flatten()
                .filter(|route| !route.reserved_shaft)
                .flat_map(|route| route.request.marker_walls())
                .flatten(),
        );
        solve_requests(
            bypasses,
            &seating_walls,
            (clearance, route_style),
            NodeClearance::Padded,
            (&frames, &bounds),
            &mut solved,
            work,
        )?;
        seating_walls.truncate(draft_wall_start);
    }
    fallback::restore(&mut solved, &mut grid, margin, work)?;
    let rounded = matches!(route_style, RouteStyle::Rounded(_));
    let active_walls = scene::ActiveWalls {
        fixed: &seating_walls[..node_wall_count],
        loop_plans: &loop_plans,
        placements: &placements,
        placed_loops: &placed_loops,
        layout,
        canvas_caption_outset: typography.canvas_caption_outset(),
    };
    let mut label_walls = active_walls.collect(&solved, &captions, &mut grid, false, work)?;
    // Settle shaft positions before measuring caption seats against them.
    let mut wall_index = separation::separate(
        &mut solved,
        &label_walls,
        (&frames, &bounds),
        (route_style, clearance, separation::track_clearance(policy)),
        work,
    )?;
    separation::repair_conflicts(
        &selector,
        (&mut solved, placements.len()),
        &mut label_walls,
        &mut wall_index,
        route_style,
        work,
    )?;
    captions::place_remaining(
        &selector,
        (&placements, &placed_loops),
        &mut grid,
        (&mut solved, &mut captions),
        label_walls,
        wall_index,
        route_style,
        work,
    )?;
    let paint_clearance = if rounded {
        let active = active_walls.collect(&solved, &captions, &mut grid, true, work)?;
        let mut walls = work.try_vec_with_capacity(active.len())?;
        walls.extend(active.into_iter().map(|wall| (wall.rect, wall.owner)));
        Some(
            Clearance::new_with_control(walls, work)
                .map_err(|error| work.map_shoal_error(error))?,
        )
    } else {
        None
    };
    work.charge_adapter(solved.len())?;
    let mut routes = work.try_vec_with_capacity(model.edges.len())?;
    routes.resize_with(model.edges.len(), || None);
    let mut was_solved = work.try_vec_with_capacity(solved.len())?;
    was_solved.extend(solved.iter().map(Option::is_some));
    // A rough shaft has different geometry after its jitter is generated during emission.
    if policy.uses_rough_shaft() {
        recorded = None;
    }
    if let Some(shafts) = recorded.as_deref_mut() {
        work.charge_adapter(model.edges.len())?;
        *shafts = work.try_vec_with_capacity(model.edges.len())?;
        shafts.resize_with(model.edges.len(), Vec::new);
    }
    let mut scratch = route_paint::RoutePaintScratch::default();
    let mut paint_declined = false;
    for slot in &mut solved {
        let Some(route) = slot else { continue };
        work.charge_adapter(route.points.len())?;
        let placement = route.request.placement;
        let guard = paint_clearance
            .as_ref()
            .map(|obstacles| clearance.paint_guard(obstacles, placement))
            .transpose()?;
        let shaft = recorded
            .as_deref_mut()
            .map(|shafts| &mut shafts[placement.occurrence]);
        let mut painted = route.paint(route_style, guard, &mut scratch, shaft, work)?;
        if painted.is_none() && rounded && grid.is_blocked(placement.occurrence, work)? {
            // The corner or terminal adjustment can decline a solved route. Preserve
            // its nodes and terminals by trying the validated polyline before using the
            // compatibility fallback.
            let shaft = recorded
                .as_deref_mut()
                .map(|shafts| &mut shafts[placement.occurrence]);
            painted = route.paint(RouteStyle::Linear, guard, &mut scratch, shaft, work)?;
        }
        if let Some(shafts) = recorded.as_deref() {
            work.charge_adapter(shafts[placement.occurrence].len())?;
        }
        if painted.is_none() {
            *slot = None;
            paint_declined = true;
        }
        routes[placement.occurrence] = painted;
    }
    if paint_declined {
        fallback::restore(&mut solved, &mut grid, margin, work)?;
        // Any route declined during paint or evicted by fallback restore now renders via its
        // grid path; reset its route-seated caption and re-seat if its grid caption collides.
        work.charge_adapter(placements.len())?;
        for &placement in &placements {
            let occurrence = placement.occurrence;
            if was_solved[occurrence] && solved[occurrence].is_none() {
                captions[occurrence] = None;
            }
        }
        let mut fallback_walls = active_walls.collect(&solved, &captions, &mut grid, true, work)?;
        let mut fallback_shafts = Vec::new();
        for route in solved.iter().flatten() {
            work.charge_adapter(route.points.len())?;
            work.try_reserve_vec(&mut fallback_shafts, route.points.len())?;
            fallback_shafts.extend(route.shafts());
        }
        work.charge_adapter(placements.len())?;
        for &placement in &placements {
            let occurrence = placement.occurrence;
            if !was_solved[occurrence] || solved[occurrence].is_some() || placed_loops[occurrence] {
                continue;
            }
            let edge = &layout.edges[placement.index];
            if edge.label.is_none() {
                continue;
            }
            let blocked_grid = if placement.is_loop() {
                true
            } else {
                grid.is_blocked(occurrence, work)?
            };
            let frame = placement.enclosure().map(|body| frames[body as usize]);
            let base = fallback_walls.len();
            work.try_reserve_vec(&mut fallback_walls, 2)?;
            fallback_walls.extend(placement.exterior_walls(&bounds).into_iter().flatten());
            let displaced = captions::seat_fallback(
                edge,
                placement,
                &bounds,
                &fallback_walls,
                &fallback_shafts,
                blocked_grid,
                (margin, frame),
                work,
            )?;
            fallback_walls.truncate(base);
            if let Some(displaced) = displaced {
                work.charge_adapter(fallback_walls.len())?;
                fallback_walls.retain(|wall| wall.owner != ObstacleOwner::EdgeLabel(occurrence));
                work.try_reserve_vec(&mut fallback_walls, 1)?;
                fallback_walls.push(Wall::label(&displaced, occurrence));
                captions[occurrence] = Some(displaced);
            }
        }
    }
    work.charge_adapter(placements.len())?;
    for &placement in &placements {
        let occurrence = placement.occurrence;
        if solved[occurrence].is_some()
            || placement.is_loop()
            || !grid.is_blocked(occurrence, work)?
        {
            continue;
        }
        // A missing route normally authorizes the SVG grid fallback. Recover a
        // blocked shaft before publishing that result, including after paint declines.
        let walls = active_walls.collect(&solved, &captions, &mut grid, true, work)?;
        let shaft = recorded
            .as_deref_mut()
            .map(|shafts| &mut shafts[occurrence]);
        let route = grid
            .detour(
                &selector,
                placement,
                &walls,
                &mut solved,
                (route_style, &mut scratch, shaft),
                work,
            )?
            .ok_or_else(|| no_clear_route(model, placement))?;
        routes[occurrence] = Some(route);
    }
    for (placement, plan) in loop_plans {
        if !occupancy.admit(
            placement,
            Candidate::Loop(plan),
            placement.shared_enclosure.map(|body| frames[body as usize]),
            placement.marker_count(model),
            work,
        )? {
            return Err(no_clear_route(model, placement));
        }
    }
    work.charge_adapter(placements.len())?;
    for &placement in &placements {
        let occurrence = placement.occurrence;
        if placed_loops[occurrence] {
            continue;
        }
        let caption = captions[occurrence].take();
        let ancestor = placement.enclosure().map(|body| bounds[body as usize]);
        let expected_markers = placement.marker_count(model);
        if let (Some(solved), Some(painted)) =
            (solved[occurrence].as_ref(), routes[occurrence].take())
            && occupancy.admit(
                placement,
                Candidate::Solved(solved, painted, caption.clone()),
                ancestor,
                expected_markers,
                work,
            )?
        {
            continue;
        }
        if !occupancy.admit(
            placement,
            Candidate::Grid(grid.get(occurrence, work)?, caption),
            ancestor,
            expected_markers,
            work,
        )? {
            return Err(no_clear_route(model, placement));
        }
        if let Some(shafts) = recorded.as_deref_mut() {
            shafts[occurrence].clear();
        }
    }
    Ok(occupancy.finish())
}

fn no_clear_route(model: &BlockDiagramRenderModel, placement: EdgePlacement) -> crate::Error {
    crate::Error::InvalidModel {
        message: format!(
            "no clear Shoal Block route for `{}`",
            model.edges[placement.occurrence].id
        ),
    }
}
