//! Project graph geometry into the current SVG root's coordinate system exactly once.

use super::edge_paint_error;
use super::*;
use crate::graph::{AxisRoutes, RouteTopology};
use merman_render_core::{
    graph_layout::contour,
    route_paint,
    route_paint::{RoutePaintMode, RoutePaintWork},
    route_types::{Endpoint, RoutePoint, Side},
    theme_svg::edge_label_background::backplate_footprint,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;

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

fn terminal_contacts(
    ctx: &FlowchartRenderCtx<'_>,
    axis: &AxisRoutes,
    route: &RouteTopology,
    points: &[merman_render_core::LayoutPoint],
) -> Option<[(RoutePoint, Side); 2]> {
    let [first, .., last] = points else {
        return None;
    };
    let (&(start_axis, start_kind), &(end_axis, end_kind)) =
        route.knots.first().zip(route.knots.last())?;
    let mut contacts = [
        RoutePoint {
            x: first.x,
            y: first.y,
            axis: start_axis,
            kind: start_kind,
        },
        RoutePoint {
            x: last.x,
            y: last.y,
            axis: end_axis,
            kind: end_kind,
        },
    ];
    let terminal = |endpoint, side, port, next: &merman_render_core::LayoutPoint| {
        Some(match endpoint {
            Endpoint::Node(id) => {
                let node = ctx.layout.nodes.get(id as usize)?;
                (
                    Cow::Borrowed(axis.nodes.get(id as usize)?),
                    merman_render_core::LayoutPoint {
                        x: node.x,
                        y: node.y,
                    },
                    side,
                )
            }
            Endpoint::Group(id) => {
                let (profile, center) = group_contour(ctx, id)?;
                let neighbor = RoutePoint {
                    x: next.x,
                    y: next.y,
                    ..port
                };
                (
                    Cow::Owned(profile),
                    center,
                    route_paint::group_lead_side(side, port, neighbor),
                )
            }
        })
    };
    let (source, source_center, source_lead) =
        terminal(route.endpoints.0, route.ports.0, contacts[0], &points[1])?;
    let (target, target_center, target_lead) = terminal(
        route.endpoints.1,
        route.ports.1,
        contacts[1],
        &points[points.len() - 2],
    )?;
    // Resolve in layout space so a marker and its owner share the same contour coordinates.
    contour::inset_endpoints(
        &mut contacts,
        (&source, &source_center, route.ports.0),
        (&target, &target_center, route.ports.1),
    );
    Some([(contacts[0], source_lead), (contacts[1], target_lead)])
}

fn native_label_footprint(ctx: &FlowchartRenderCtx<'_>, bounds: kurbo::Rect) -> kurbo::Rect {
    ctx.native.map_or(bounds, |native| {
        backplate_footprint(bounds, native.edge_label_backing_mode())
    })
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
            let Some([(start, start_lead), (end, end_lead)]) =
                terminal_contacts(ctx, axis, route, edge.points())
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

struct CanonicalEdgePaint<'a> {
    route: route_paint::RoutePaintRequest<'a>,
    solved: FlowchartLayoutEdgeRef<'a>,
}

fn prepare<'a>(
    request: FlowchartEdgePathGeomRequest<'a>,
    axis: &'a AxisRoutes,
    points: &'a mut Vec<RoutePoint>,
    scratch: &mut route_paint::RoutePaintScratch,
    work: RoutePaintWork<'_>,
) -> Result<Option<CanonicalEdgePaint<'a>>> {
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
    let solved_points = solved.points();
    if route.knots.len() != solved_points.len() || solved_points.len() < 2 {
        return Err(invalid());
    }
    points.clear();
    work.charge(solved_points.len())?;
    work.try_reserve(points, solved_points.len())?;
    points.extend(
        solved_points
            .iter()
            .zip(&route.knots)
            .map(|(point, &(axis, kind))| RoutePoint {
                x: point.x + ctx.tx - origin_x,
                y: point.y + ctx.ty - origin_y,
                axis,
                kind,
            }),
    );
    let translate = |point: RoutePoint| RoutePoint {
        x: point.x + ctx.tx - origin_x,
        y: point.y + ctx.ty - origin_y,
        ..point
    };
    let last = points.len() - 1;
    let box_contacts = (points[0], points[last]);
    let [(source, source_lead), (target, target_lead)] =
        terminal_contacts(ctx, axis, route, solved_points).ok_or_else(invalid)?;
    (points[0], points[last]) = (translate(source), translate(target));
    work.charge(stitches.len())?;
    for stitch in stitches {
        let (profile, center) = group_contour(ctx, stitch.group).ok_or_else(invalid)?;
        let port = points.get_mut(stitch.point as usize).ok_or_else(invalid)?;
        let layout_point = &solved_points[stitch.point as usize];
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
    let clearance = if style == route_paint::RouteStyle::Curved
        && let Some(outset) = stroke_outset
        && route.corridor_clearance > outset
        && (points[0], points[last]) == box_contacts
        && stitches.is_empty()
        && route.corridor_clearance
            > outset + painted_obstacle_bounds(ctx, work)?.clearance_outset(occurrence)
        && !work.may_use_rounded_crossbar(points, sides, markers, scratch)?
    {
        None
    } else {
        let contacts = if ctx.swimlane_direction.is_some() {
            // Swimlane supplies an inventory keyed by the original box ports.
            let at_port = |index: usize| RoutePoint {
                x: solved_points[index].x,
                y: solved_points[index].y,
                ..points[index]
            };
            (at_port(0), at_port(last))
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
            curve_terminals: route_paint::CurveTerminals::Smooth,
            stitches,
            clearance,
        },
        solved,
    }))
}

pub(super) fn paint(
    request: FlowchartEdgePathGeomRequest<'_>,
    axis: &AxisRoutes,
    scratch: &mut FlowchartEdgeDataPointsScratch,
) -> Result<Option<FlowchartEdgePathGeom>> {
    let paint = RoutePaintWork::new(
        request.ctx.work_meter,
        super::super::paint::edge_paint_phase(request.ctx),
    );
    let Some(CanonicalEdgePaint { route, solved }) = prepare(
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
    let painted = route
        .paint_svg(&mut scratch.canonical_paint, RoutePaintMode::Solved, paint)
        .map_err(|error| paint.map_error(error, Some(&edge.id)))?;
    let mut data_points = Vec::new();
    paint.charge(points.len())?;
    paint.try_reserve(&mut data_points, points.len())?;
    data_points.extend(
        points
            .iter()
            .map(|p| merman_render_core::LayoutPoint { x: p.x, y: p.y }),
    );
    if trace_enabled {
        let mut base_points = Vec::new();
        paint.charge(solved.points().len())?;
        paint.try_reserve(&mut base_points, solved.points().len())?;
        base_points.extend(
            solved
                .points()
                .iter()
                .map(|p| merman_render_core::LayoutPoint {
                    x: p.x + ctx.tx - origin_x,
                    y: p.y + ctx.ty - origin_y,
                }),
        );
        record_flowchart_edge_trace(FlowchartEdgeTraceInput {
            ctx,
            edge,
            layout_edge: solved.materialized(),
            origin_x,
            origin_y,
            base_points: &base_points,
            points_after_intersect_for_trace: Some(&data_points),
            points_for_render: &data_points,
            points_for_data_points: &data_points,
        });
    }
    Ok(Some(FlowchartEdgePathGeom {
        d: painted.d,
        neo_length: scratch
            .canonical_paint
            .measured_length()
            .map(|length| f64::from(length as f32))
            .filter(|length| length.is_finite()),
        pb: Some(path_bounds::SvgPathBounds {
            min_x: painted.bounds.min_x,
            min_y: painted.bounds.min_y,
            max_x: painted.bounds.max_x,
            max_y: painted.bounds.max_y,
        }),
        data_points,
        pre_hop_dash_mask_length: None,
        line_hop_applied: false,
        #[cfg(feature = "layout-layered")]
        axes: None,
        #[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
        after_paint_d: None,
        original_label_path_points: Vec::new(),
        label_path_points: Vec::new(),
        label_anchor: solved.label().map(|p| merman_render_core::LayoutPoint {
            x: p.x + ctx.tx - origin_x,
            y: p.y + ctx.ty - origin_y,
        }),
        label_path_was_explicitly_updated: false,
        emitted_d_for_label: None,
        bounds_skipped_for_viewbox: false,
    }))
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "native-compact"
))]
pub(in crate::svg) struct CompactRouteGeometry {
    pub bounds: merman_render_core::Bounds,
    pub tips: [Option<kurbo::Point>; 2],
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "native-compact"
))]
pub(in crate::svg) fn paint_commands<T>(
    request: FlowchartEdgePathGeomRequest<'_>,
    axis: &AxisRoutes,
    scratch: &mut FlowchartEdgeDataPointsScratch,
    commands: &mut Vec<T>,
    write: impl FnMut(route_paint::RouteCommand, &mut Vec<T>) -> Result<()>,
) -> Result<Option<CompactRouteGeometry>> {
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
            RoutePaintMode::Solved,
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
    Ok(Some(CompactRouteGeometry { bounds, tips }))
}

#[cfg(test)]
mod tests;
