//! Assemble scope legs into final routes and translate the drawing to its origin.

use super::*;

pub(super) fn copy_points(
    points: &[RoutePoint],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<RoutePoint>> {
    let mut out = reserve_batch(points.len(), work)?;
    out.extend_from_slice(points);
    Ok(out)
}

pub(super) fn knot(at: Point, axis: Axis) -> RoutePoint {
    RoutePoint::new(at.x, at.y, axis)
}

pub(super) fn position(at: RoutePoint) -> Point {
    Point { x: at.x, y: at.y }
}

pub(super) fn add_point(points: &mut Vec<RoutePoint>, mut next: RoutePoint) {
    if let Some(last) = points.last_mut() {
        if position(*last) == position(next) {
            return;
        }
        next.axis = if last.x == next.x {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        if points.len() == 1 {
            points[0].axis = next.axis;
        }
    }
    points.push(next);
}

pub(super) fn with_contacts(
    middle: &[RoutePoint],
    [from, to]: [RoutePoint; 2],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<RoutePoint>> {
    let point_count = middle
        .len()
        .checked_add(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(point_count)?;
    let mut points = reserved(point_count)?;
    add_point(&mut points, from);
    for &p in middle {
        add_point(&mut points, p);
    }
    add_point(&mut points, to);
    Ok(points)
}

pub(super) fn normalize(
    graph: &Graph,
    drawing: &mut LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let mut extent: Option<Bounds> = None;
    let mut include = |b| extent = Some(extent.map_or(b, |e| e.union(b)));
    for r in drawing
        .nodes
        .iter()
        .copied()
        .chain(drawing.groups.iter().map(|g| g.rect))
    {
        work.visit(1)?;
        include(Bounds::of(r));
    }
    for (edge, spec) in drawing.edges.iter().zip(&graph.edges) {
        work.visit(edge.points.len() + 1)?;
        for &k in &edge.points {
            include(Bounds::between(position(k), position(k)));
        }
        for (c, s) in [
            (edge.label_center, spec.label),
            (edge.start_label_center, spec.start_label),
            (edge.end_label_center, spec.end_label),
        ] {
            if let (Some(c), Some(s)) = (c, s) {
                include(Bounds::centered(c, s));
            }
        }
    }
    let Some(extent) = extent else {
        return Ok(Point::default());
    };
    let origin = [extent.x[0], extent.y[0]];
    let shift = |x: &mut f64, y: &mut f64| {
        *x -= origin[0];
        *y -= origin[1];
    };
    for n in &mut drawing.nodes {
        work.visit(1)?;
        shift(&mut n.x, &mut n.y);
    }
    for g in &mut drawing.groups {
        work.visit(1)?;
        shift(&mut g.rect.x, &mut g.rect.y);
        if let Some(t) = &mut g.title_center {
            shift(&mut t.x, &mut t.y);
        }
    }
    for e in &mut drawing.edges {
        work.visit(e.points.len() + 1)?;
        for k in &mut e.points {
            shift(&mut k.x, &mut k.y);
        }
        for c in [
            &mut e.label_center,
            &mut e.start_label_center,
            &mut e.end_label_center,
        ]
        .into_iter()
        .flatten()
        {
            shift(&mut c.x, &mut c.y);
        }
    }
    drawing.bounds = Size {
        width: extent.x[1] - origin[0],
        height: extent.y[1] - origin[1],
    };
    Ok(point(origin))
}

pub(super) struct Stitched {
    pub(super) routes: Vec<EdgeGeometry>,
    pub(super) stitches: Vec<BorderStitch>,
    pub(super) junction_wires: Vec<JunctionWires>,
}

pub(super) fn assemble(
    ctx: &Routing<'_>,
    plan: &Plan,
    mut routed: Vec<Vec<Vec<RoutePoint>>>,
    edges: &[ProjectedPorts],
    has_captions: bool,
    gutters: &mut Gutters<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Stitched> {
    let hierarchy = ctx.hierarchy;
    let card_grid = ctx.card_profile.is_some();
    let native_cards = ctx.native_cards();
    let mut routes = reserve_batch(edges.len(), work)?;
    let mut stitches = Vec::new();
    let mut occupancy = ScopeOccupancy::new(plan.track_spacing, true);
    for (index, (steps, &(_, sides))) in plan.paths.iter().zip(edges).enumerate() {
        work.visit(1)?;
        let mut points = Vec::<RoutePoint>::new();
        for step in steps {
            let route = &routed[step.scope][step.index];
            let mut first = 0;
            work.charge(route.len())?;
            points
                .try_reserve(route.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            if let Some(prev) = points.last() {
                if Some(position(*prev)) != route.first().copied().map(position) {
                    return Err(LayoutError::InvalidInput("discontinuous grid group route"));
                }
                let site = plan.sites[plan.scopes[step.scope][step.index].from.site];
                push(
                    &mut stitches,
                    BorderStitch {
                        edge: EdgeId(index as u32),
                        point: crate::work::count_u32(points.len() - 1)?,
                        group: GroupId((site.owner - hierarchy.node_count) as u32),
                        side: site.side,
                    },
                )?;
                first = 1;
            }
            points.extend_from_slice(&route[first..]);
        }
        if native_cards {
            let fixed_loop = match steps.as_slice() {
                [step] => same_loop_contact(&plan.scopes[step.scope][step.index], &plan.sites),
                _ => None,
            };
            let check = fixed_loop.map_or(TrackCheck::Full(&points), |contact| {
                TrackCheck::Loop(&points, contact)
            });
            if let Clearance::Track(conflict) = occupancy.probe(None, check, None, work)? {
                // A straight shaft can be split across a stitch. Reflow where its
                // overlapping interval lies, even when neither split leg was long enough
                // to contest a lane by itself.
                for step in steps {
                    let part = &routed[step.scope][step.index];
                    work.visit(part.len())?;
                    let belongs = part.windows(2).any(|pair| {
                        OrthoSegment::between(pair[0], pair[1]).is_some_and(|run| {
                            run.axis == conflict.axis
                                && run.fixed == conflict.fixed
                                && conflict.min.midpoint(conflict.max) >= run.min
                                && conflict.min.midpoint(conflict.max) <= run.max
                        })
                    });
                    if belongs {
                        gutters.congested(step.scope, plan.scopes[step.scope].len());
                        break;
                    }
                }
                return Err(NO_CARD_LANE);
            }
            let mut transaction = occupancy.transaction();
            transaction.stage_route(
                RouteClaim::Stitched(&points),
                fixed_loop.map_or(TrackClaim::Full, TrackClaim::SharedLoop),
            );
            transaction.commit(work)?;
        }
        routes.push(EdgeGeometry {
            points,
            ports: (sides[0], sides[1]),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        });
    }
    work.charge(plan.junction_wires.len())?;
    let mut junction_wires = reserved(plan.junction_wires.len())?;
    for &(edge, slots) in &plan.junction_wires {
        work.visit(1)?;
        junction_wires.push(JunctionWires {
            edge,
            points: slots.map(|s| {
                s.map_or_else(Vec::new, |s| std::mem::take(&mut routed[s.scope][s.index]))
            }),
        });
    }
    drop(routed);
    if has_captions {
        captions::place(ctx, plan, &mut routes, &junction_wires, card_grid, work)?;
    }
    Ok(Stitched {
        routes,
        stitches,
        junction_wires,
    })
}
