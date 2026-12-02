//! Project graph geometry into the current SVG root's coordinate system exactly once.

use super::edge_paint_error;
use super::*;
use crate::graph::AxisRoutes;
use merman_render_core::{
    graph_layout::contour,
    route_paint,
    route_paint::RoutePaintWork,
    route_types::{Endpoint, RoutePoint},
    theme_svg::edge_label_background::backplate_footprint,
};
use rustc_hash::FxHashSet;
use std::borrow::Cow;

fn obstacles(
    ctx: &FlowchartRenderCtx<'_>,
    work: RoutePaintWork<'_>,
) -> Result<Vec<(kurbo::Rect, route_paint::ObstacleOwner)>> {
    use route_paint::ObstacleOwner;

    let layout = ctx.layout;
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
    let swimlane_backing = ctx
        .swimlane_direction
        .map(|_| super::super::swimlane::label_backing(ctx));
    boxes.extend(layout.nodes.iter().enumerate().map(|(index, node)| {
        (
            kurbo::Rect::from_center_size((node.x, node.y), (node.width, node.height)),
            ObstacleOwner::Node(index as u32),
        )
    }));
    boxes.extend(layout.clusters.iter().enumerate().map(|(index, group)| {
        (
            label_box(&group.title_label),
            ObstacleOwner::GroupTitle(index as u32),
        )
    }));
    boxes.extend(
        super::super::types::FlowchartLayoutEdgeRef::in_layout_order(layout).filter_map(
            |(key, edge)| {
                edge.label().map(|label| {
                    let bounds = label_box(label);
                    (
                        swimlane_backing.map_or(bounds, |backing| backing.footprint(bounds)),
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
            let (Some(Some(route)), Some(source), [first, .., last]) = (
                axis.routes.get(index),
                ctx.model.edges.get(index),
                edge.points(),
            ) else {
                continue;
            };
            let marks = ctx.marker_metrics(key, source)?;
            let Some((&(start_axis, start_kind), &(end_axis, end_kind))) =
                route.knots.first().zip(route.knots.last())
            else {
                continue;
            };
            for (endpoint, point, side, marker) in [
                (
                    route.endpoints.0,
                    RoutePoint {
                        x: first.x,
                        y: first.y,
                        axis: start_axis,
                        kind: start_kind,
                    },
                    route.ports.0,
                    marks.0,
                ),
                (
                    route.endpoints.1,
                    RoutePoint {
                        x: last.x,
                        y: last.y,
                        axis: end_axis,
                        kind: end_kind,
                    },
                    route.ports.1,
                    marks.1,
                ),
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
    let center = |x, y| merman_render_core::LayoutPoint {
        x: x + ctx.tx - origin_x,
        y: y + ctx.ty - origin_y,
    };
    let group_contour = |id: u32| {
        let group = ctx.layout.clusters.get(id as usize)?;
        let radius = super::super::cluster_geometry::cluster_container_radius(
            ctx,
            group.width,
            group.height,
        );
        Some((
            contour::ShapePortProfile::rounded_rectangle(group.width, group.height, radius, radius),
            center(group.x, group.y),
        ))
    };
    let terminal = |endpoint, side, port, next| {
        Some(match endpoint {
            Endpoint::Node(id) => {
                let node = ctx.layout.nodes.get(id as usize)?;
                (
                    Cow::Borrowed(axis.nodes.get(id as usize)?),
                    center(node.x, node.y),
                    side,
                )
            }
            Endpoint::Group(id) => {
                let (profile, center) = group_contour(id)?;
                (
                    Cow::Owned(profile),
                    center,
                    route_paint::group_lead_side(side, port, next),
                )
            }
        })
    };
    let last = points.len() - 1;
    let box_contacts = (points[0], points[last]);
    let (source_profile, source_center, source_lead) =
        terminal(route.endpoints.0, route.ports.0, points[0], points[1]).ok_or_else(invalid)?;
    let (target_profile, target_center, target_lead) = terminal(
        route.endpoints.1,
        route.ports.1,
        points[last],
        points[last - 1],
    )
    .ok_or_else(invalid)?;
    contour::inset_endpoints(
        points,
        (&source_profile, &source_center, route.ports.0),
        (&target_profile, &target_center, route.ports.1),
    );
    work.charge(stitches.len())?;
    for stitch in stitches {
        let (profile, center) = group_contour(stitch.group).ok_or_else(invalid)?;
        let port = points.get_mut(stitch.point).ok_or_else(invalid)?;
        *port = profile.contact(&center, stitch.side, *port);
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
        && stroke_outset.is_some_and(|outset| route.corridor_clearance > outset)
        && (points[0], points[last]) == box_contacts
        && stitches.is_empty()
        && !work.may_use_rounded_crossbar(points, sides, markers, scratch)?
    {
        None
    } else {
        let layout_contact = |index: usize| RoutePoint {
            x: solved_points[index].x,
            y: solved_points[index].y,
            ..points[index]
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
                .with_terminal_contacts((layout_contact(0), layout_contact(last)))
                .with_label_bounds(solved.label().map(|label| {
                    let bounds = kurbo::Rect::from_center_size(
                        (label.x + ctx.tx - origin_x, label.y + ctx.ty - origin_y),
                        (label.width, label.height),
                    );
                    if ctx.swimlane_direction.is_some() {
                        super::super::swimlane::label_backing(ctx).footprint(bounds)
                    } else {
                        ctx.native.map_or(bounds, |native| {
                            backplate_footprint(bounds, native.edge_label_backing_mode())
                        })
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
        .paint_solved_svg_metered(&mut scratch.canonical_paint, paint)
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
    mut write: impl FnMut(route_paint::RouteCommand, &mut Vec<T>) -> Result<()>,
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
        .paint_solved_commands_metered(&mut scratch.canonical_paint, commands, &mut write, paint)
        .map_err(|error| match error {
            route_paint::RouteCommandError::Geometry(error) => {
                paint.map_error(error, Some(&request.edge.id))
            }
            route_paint::RouteCommandError::Sink(error) => error,
        })?;
    Ok(Some(CompactRouteGeometry { bounds, tips }))
}
