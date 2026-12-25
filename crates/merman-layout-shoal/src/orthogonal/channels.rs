//! Separate coincident parallel legs without moving their neighbors' fixed knots.

use super::*;

const MAX_CHANNEL_ROUTES: usize = 32;

#[derive(Clone, Copy)]
struct Leg {
    edge: usize,
    at: usize,
    line: OrthoSegment,
}

struct Lane {
    leg: Leg,
    approach: [RoutePoint; 2],
    room: [f64; 2],
}

pub(super) struct Scene<'a> {
    pub(super) router: &'a OrthoRouter,
    pub(super) graph: &'a Graph,
    pub(super) drawing: &'a LayoutOutput,
    pub(super) bounds: Rect,
    pub(super) spacing: f64,
    pub(super) pinned_knots: &'a [(usize, usize)],
    pub(super) respect_groups: bool,
}

impl Scene<'_> {
    fn is_pinned_leg(&self, edge: usize, at: usize, line: OrthoSegment, route_len: usize) -> bool {
        if !self.pinned_knots.is_empty()
            && (self.pinned_knots.binary_search(&(edge, at)).is_ok()
                || self.pinned_knots.binary_search(&(edge, at + 1)).is_ok())
        {
            return true;
        }
        let spec = &self.graph.edges[edge];
        if (spec.start_label.is_some() && at == 1)
            || (spec.end_label.is_some() && at + 3 == route_len)
        {
            return true;
        }
        if let (Some(size), Some(center)) = (spec.label, self.drawing.edges[edge].label_center) {
            let label_bounds = Bounds::of(label(center, size)).pad(4.0);
            let leg_bounds = match line.axis {
                Axis::Horizontal => Bounds {
                    x: [line.min, line.max],
                    y: [line.fixed, line.fixed],
                },
                Axis::Vertical => Bounds {
                    x: [line.fixed, line.fixed],
                    y: [line.min, line.max],
                },
            };
            if leg_bounds.overlaps(label_bounds) {
                return true;
            }
        }
        false
    }

    pub(super) fn nudge(
        &self,
        edges: &[usize],
        routes: &mut Routes<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<u64> {
        if self.spacing <= 0.0 || edges.len() < 2 {
            return Ok(0);
        }
        let mut legs = Vec::new();
        for &edge in edges {
            let route_len = routes.points(edge).len();
            for (from, joint) in routes.projections[edge]
                .legs
                .as_slice()
                .windows(3)
                .enumerate()
            {
                work.visit(1)?;
                if let [
                    ProjectedLeg::Orthogonal(b),
                    ProjectedLeg::Orthogonal(line),
                    ProjectedLeg::Orthogonal(a),
                ] = *joint
                    && b.axis != line.axis
                    && a.axis != line.axis
                    && !self.is_pinned_leg(edge, from + 1, line, route_len)
                {
                    push(
                        &mut legs,
                        Leg {
                            edge,
                            at: from + 1,
                            line,
                        },
                    )?;
                }
            }
        }
        work.charge_sort(legs.len())?;
        legs.sort_unstable_by(|a, b| {
            (a.line.axis == Axis::Vertical)
                .cmp(&(b.line.axis == Axis::Vertical))
                .then_with(|| a.line.fixed.total_cmp(&b.line.fixed))
                .then_with(|| a.line.min.total_cmp(&b.line.min))
                .then(a.edge.cmp(&b.edge))
                .then(a.at.cmp(&b.at))
        });
        work.check()?;
        let mut removed = 0;
        for track in
            legs.chunk_by(|a, b| a.line.axis == b.line.axis && a.line.fixed == b.line.fixed)
        {
            let mut first = 0;
            while first < track.len() {
                let (mut end, mut extent) = (first + 1, track[first].line.max);
                while end < track.len() && track[end].line.min < extent {
                    work.visit(1)?;
                    extent = extent.max(track[end].line.max);
                    end += 1;
                }
                if (2..=MAX_CHANNEL_ROUTES).contains(&(end - first)) {
                    removed += self.spread(&track[first..end], routes, work)?;
                }
                first = end;
            }
        }
        Ok(removed)
    }

    fn spread(
        &self,
        legs: &[Leg],
        routes: &mut Routes<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<u64> {
        let mut lanes = reserved(legs.len())?;
        let mut common = [f64::NEG_INFINITY, f64::INFINITY];
        for &leg in legs {
            work.visit(lanes.len() + 1)?;
            if lanes.iter().any(|l: &Lane| l.leg.edge == leg.edge) {
                return Ok(0);
            }
            let Some(lane) = self.lane(leg, routes, work)? else {
                return Ok(0);
            };
            common = [common[0].max(lane.room[0]), common[1].min(lane.room[1])];
            lanes.push(lane);
        }
        let Some(order) = order(&lanes, work)? else {
            return Ok(0);
        };
        let shaft = |lane: usize| self.graph.edges[lanes[lane].leg.edge].shaft_width;
        let gaps = |pair: &[usize]| shaft(pair[0]) * 0.5 + shaft(pair[1]) * 0.5;
        work.visit(order.len())?;
        let ink_width: f64 = order.windows(2).map(gaps).sum();
        let intervals = (lanes.len() - 1) as f64;
        let room = common[1] - common[0];
        let pitch = if ink_width > 0.0 {
            // A smaller shift would separate the centerlines while leaving overlapping ink.
            if self.spacing * intervals + ink_width > room {
                return Ok(0);
            }
            self.spacing
        } else {
            self.spacing.min(room / intervals)
        };
        if !pitch.is_finite() || pitch <= 0.0 {
            return Ok(0);
        }
        let width = pitch * intervals + ink_width;
        let start = (legs[0].line.fixed - width * 0.5)
            .max(common[0])
            .min((common[1] - width).max(common[0]));
        let (mut last, mut proposed) = (f64::NEG_INFINITY, reserved(lanes.len())?);
        let mut offset = 0.0;
        for (rank, &id) in order.iter().enumerate() {
            work.visit(1)?;
            if rank > 0 {
                offset += gaps(&order[rank - 1..=rank]);
            }
            let lane = &lanes[id];
            let target = (rank as f64).mul_add(pitch, start + offset).min(common[1]);
            if target <= last {
                return Ok(0);
            }
            last = target;
            let Some(points) = self.shift(lane, target, routes, work)? else {
                return Ok(0);
            };
            proposed.push((lane.leg.edge, Candidate::new(points, work)?));
        }
        work.charge_sort(proposed.len())?;
        proposed.sort_unstable_by_key(|(edge, _)| *edge);
        work.check()?;
        let (before, after) = self.conflicts(&proposed, routes, work)?;
        if after.0 <= before.0 && after.1 < before.1 {
            for (edge, candidate) in proposed {
                routes.replace(edge, candidate, work)?;
            }
            return Ok(before.0 - after.0);
        }
        Ok(0)
    }

    fn lane(
        &self,
        leg: Leg,
        routes: &Routes<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Lane>> {
        let route = routes.points(leg.edge);
        let (before, after) = (route[leg.at - 1], route[leg.at + 2]);
        let [
            ProjectedLeg::Orthogonal(inc),
            ProjectedLeg::Orthogonal(line),
            ProjectedLeg::Orthogonal(out),
        ] = routes.projections[leg.edge].legs.as_slice()[leg.at - 1..leg.at + 2]
        else {
            return Ok(None);
        };
        if line != leg.line || inc.axis == line.axis || out.axis == line.axis {
            return Ok(None);
        }
        let Some(mut room) = self.router.channel(leg.line, Some(self.bounds), work)? else {
            return Ok(None);
        };
        let spec = &self.graph.edges[leg.edge];
        let [start, end] = spec.marker_runways();
        let first = (leg.at == 1).then_some(start);
        let last = (leg.at + 3 == route.len()).then_some(end);
        for (joint, terminal) in [(before, first), (after, last)] {
            let at = across(leg.line.axis, joint);
            let lead = terminal.map_or(0.0, |runway| runway.max(MIN_MARKER_LEAD));
            if at < leg.line.fixed {
                room[0] = room[0].max((at + lead).max(at.next_up()));
            } else {
                room[1] = room[1].min((at - lead).min(at.next_down()));
            }
        }
        if self.respect_groups {
            let margin = self.spacing * 0.5;
            for group in &self.drawing.groups {
                work.visit(1)?;
                let (g_along, g_across) = match leg.line.axis {
                    Axis::Horizontal => (
                        [group.rect.x, group.rect.x + group.rect.width],
                        [group.rect.y, group.rect.y + group.rect.height],
                    ),
                    Axis::Vertical => (
                        [group.rect.y, group.rect.y + group.rect.height],
                        [group.rect.x, group.rect.x + group.rect.width],
                    ),
                };
                if leg.line.max <= g_along[0] + 1e-6 || leg.line.min >= g_along[1] - 1e-6 {
                    continue;
                }
                if (leg.line.fixed - g_across[0]).abs() <= 1e-6
                    || (leg.line.fixed - g_across[1]).abs() <= 1e-6
                {
                    return Ok(None);
                }
                if leg.line.fixed > g_across[0] && leg.line.fixed < g_across[1] {
                    room[0] = room[0].max(g_across[0] + margin);
                    room[1] = room[1].min(g_across[1] - margin);
                } else if leg.line.fixed < g_across[0] {
                    room[1] = room[1].min(g_across[0] - margin);
                } else {
                    room[0] = room[0].max(g_across[1] + margin);
                }
            }
        }
        Ok((room[0] <= room[1]).then_some(Lane {
            leg,
            approach: [before, after],
            room,
        }))
    }

    fn shift(
        &self,
        lane: &Lane,
        target: f64,
        routes: &Routes<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let Leg { edge, at, line } = lane.leg;
        let route = routes.points(edge);
        for (i, approach) in (at..at + 2).zip(lane.approach) {
            let (old, new) = (route[i], shifted(line.axis, route[i], target));
            if (target - across(line.axis, approach)).abs()
                > (line.fixed - across(line.axis, approach)).abs()
                && let Some(ext) = OrthoSegment::between(old, new)
                && self.router.channel(ext, Some(self.bounds), work)?.is_none()
            {
                return Ok(None);
            }
        }
        work.charge(route.len())?;
        let mut output = reserved(route.len())?;
        output.extend_from_slice(route);
        output[at] = shifted(line.axis, output[at], target);
        output[at + 1] = shifted(line.axis, output[at + 1], target);
        Ok(extent_preserved(route, &output, root_bounds(self.drawing), work)?.then_some(output))
    }

    fn conflicts(
        &self,
        proposed: &[(usize, Candidate)],
        routes: &Routes<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<((u64, usize), (u64, usize))> {
        let (mut before, mut after) = ((0, 0), (0, 0));
        let add = |acc: &mut (u64, usize),
                   a: (Bounds, RouteView<'_>),
                   b: (Bounds, RouteView<'_>),
                   work: &mut Work<'_>|
         -> LayoutResult<()> {
            if a.0.overlaps(b.0) {
                let (c, o) = intersections(a.1, b.1, work)?;
                acc.0 += c;
                acc.1 += o;
            }
            Ok(())
        };
        for &(edge, ref cand) in proposed {
            let cur = (routes.edge_bounds[edge], routes.view(edge));
            routes.visit_overlaps(cur.0.union(cand.bounds), work, |other, work| {
                if proposed
                    .binary_search_by_key(&other, |&(id, _)| id)
                    .is_err()
                {
                    let peer = (routes.edge_bounds[other], routes.view(other));
                    add(&mut before, cur, peer, work)?;
                    add(&mut after, (cand.bounds, cand.view()), peer, work)?;
                }
                Ok(())
            })?;
        }
        for (i, &(e1, ref c1)) in proposed.iter().enumerate() {
            let cur1 = (routes.edge_bounds[e1], routes.view(e1));
            for &(e2, ref c2) in &proposed[i + 1..] {
                work.visit(1)?;
                add(
                    &mut before,
                    cur1,
                    (routes.edge_bounds[e2], routes.view(e2)),
                    work,
                )?;
                add(
                    &mut after,
                    (c1.bounds, c1.view()),
                    (c2.bounds, c2.view()),
                    work,
                )?;
            }
        }
        Ok((before, after))
    }
}

fn across(axis: Axis, p: RoutePoint) -> f64 {
    if axis == Axis::Horizontal { p.y } else { p.x }
}

fn along(axis: Axis, p: RoutePoint) -> f64 {
    if axis == Axis::Horizontal { p.x } else { p.y }
}

fn shifted(axis: Axis, p: RoutePoint, fixed: f64) -> RoutePoint {
    if axis == Axis::Horizontal {
        RoutePoint { y: fixed, ..p }
    } else {
        RoutePoint { x: fixed, ..p }
    }
}

fn order(lanes: &[Lane], work: &mut Work<'_>) -> LayoutResult<Option<Vec<usize>>> {
    let n = lanes.len();
    let (mut precedes, mut incoming) = (filled(n, 0u32)?, filled(n, 0u32)?);
    for (a, lane) in lanes.iter().enumerate() {
        let line = lane.leg.line;
        for (b, peer) in lanes.iter().enumerate().filter(|(b, _)| *b != a) {
            for joint in lane.approach {
                work.visit(1)?;
                let at = along(line.axis, joint);
                if peer.leg.line.min < at && at < peer.leg.line.max {
                    let (from, to) = if across(line.axis, joint) < line.fixed {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    let bit = 1 << to;
                    if precedes[from] & bit == 0 {
                        precedes[from] |= bit;
                        incoming[to] += 1;
                    }
                }
            }
        }
    }
    let (mut order, mut taken) = (reserved(n)?, 0u32);
    for _ in 0..n {
        work.visit(n)?;
        let Some(next) = (0..n)
            .filter(|&i| taken & (1 << i) == 0 && incoming[i] == 0)
            .min_by_key(|&i| {
                let lane = &lanes[i];
                let down = lane
                    .approach
                    .into_iter()
                    .filter(|&p| across(lane.leg.line.axis, p) > lane.leg.line.fixed)
                    .count();
                (down, lane.leg.edge, lane.leg.at)
            })
        else {
            return Ok(None);
        };
        taken |= 1 << next;
        order.push(next);
        let mut children = precedes[next];
        while children != 0 {
            work.visit(1)?;
            incoming[children.trailing_zeros() as usize] -= 1;
            children &= children - 1;
        }
    }
    Ok(Some(order))
}
