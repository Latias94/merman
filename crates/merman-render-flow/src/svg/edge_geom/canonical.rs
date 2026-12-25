//! Project graph geometry into the current SVG root's coordinate system exactly once.

use super::edge_paint_error;
use super::*;
use crate::graph::{AxisRoutes, RouteTopology};
use merman_render_core::{
    graph_layout::contour,
    route_paint,
    route_paint::{
        RouteCommand, RouteCommandError, RoutePaintError, RoutePaintMode, RoutePaintWork,
    },
    route_types::{Endpoint, RoutePoint, Side},
    theme_svg::edge_label_background::backplate_footprint,
};
use rustc_hash::{FxHashMap, FxHashSet};

fn group_contour(
    ctx: &FlowchartRenderCtx<'_>,
    id: u32,
) -> Option<(contour::ShapePortProfile, merman_render_core::LayoutPoint)> {
    let group = ctx.layout.clusters.get(id as usize)?;
    let radius =
        super::super::cluster_geometry::cluster_container_radius(ctx, group.width, group.height);
    Some((
        contour::ShapePortProfile::rounded_rectangle(group.width, group.height, radius, radius),
        merman_render_core::LayoutPoint {
            x: group.x,
            y: group.y,
        },
    ))
}

fn terminal_ports(
    route: &RouteTopology,
    edge: FlowchartLayoutEdgeRef<'_>,
) -> Option<[RoutePoint; 2]> {
    #[cfg(feature = "layout-shoal-flat")]
    if let Some([start, .., end]) = edge.route_points() {
        return Some([*start, *end]);
    }
    let mut points = edge.points();
    let [start, end] = [points.next()?, points.next_back()?];
    let (&(start_axis, start_kind), &(end_axis, end_kind)) =
        route.knots.first().zip(route.knots.last())?;
    Some([
        RoutePoint {
            x: start.x,
            y: start.y,
            axis: start_axis,
            kind: start_kind,
        },
        RoutePoint {
            x: end.x,
            y: end.y,
            axis: end_axis,
            kind: end_kind,
        },
    ])
}

fn terminal_contacts(
    ctx: &FlowchartRenderCtx<'_>,
    axis: &AxisRoutes,
    route: &RouteTopology,
    edge: FlowchartLayoutEdgeRef<'_>,
    ports: [RoutePoint; 2],
) -> Option<[(RoutePoint, Side); 2]> {
    let terminal = |endpoint, side, port, start| {
        Some(match endpoint {
            Endpoint::Node(id) => {
                let node = ctx.layout.nodes.get(id as usize)?;
                let profile = axis.nodes.get(id as usize)?;
                let center = merman_render_core::LayoutPoint {
                    x: node.x,
                    y: node.y,
                };
                (profile.contact(&center, side, port), side)
            }
            Endpoint::Group(id) => {
                let (profile, center) = group_contour(ctx, id)?;
                let next = if start {
                    edge.points().nth(1)?
                } else {
                    edge.points().nth_back(1)?
                };
                let neighbor = RoutePoint {
                    x: next.x,
                    y: next.y,
                    ..port
                };
                (
                    profile.contact(&center, side, port),
                    route_paint::group_lead_side(side, port, neighbor),
                )
            }
        })
    };
    Some([
        terminal(route.endpoints.0, route.ports.0, ports[0], true)?,
        terminal(route.endpoints.1, route.ports.1, ports[1], false)?,
    ])
}

fn unchanged_box_contact(
    ctx: &FlowchartRenderCtx<'_>,
    axis: &AxisRoutes,
    endpoint: Endpoint,
    side: Side,
    solved: RoutePoint,
    contact: RoutePoint,
) -> bool {
    if (solved.x, solved.y) == (contact.x, contact.y) {
        return true;
    }
    let Endpoint::Node(index) = endpoint else {
        return false;
    };
    let Some((node, profile)) = ctx
        .layout
        .nodes
        .get(index as usize)
        .zip(axis.nodes.get(index as usize))
    else {
        return false;
    };
    let &contour::Outline::Box {
        cx: 0.0,
        cy: 0.0,
        hw,
        hh,
        rx,
        ry,
    } = profile.outline()
    else {
        return false;
    };
    if hw != node.width / 2.0 || hh != node.height / 2.0 {
        return false;
    }
    let (before, after, center, depth, lateral, half, corner) = match side {
        Side::Top | Side::Bottom => (
            solved.y,
            contact.y,
            node.y,
            hh,
            (solved.x - node.x).abs(),
            hw,
            rx,
        ),
        Side::Left | Side::Right => (
            solved.x,
            contact.x,
            node.x,
            hw,
            (solved.y - node.y).abs(),
            hh,
            ry,
        ),
    };
    let rounding = 8.0 * f64::EPSILON * center.abs().max(depth).max(1.0);
    let flat = if rx == 0.0 || ry == 0.0 {
        half
    } else {
        half - corner
    };
    lateral <= flat && (before - after).abs() <= rounding
}

fn native_label_footprint(ctx: &FlowchartRenderCtx<'_>, bounds: kurbo::Rect) -> kurbo::Rect {
    ctx.native.map_or(bounds, |native| {
        backplate_footprint(bounds, native.edge_label_backing_mode())
    })
}

#[derive(Default)]
pub(in crate::svg) struct SideReaches {
    reaches: FxHashMap<(u64, u8), f64>,
}

impl SideReaches {
    fn key(endpoint: Endpoint, side: Side) -> (u64, u8) {
        let ep = match endpoint {
            Endpoint::Node(id) => u64::from(id),
            Endpoint::Group(id) => (1u64 << 32) | u64::from(id),
        };
        let s = match side {
            Side::Top => 0,
            Side::Right => 1,
            Side::Bottom => 2,
            Side::Left => 3,
        };
        (ep, s)
    }

    fn of(&self, endpoint: Endpoint, side: Side) -> f64 {
        self.reaches
            .get(&Self::key(endpoint, side))
            .copied()
            .unwrap_or(0.0)
    }
}

fn side_reaches<'ctx>(
    ctx: &'ctx FlowchartRenderCtx<'_>,
    axis: &AxisRoutes,
    work: RoutePaintWork<'_>,
) -> Result<&'ctx SideReaches> {
    if let Some(reaches) = ctx.side_reaches.get() {
        return Ok(reaches);
    }
    let mut map: FxHashMap<(u64, u8), f64> = FxHashMap::default();
    let allocation_error = |_| Error::LayoutAllocationFailed { backend: "shoal" };
    for (key, edge) in FlowchartLayoutEdgeRef::in_layout_order(ctx.layout) {
        work.charge(1)?;
        let index = key.semantic_index();
        let (Some(Some(route)), Some(source)) =
            (axis.routes.get(index), ctx.model.edges.get(index))
        else {
            continue;
        };
        let marks = ctx.marker_metrics(key, source)?;
        for (idx, (endpoint, port_side, marker)) in [
            (route.endpoints.0, route.ports.0, marks.0),
            (route.endpoints.1, route.ports.1, marks.1),
        ]
        .into_iter()
        .enumerate()
        {
            let reach = route_paint::smooth_marker_reach(marker);
            if reach <= 0.0 {
                continue;
            }
            let side = match endpoint {
                Endpoint::Node(_) => port_side,
                Endpoint::Group(_) => {
                    let Some(ports) = terminal_ports(route, edge) else {
                        continue;
                    };
                    let Some(next) = (if idx == 0 {
                        edge.points().nth(1)
                    } else {
                        edge.points().nth_back(1)
                    }) else {
                        continue;
                    };
                    let port = ports[idx];
                    route_paint::group_lead_side(
                        port_side,
                        port,
                        RoutePoint {
                            x: next.x,
                            y: next.y,
                            ..port
                        },
                    )
                }
            };
            let k = SideReaches::key(endpoint, side);
            if let Some(existing) = map.get_mut(&k) {
                *existing = existing.max(reach);
            } else {
                if map.len() == map.capacity() {
                    work.charge(map.capacity().max(1))?;
                    map.try_reserve(1).map_err(allocation_error)?;
                }
                map.insert(k, reach);
            }
        }
    }
    Ok(ctx
        .side_reaches
        .get_or_init(|| SideReaches { reaches: map }))
}

#[derive(Default)]
pub(in crate::svg) struct PaintedObstacleBounds {
    protruding_nodes: FxHashMap<String, kurbo::Rect>,
    max_node_outset: f64,
    backplate_pad: f64,
    sole_label_owner: Option<usize>,
}

impl PaintedObstacleBounds {
    fn clearance_outset(&self, edge: usize) -> f64 {
        let backplates = if self.sole_label_owner == Some(edge) {
            0.0
        } else {
            self.backplate_pad
        };
        self.max_node_outset.max(backplates)
    }
}

fn painted_obstacle_bounds<'ctx>(
    ctx: &'ctx FlowchartRenderCtx<'_>,
    work: RoutePaintWork<'_>,
) -> Result<&'ctx PaintedObstacleBounds> {
    if let Some(bounds) = ctx.painted_obstacle_bounds.get() {
        return Ok(bounds);
    }
    let mut bounds = PaintedObstacleBounds::default();
    for geometry in ctx.layout.shape_geometries {
        work.charge(1)?;
        let allocated = geometry.allocated;
        let slot = kurbo::Rect::from_center_size((0.0, 0.0), (allocated.width, allocated.height));
        let painted = geometry.painted_outer_bounds(slot, work)?;
        let outset = (slot.x0 - painted.x0)
            .max(slot.y0 - painted.y0)
            .max(painted.x1 - slot.x1)
            .max(painted.y1 - slot.y1);
        if outset > 0.0 {
            bounds.max_node_outset = bounds.max_node_outset.max(outset);
            work.charge(geometry.id.len().div_ceil(64))?;
            let allocation_error = |_| Error::LayoutAllocationFailed { backend: "shoal" };
            let mut id = String::new();
            id.try_reserve_exact(geometry.id.len())
                .map_err(allocation_error)?;
            id.push_str(&geometry.id);
            bounds
                .protruding_nodes
                .try_reserve(1)
                .map_err(allocation_error)?;
            bounds
                .protruding_nodes
                .insert(id, painted + kurbo::Vec2::new(allocated.x, allocated.y));
        }
    }

    // All backplates share one mode. Measure its fixed expansion in local coordinates.
    let unit_label = kurbo::Rect::new(0.0, 0.0, 1.0, 1.0);
    let backplate = native_label_footprint(ctx, unit_label);
    let pad = (unit_label.x0 - backplate.x0).max(unit_label.y0 - backplate.y0);
    if pad > 0.0 && ctx.swimlane_layout.is_none() {
        for (key, edge) in FlowchartLayoutEdgeRef::in_layout_order(ctx.layout) {
            work.charge(1)?;
            if edge
                .label()
                .is_some_and(|label| label.width > 0.0 && label.height > 0.0)
            {
                let owner = key.semantic_index();
                bounds.backplate_pad = pad;
                if bounds.sole_label_owner.is_some_and(|first| first != owner) {
                    bounds.sole_label_owner = None;
                    break;
                }
                bounds.sole_label_owner = Some(owner);
            }
        }
    }
    Ok(ctx.painted_obstacle_bounds.get_or_init(|| bounds))
}

fn obstacles(
    ctx: &FlowchartRenderCtx<'_>,
    work: RoutePaintWork<'_>,
) -> Result<Vec<(kurbo::Rect, route_paint::ObstacleOwner)>> {
    use route_paint::ObstacleOwner;

    let layout = ctx.layout;
    let painted = painted_obstacle_bounds(ctx, work)?;
    let edge_count = super::super::types::FlowchartLayoutEdgeRef::in_layout_order(layout).len();
    let capacity = edge_count
        .checked_mul(3)
        .and_then(|count| count.checked_add(layout.nodes.len()))
        .and_then(|count| count.checked_add(layout.clusters.len()))
        .ok_or_else(|| ctx.work_meter.arithmetic_overflow())?;
    let mut boxes = Vec::new();
    work.charge(capacity)?;
    work.try_reserve(&mut boxes, capacity)?;
    let label_box = |label: &merman_render_core::LayoutLabel| {
        kurbo::Rect::from_center_size((label.x, label.y), (label.width, label.height))
    };
    boxes.extend(layout.nodes.iter().enumerate().map(|(index, node)| {
        let bounds = painted
            .protruding_nodes
            .get(node.id.as_str())
            .copied()
            .unwrap_or_else(|| {
                kurbo::Rect::from_center_size((node.x, node.y), (node.width, node.height))
            });
        (bounds, ObstacleOwner::Node(index as u32))
    }));
    boxes.extend(
        layout
            .clusters
            .iter()
            .enumerate()
            .filter_map(|(index, group)| {
                let title = &group.title_label;
                (title.width != 0.0 || title.height != 0.0)
                    .then(|| (label_box(title), ObstacleOwner::GroupTitle(index as u32)))
            }),
    );
    boxes.extend(
        super::super::types::FlowchartLayoutEdgeRef::in_layout_order(layout).filter_map(
            |(key, edge)| {
                edge.label().map(|label| {
                    let bounds = label_box(label);
                    (
                        native_label_footprint(ctx, bounds),
                        ObstacleOwner::EdgeLabel(key.semantic_index()),
                    )
                })
            },
        ),
    );
    if let FlowchartSvgRoute::CanonicalAxis(axis) = layout.route_contract {
        let mut marker_boxes = FxHashSet::default();
        for (key, edge) in super::super::types::FlowchartLayoutEdgeRef::in_layout_order(layout) {
            work.charge(1)?;
            let index = key.semantic_index();
            let (Some(Some(route)), Some(source)) =
                (axis.routes.get(index), ctx.model.edges.get(index))
            else {
                continue;
            };
            let marks = ctx.marker_metrics(key, source)?;
            if [marks.0, marks.1]
                .iter()
                .all(|marker| marker.depth == 0.0 || marker.width == 0.0)
            {
                continue;
            }
            let Some([(start, start_lead), (end, end_lead)]) = terminal_ports(route, edge)
                .and_then(|ports| terminal_contacts(ctx, axis, route, edge, ports))
            else {
                continue;
            };
            for (endpoint, point, side, marker) in [
                (route.endpoints.0, start, start_lead, marks.0),
                (route.endpoints.1, end, end_lead, marks.1),
            ] {
                if let Some((rect, owner @ ObstacleOwner::Marker(_, contact))) =
                    route_paint::marker_obstacle(index, endpoint, point, side, marker)
                {
                    // Every owning edge queries with this exact contact, so one copy of an
                    // identical footprint preserves both shared and foreign marker avoidance.
                    let bounds = [rect.x0, rect.y0, rect.x1, rect.y1].map(f64::to_bits);
                    if marker_boxes.len() == marker_boxes.capacity() {
                        work.charge(marker_boxes.capacity().max(1))?;
                        marker_boxes
                            .try_reserve(1)
                            .map_err(|_| Error::LayoutAllocationFailed { backend: "shoal" })?;
                    }
                    if marker_boxes.insert((contact, bounds)) {
                        boxes.push((rect, owner));
                    }
                }
            }
        }
    }
    Ok(boxes)
}

struct CanonicalEdgePaint<'a, 'route> {
    route: route_paint::RoutePaintRequest<'route>,
    solved: FlowchartLayoutEdgeRef<'a>,
    mode: RoutePaintMode,
}

fn prepare<'a, 'route>(
    request: FlowchartEdgePathGeomRequest<'a>,
    axis: &'route AxisRoutes,
    points: &'route mut Vec<RoutePoint>,
    scratch: &mut route_paint::RoutePaintScratch,
    work: RoutePaintWork<'_>,
) -> Result<Option<CanonicalEdgePaint<'a, 'route>>>
where
    'a: 'route,
{
    let FlowchartEdgePathGeomRequest {
        ctx,
        key,
        edge,
        origin_x,
        origin_y,
        ..
    } = request;
    let occurrence = key.semantic_index();
    let first = axis
        .border_stitches
        .partition_point(|stitch| stitch.edge < occurrence);
    let tail = &axis.border_stitches[first..];
    let count = tail.partition_point(|stitch| stitch.edge == occurrence);
    let stitches = &tail[..count];
    let Some(route) = axis.routes.get(occurrence).and_then(Option::as_ref) else {
        return Ok(None);
    };
    let invalid = || edge_paint_error(&edge.id, route_paint::RoutePaintError::InvalidGeometry);
    let solved = ctx.layout_edge(key).ok_or_else(invalid)?;
    #[cfg(feature = "layout-shoal-flat")]
    let solver_points = solved.route_points();
    #[cfg(not(feature = "layout-shoal-flat"))]
    let solver_points: Option<&[RoutePoint]> = None;
    let len = solver_points.map_or_else(|| solved.points().len(), <[_]>::len);
    if len < 2 || (solver_points.is_none() && route.knots.len() != len) {
        return Err(invalid());
    }
    let translate = |point: RoutePoint| RoutePoint {
        x: point.x + ctx.tx - origin_x,
        y: point.y + ctx.ty - origin_y,
        ..point
    };
    points.clear();
    work.charge(len)?;
    work.try_reserve(points, len)?;
    if let Some(solver_points) = solver_points {
        points.extend(solver_points.iter().copied().map(translate));
    } else {
        points.extend(
            solved
                .points()
                .zip(&route.knots)
                .map(|(point, &(axis, kind))| {
                    translate(RoutePoint {
                        x: point.x,
                        y: point.y,
                        axis,
                        kind,
                    })
                }),
        );
    }
    let last = points.len() - 1;
    let [first_port, last_port] = if let Some(solver_points) = solver_points {
        [solver_points[0], solver_points[last]]
    } else {
        terminal_ports(route, solved).ok_or_else(invalid)?
    };
    let [(source, source_lead), (target, target_lead)] =
        terminal_contacts(ctx, axis, route, solved, [first_port, last_port]).ok_or_else(invalid)?;
    (points[0], points[last]) = (translate(source), translate(target));
    work.charge(stitches.len())?;
    for stitch in stitches {
        let (profile, center) = group_contour(ctx, stitch.group).ok_or_else(invalid)?;
        let port = points.get_mut(stitch.point as usize).ok_or_else(invalid)?;
        let layout_point = solved
            .points()
            .nth(stitch.point as usize)
            .ok_or_else(invalid)?;
        *port = translate(profile.contact(
            &center,
            stitch.side,
            RoutePoint {
                x: layout_point.x,
                y: layout_point.y,
                ..*port
            },
        ));
    }
    let style = route_paint::RouteStyle::from_interpolate(
        edge.interpolate
            .as_deref()
            .unwrap_or(ctx.default_edge_interpolate),
        ctx.edge_corner_radius,
    );
    let stroke_outset = ctx.edge_style_plan.stroke_outset_for(key)?;
    let sides = (source_lead, target_lead);
    let markers = ctx.marker_metrics(key, edge)?;
    let (start_reach, end_reach) = if style == route_paint::RouteStyle::Curved {
        let reaches = side_reaches(ctx, axis, work)?;
        (
            reaches.of(route.endpoints.0, source_lead),
            reaches.of(route.endpoints.1, target_lead),
        )
    } else {
        (0.0, 0.0)
    };
    let synced_lead = start_reach > route_paint::smooth_marker_reach(markers.0)
        || end_reach > route_paint::smooth_marker_reach(markers.1);
    let projection_scale = [
        ctx.tx, ctx.ty, origin_x, origin_y, source.x, source.y, target.x, target.y,
    ]
    .into_iter()
    .map(f64::abs)
    .fold(1.0, f64::max);
    let roundoff = 1.01e-6 + 128.0 * f64::EPSILON * projection_scale;
    let mut certified = None;
    if style == route_paint::RouteStyle::Curved
        && !synced_lead
        && let Some(outset) = stroke_outset.filter(|outset| outset.is_finite() && *outset >= 0.0)
        && route.corridor_clearance > outset + roundoff
        && unchanged_box_contact(
            ctx,
            axis,
            route.endpoints.0,
            route.ports.0,
            first_port,
            source,
        )
        && unchanged_box_contact(
            ctx,
            axis,
            route.endpoints.1,
            route.ports.1,
            last_port,
            target,
        )
        && stitches.is_empty()
        && route.corridor_clearance
            > outset + roundoff + painted_obstacle_bounds(ctx, work)?.clearance_outset(occurrence)
    {
        let crossbar = work.may_use_rounded_crossbar(points, sides, markers, scratch)?;
        if !crossbar {
            certified = Some(RoutePaintMode::CertifiedSweep);
        }
        #[cfg(feature = "layout-shoal-flat")]
        if crossbar
            && ctx.layout.clusters.is_empty()
            && ctx.swimlane_direction.is_none()
            && solved.label().is_none()
            && work.centered_crossbar_is_certified(points, sides, scratch, roundoff)?
        {
            certified = Some(RoutePaintMode::CertifiedCenteredCrossbar);
        }
    }
    let clearance = if certified.is_some() {
        None
    } else {
        let contacts = if ctx.swimlane_direction.is_some() {
            // Swimlane supplies an inventory keyed by the original box ports.
            (
                RoutePoint {
                    x: first_port.x,
                    y: first_port.y,
                    ..points[0]
                },
                RoutePoint {
                    x: last_port.x,
                    y: last_port.y,
                    ..points[last]
                },
            )
        } else {
            (source, target)
        };
        Some(
            axis.clearance
                .resolve_with_phase(
                    ctx.work_meter,
                    super::super::paint::edge_paint_phase(ctx),
                    || obstacles(ctx, work),
                )?
                .for_edge(
                    key.semantic_index(),
                    route.endpoints,
                    kurbo::Vec2::new(origin_x - ctx.tx, origin_y - ctx.ty),
                    stroke_outset.unwrap_or_default(),
                )
                .with_terminal_contacts(contacts)
                .with_label_bounds(solved.label().map(|label| {
                    let bounds = kurbo::Rect::from_center_size(
                        (label.x + ctx.tx - origin_x, label.y + ctx.ty - origin_y),
                        (label.width, label.height),
                    );
                    if ctx.swimlane_direction.is_some() {
                        super::super::swimlane::label_backing(ctx).footprint(bounds)
                    } else {
                        native_label_footprint(ctx, bounds)
                    }
                })),
        )
    };
    Ok(Some(CanonicalEdgePaint {
        route: route_paint::RoutePaintRequest {
            points,
            sides,
            style,
            markers,
            curve_terminals: if start_reach > 0.0 || end_reach > 0.0 {
                route_paint::CurveTerminals::SmoothWithReach(start_reach, end_reach)
            } else {
                route_paint::CurveTerminals::Smooth
            },
            stitches,
            clearance,
        },
        solved,
        mode: certified.unwrap_or(RoutePaintMode::Solved),
    }))
}

pub(super) fn paint(
    request: FlowchartEdgePathGeomRequest<'_>,
    axis: &AxisRoutes,
    scratch: &mut FlowchartEdgeDataPointsScratch,
) -> Result<Option<FlowchartEdgePathGeom>> {
    let mut arena = EdgePathArena::default();
    Ok(
        paint_into(request, axis, scratch, &mut arena)?.map(|geometry| FlowchartEdgePathGeom {
            d: arena.d,
            data_points: arena.points,
            details: geometry.details,
        }),
    )
}

pub(in crate::svg) fn paint_into(
    request: FlowchartEdgePathGeomRequest<'_>,
    axis: &AxisRoutes,
    scratch: &mut FlowchartEdgeDataPointsScratch,
    arena: &mut EdgePathArena,
) -> Result<Option<ArenaEdgePath>> {
    let d_start = arena.d.len();
    let point_start = arena.points.len();
    #[cfg(feature = "layout-shoal-flat")]
    let command_start = arena.commands.len();
    let result = paint_into_inner(request, axis, scratch, arena);
    if result.is_err() {
        arena.d.truncate(d_start);
        arena.points.truncate(point_start);
        #[cfg(feature = "layout-shoal-flat")]
        arena.commands.truncate(command_start);
    }
    result
}

fn paint_into_inner(
    request: FlowchartEdgePathGeomRequest<'_>,
    axis: &AxisRoutes,
    scratch: &mut FlowchartEdgeDataPointsScratch,
    arena: &mut EdgePathArena,
) -> Result<Option<ArenaEdgePath>> {
    let paint = RoutePaintWork::new(
        request.ctx.work_meter,
        super::super::paint::edge_paint_phase(request.ctx),
    );
    let Some(CanonicalEdgePaint {
        route,
        solved,
        mode,
    }) = prepare(
        request,
        axis,
        &mut scratch.canonical_points,
        &mut scratch.canonical_paint,
        paint,
    )?
    else {
        return Ok(None);
    };
    let FlowchartEdgePathGeomRequest {
        ctx,
        key,
        edge,
        origin_x,
        origin_y,
        trace_enabled,
    } = request;
    if ctx
        .edge_style_plan
        .marker_uses_margin_for(key, ctx.compatibility.look.is_neo())?
    {
        scratch.canonical_paint.measure_length();
    }
    let points = route.points;
    scratch.canonical_commands.clear();
    let bounds = route
        .paint_commands(
            &mut scratch.canonical_paint,
            mode,
            &mut scratch.canonical_commands,
            |command, commands| {
                paint.try_reserve(commands, 1)?;
                commands.push(command);
                Ok(())
            },
            paint,
        )
        .map_err(|error| match error {
            RouteCommandError::Geometry(error) => paint.map_error(error, Some(&edge.id)),
            RouteCommandError::Sink(error) => error,
        })?;
    let d_start = arena.d.len();
    #[cfg(feature = "layout-shoal-flat")]
    let command_start = arena.commands.len();
    #[cfg(feature = "layout-shoal-flat")]
    let retain_shaft = ctx.swimlane_direction.is_some();
    #[cfg(feature = "layout-shoal-flat")]
    if retain_shaft {
        paint.try_reserve(&mut arena.commands, scratch.canonical_commands.len())?;
    }
    for &command in &scratch.canonical_commands {
        #[cfg(feature = "layout-shoal-flat")]
        if retain_shaft {
            let (end, line) = match command {
                RouteCommand::MoveTo(end)
                | RouteCommand::CubicTo { end, .. }
                | RouteCommand::QuarterArcTo { end, .. } => (end, false),
                RouteCommand::LineTo(end) => (end, true),
            };
            arena.commands.push(ShaftCommand {
                offset: arena.d.len() - d_start,
                end,
                line,
            });
        }
        append_command(&mut arena.d, command, paint)?;
    }
    let point_start = arena.points.len();
    paint.charge(points.len())?;
    paint.try_reserve(&mut arena.points, points.len())?;
    arena.points.extend(
        points
            .iter()
            .map(|p| merman_render_core::LayoutPoint { x: p.x, y: p.y }),
    );
    if trace_enabled {
        let data_points = &arena.points[point_start..];
        let mut base_points = Vec::new();
        paint.charge(solved.points().len())?;
        paint.try_reserve(&mut base_points, solved.points().len())?;
        base_points.extend(solved.points().map(|p| merman_render_core::LayoutPoint {
            x: p.x + ctx.tx - origin_x,
            y: p.y + ctx.ty - origin_y,
        }));
        record_flowchart_edge_trace(FlowchartEdgeTraceInput {
            ctx,
            edge,
            layout_edge: solved.materialized(),
            origin_x,
            origin_y,
            base_points: &base_points,
            points_after_intersect_for_trace: Some(data_points),
            points_for_render: data_points,
            points_for_data_points: data_points,
        });
    }
    Ok(Some(ArenaEdgePath {
        d: d_start..arena.d.len(),
        points: point_start..arena.points.len(),
        #[cfg(feature = "layout-shoal-flat")]
        commands: command_start..arena.commands.len(),
        details: EdgePathDetails {
            neo_length: scratch
                .canonical_paint
                .measured_length()
                .map(|length| f64::from(length as f32))
                .filter(|length| length.is_finite()),
            pb: Some(path_bounds::SvgPathBounds {
                min_x: bounds.min_x,
                min_y: bounds.min_y,
                max_x: bounds.max_x,
                max_y: bounds.max_y,
            }),
            label_anchor: solved.label().map(|p| merman_render_core::LayoutPoint {
                x: p.x + ctx.tx - origin_x,
                y: p.y + ctx.ty - origin_y,
            }),
            ..Default::default()
        },
    }))
}

fn append_command(
    out: &mut String,
    command: RouteCommand,
    paint: RoutePaintWork<'_>,
) -> Result<()> {
    use std::fmt::{self, Write as _};

    struct ShaftWriter<'a, 'work> {
        out: &'a mut String,
        paint: RoutePaintWork<'work>,
        error: Option<Error>,
    }

    impl fmt::Write for ShaftWriter<'_, '_> {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            if self.out.capacity() - self.out.len() < value.len()
                && let Err(error) = self.paint.charge(value.len().div_ceil(32)).and_then(|()| {
                    self.out.try_reserve(value.len()).map_err(|_| {
                        self.paint
                            .map_error(RoutePaintError::ShaftAllocationFailed, None)
                    })
                })
            {
                self.error = Some(error);
                return Err(fmt::Error);
            }
            self.out.push_str(value);
            Ok(())
        }
    }

    let mut out = ShaftWriter {
        out,
        paint,
        error: None,
    };
    match command {
        RouteCommand::MoveTo(point) => write!(out, "M{},{}", point.x, point.y),
        RouteCommand::LineTo(point) => write!(out, "L{},{}", point.x, point.y),
        RouteCommand::CubicTo {
            control1,
            control2,
            end,
        } => write!(
            out,
            "C{},{} {},{} {},{}",
            control1.x, control1.y, control2.x, control2.y, end.x, end.y
        ),
        RouteCommand::QuarterArcTo {
            radius,
            clockwise,
            end,
        } => write!(
            out,
            "A{radius},{radius} 0 0,{} {},{}",
            u8::from(clockwise),
            end.x,
            end.y
        ),
    }
    .map_err(|_| out.error.expect("shaft writer records its error"))
}

#[cfg(all(
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    feature = "layout-shoal-flat",
    feature = "native-compact"
))]
pub(in crate::svg) struct CompactRouteGeometry<'a> {
    pub bounds: merman_render_core::Bounds,
    pub tips: [Option<kurbo::Point>; 2],
    pub label: Option<&'a merman_render_core::LayoutLabel>,
}

#[cfg(all(
    any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
    feature = "layout-shoal-flat",
    feature = "native-compact"
))]
pub(in crate::svg) fn paint_commands<'a, T>(
    request: FlowchartEdgePathGeomRequest<'a>,
    axis: &AxisRoutes,
    scratch: &mut FlowchartEdgeDataPointsScratch,
    commands: &mut Vec<T>,
    write: impl FnMut(route_paint::RouteCommand, &mut Vec<T>) -> Result<()>,
) -> Result<Option<CompactRouteGeometry<'a>>> {
    let paint = RoutePaintWork::new(request.ctx.work_meter, merman_model::OperationPhase::Emit);
    let Some(prepared) = prepare(
        request,
        axis,
        &mut scratch.canonical_points,
        &mut scratch.canonical_paint,
        paint,
    )?
    else {
        return Ok(None);
    };
    let points = prepared.route.points;
    let tips = [points.first(), points.last()]
        .map(|point| point.map(|point| kurbo::Point::new(point.x, point.y)));
    let bounds = prepared
        .route
        .paint_commands(
            &mut scratch.canonical_paint,
            prepared.mode,
            commands,
            write,
            paint,
        )
        .map_err(|error| match error {
            route_paint::RouteCommandError::Geometry(error) => {
                paint.map_error(error, Some(&request.edge.id))
            }
            route_paint::RouteCommandError::Sink(error) => error,
        })?;
    Ok(Some(CompactRouteGeometry {
        bounds,
        tips,
        label: prepared.solved.label(),
    }))
}

#[cfg(test)]
mod tests;
