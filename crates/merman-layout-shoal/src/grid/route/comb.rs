//! A scope containing a standalone fan can share a guarded crossbar.

use super::*;
use crate::MIN_MARKER_LEAD;
use crate::ortho::comb::{Comb, MIN_DEGREE};

pub(super) fn plan(
    context: &Routing<'_>,
    plan: &Plan,
    origin: Point,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<(usize, Vec<RoutePoint>)>> {
    match work.compare(|trial| {
        let mut edits = Vec::new();
        for (scope, parts) in plan.scopes.iter().enumerate() {
            trial.visit(1)?;
            if let Some(branches) = route_fan(context, &plan.sites, parts, scope, origin, trial)? {
                trial.charge(parts.len())?;
                edits
                    .try_reserve(parts.len())
                    .map_err(|_| LayoutError::AllocationLimit)?;
                edits.extend(parts.iter().map(|p| p.edge).zip(branches));
            }
        }
        Ok(edits)
    }) {
        Ok(edits) => Ok(edits.unwrap_or_default()),
        Err(LayoutError::AllocationLimit | LayoutError::InvalidInput(_)) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn fan_lead(context: &Routing<'_>, site: Site, runway: f64) -> RoutePoint {
    let (mut lead, _) = context.lead(site, false);
    let (axis, sign) = normal(site.side);
    let s = sign as f64;
    let tip = [site.at.x, site.at.y][axis] * s;
    let travel = if axis == 0 { &mut lead.x } else { &mut lead.y };
    *travel = (*travel * s).max(tip + runway.max(MIN_MARKER_LEAD)) * s;
    lead
}

fn route_fan(
    ctx: &Routing<'_>,
    sites: &[Site],
    parts: &[Part],
    scope: usize,
    origin: Point,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Vec<RoutePoint>>>> {
    if parts.len() < MIN_DEGREE {
        return Ok(None);
    }
    let shift = |end: End| {
        let mut s = sites[end.site];
        s.at.x -= origin.x;
        s.at.y -= origin.y;
        s
    };
    let on_node = |s: Site| !s.inner && s.owner < ctx.hierarchy.node_count;
    let first = [parts[0].from, parts[0].to].map(shift);
    let Some(hub_end) = first.iter().position(|&s| {
        on_node(s) && s.marker == MarkerMetrics::default() && s.lane.degree == parts.len()
    }) else {
        return Ok(None);
    };
    let mut hub = first[hub_end];
    let (hub_side, leaf_side) = (hub.side, opposite(hub.side));
    let (axis, sign) = normal(hub_side);
    let depth = |p: RoutePoint| [p.x, p.y][axis] * sign as f64;
    let bounds = ctx.bounds(scope);
    let frame = Bounds::of(bounds);
    let [_, center, _] = ctx.seat(hub.owner, hub_side, false);
    work.charge(parts.len())?;
    let mut leaves = reserved(parts.len())?;
    let mut limit = f64::INFINITY;
    for part in parts {
        work.visit(1)?;
        let ends = [part.from, part.to];
        let [contact, leaf] = [ends[hub_end], ends[1 - hub_end]].map(shift);
        if contact.owner != hub.owner
            || contact.side != hub_side
            || contact.offset != hub.offset
            || !on_node(contact)
            || contact.marker != MarkerMetrics::default()
            || leaf.owner == hub.owner
            || leaf.side != leaf_side
            || !on_node(leaf)
            || part.labels.iter().any(Option::is_some)
        {
            return Ok(None);
        }
        if (cross(hub_side, contact.at) - center).abs() < (cross(hub_side, hub.at) - center).abs() {
            hub = contact;
        }
        let lead = fan_lead(
            ctx,
            leaf,
            ctx.graph.edges[part.edge].marker_runways()[1 - hub_end],
        );
        leaves.push((leaf, lead));
        limit = limit.min(depth(lead));
    }
    let lead = fan_lead(ctx, hub, 0.0);
    let start = depth(lead);
    let shelf = start.midpoint(limit);
    let corner = ctx.metrics.separation * 0.5;
    if (shelf - start).min(limit - shelf) < corner || !shelf.is_finite() {
        return Ok(None);
    }
    work.charge(leaves.len())?;
    let mut order = reserved(leaves.len())?;
    order.extend(0..leaves.len());
    let track = |id: usize| cross(leaf_side, leaves[id].0.at);
    work.sort(&mut order, |&a, &b| {
        track(a).total_cmp(&track(b)).then(a.cmp(&b))
    })?;
    work.visit(order.len())?;
    for pair in order.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let dist = track(b) - track(a);
        if dist <= 0.0 || dist < leaves[a].0.marker.width.midpoint(leaves[b].0.marker.width) {
            return Ok(None);
        }
    }
    let router = OrthoRouter::new(&ctx.walls(scope, work)?, ctx.metrics.separation, 0, work)?;
    let term_clear = |s: Site, l: RoutePoint, work: &mut Work<'_>| {
        let fp = Bounds::between(s.at, position(l)).union(Bounds::marker(s.at, s.side, s.marker));
        router.area_is_clear(fp, frame, Some(rect(ctx.drawing, s.owner)), work)
    };
    if !term_clear(hub, lead, work)? {
        return Ok(None);
    }
    let comb = Comb {
        travel: hub_side.axis(),
        shelf: shelf * sign as f64,
        corner,
    };
    work.charge(leaves.len())?;
    let mut routes = reserved(leaves.len())?;
    for (leaf, end) in leaves {
        let middle = dogleg(lead, end, comb.travel, comb.shelf);
        if !clear(&router, &middle, bounds, [hub_side, leaf_side], work)?
            || !term_clear(leaf, end, work)?
        {
            return Ok(None);
        }
        let Some(points) = comb.branch(hub.at, position(lead), leaf.at, hub_end == 1, work)? else {
            return Ok(None);
        };
        if !corners_are_clear(&router, &points, frame, work)? {
            return Ok(None);
        }
        routes.push(points);
    }
    Ok(Some(routes))
}

fn corners_are_clear(
    router: &OrthoRouter,
    points: &[RoutePoint],
    frame: Bounds,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(points.len())?;
    for c in points.windows(3) {
        if c[1].axis != c[2].axis
            && !router.area_is_clear(
                Bounds::between(position(c[0]), position(c[2])),
                frame,
                None,
                work,
            )?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn an_inside_halo_can_block_a_corner_with_clear_straight_legs() {
        let bounds = Rect {
            x: -20.0,
            y: -20.0,
            width: 100.0,
            height: 100.0,
        };
        let wall = Rect {
            x: 21.0,
            y: 8.0,
            width: 1.0,
            height: 1.0,
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let router = OrthoRouter::new(&[wall], 14.0, 0, &mut work).unwrap();
        let hub = RoutePoint::new(0.0, 0.0, Axis::Horizontal);
        let leaf = RoutePoint::new(60.0, 30.0, Axis::Horizontal);
        let middle = dogleg(hub, leaf, Axis::Horizontal, 30.0);
        assert!(
            clear(
                &router,
                &middle,
                bounds,
                [Side::Right, Side::Left],
                &mut work
            )
            .unwrap()
        );
        let comb = Comb {
            travel: Axis::Horizontal,
            shelf: 30.0,
            corner: 7.0,
        };
        let points = comb
            .branch(
                position(hub),
                position(hub),
                position(leaf),
                false,
                &mut work,
            )
            .unwrap()
            .unwrap();
        assert!(!corners_are_clear(&router, &points, Bounds::of(bounds), &mut work).unwrap());
    }
}
