mod queue;
mod trails;

use queue::PriorityQueue;
use trails::TrailLookup;
pub(super) use trails::Trails;

use super::visibility::{Bounds, Grid};
use super::{OrthoRequest, OrthoSegment, OrthogonalSpan, at, axis_id, other_axis, project};
use crate::model::{Axis, Point, RoutePoint, Side};
use crate::work::{LayoutError, LayoutResult, Work, WorkError, push, reserved};

const BEND_COST: f64 = 40.0;
const AXES: [Axis; 2] = [Axis::Horizontal, Axis::Vertical];

pub(super) fn distance(a: Point, b: Point) -> f64 {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

fn turn(from: Option<Axis>, to: Option<Axis>) -> f64 {
    if matches!((from, to), (Some(a), Some(b)) if a != b) {
        BEND_COST
    } else {
        0.0
    }
}

pub(super) fn path_cost(
    path: &[RoutePoint],
    span: OrthogonalSpan,
    trails: &Trails,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    // Paths with a diagonal are direct polyline shortcuts.
    if let [a, b] = path
        && a.x != b.x
        && a.y != b.y
    {
        return Ok(distance(at(*a), at(*b)));
    }
    let mut cost = 0.0;
    let mut incoming = Some(span.start.1.axis());
    OrthoSegment::visit_merged(path, work, |leg, work| {
        cost +=
            leg.max - leg.min + turn(incoming, Some(leg.axis)) + trails.cost(leg, None, work)?;
        incoming = Some(leg.axis);
        Ok(())
    })?;
    Ok(cost + turn(incoming, Some(span.end.1.axis())))
}

fn lower_bound(from: Point, to: Point, incoming: Option<Axis>, outgoing: Option<Axis>) -> f64 {
    let bends = |first: Axis, last: Axis| {
        turn(incoming, Some(first)) + turn(Some(first), Some(last)) + turn(Some(last), outgoing)
    };
    let bend_cost = match (from.x == to.x, from.y == to.y) {
        (false, false) => {
            bends(Axis::Horizontal, Axis::Vertical).min(bends(Axis::Vertical, Axis::Horizontal))
        }
        (true, false) => bends(Axis::Vertical, Axis::Vertical),
        (false, true) => bends(Axis::Horizontal, Axis::Horizontal),
        (true, true) => 0.0,
    };
    distance(from, to) + bend_cost
}

fn leaves(side: Option<Side>, from: Point, toward: Point) -> bool {
    match side {
        Some(Side::Top) => from.x != toward.x || toward.y <= from.y,
        Some(Side::Right) => from.y != toward.y || toward.x >= from.x,
        Some(Side::Bottom) => from.x != toward.x || toward.y >= from.y,
        Some(Side::Left) => from.y != toward.y || toward.x <= from.x,
        None => true,
    }
}

pub(super) struct Goal {
    end: Point,
    rays: [OrthoSegment; 2],
    axis: Option<Axis>,
}

impl Goal {
    pub(super) fn new(end: Point, mut rays: [OrthoSegment; 2], side: Option<Side>) -> Self {
        if let Some(side) = side {
            let axis = side.axis();
            let ray = &mut rays[axis_id(axis)];
            let along = project(axis, end).0;
            match side {
                Side::Top | Side::Left => ray.max = along,
                Side::Right | Side::Bottom => ray.min = along,
            }
        }
        Self {
            end,
            rays,
            axis: side.map(Side::axis),
        }
    }

    pub(super) fn has_terminal_leg(&self) -> bool {
        self.rays.iter().any(|r| r.min < r.max)
    }

    pub(super) fn lower_bound(&self, from: Point, incoming: Option<Axis>) -> f64 {
        if from == self.end {
            return 0.0;
        }
        let mut best = f64::INFINITY;
        for ray in self.rays {
            if ray.min.partial_cmp(&ray.max) != Some(std::cmp::Ordering::Less) {
                continue;
            }
            let along = project(ray.axis, from).0.clamp(ray.min, ray.max);
            let join = match ray.axis {
                Axis::Horizontal => Point {
                    x: along,
                    y: ray.fixed,
                },
                Axis::Vertical => Point {
                    x: ray.fixed,
                    y: along,
                },
            };
            let prefix = if from == join {
                turn(incoming, Some(ray.axis))
            } else {
                lower_bound(from, join, incoming, Some(ray.axis))
            };
            best = best.min(prefix + distance(join, self.end) + turn(Some(ray.axis), self.axis));
        }
        best
    }
}

pub(super) struct Quick {
    via: Option<RoutePoint>,
    pub(super) cost: f64,
    pub(super) contested: bool,
}

impl Quick {
    pub(super) fn emit(&self, request: OrthoRequest) -> LayoutResult<Vec<RoutePoint>> {
        let mut points = reserved(4 + usize::from(self.via.is_some()))?;
        points.push(request.start);
        points.extend(self.via);
        points.push(request.end);
        Ok(points)
    }
}

pub(super) fn quick(
    request: OrthoRequest,
    rays: [[OrthoSegment; 2]; 2],
    trails: &Trails,
    require_separation: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Quick>> {
    let (a, b) = (at(request.start), at(request.end));
    let mut best: Option<Quick> = None;
    let mut candidate = |via: Option<Point>, first_axis: Axis| -> LayoutResult<()> {
        let (first_end, last_start) = (via.unwrap_or(b), via.unwrap_or(a));
        if !leaves(request.start_side, a, first_end) || !leaves(request.end_side, b, last_start) {
            return Ok(());
        }
        let first = rays[0][axis_id(first_axis)];
        let last_axis = if via.is_some() {
            other_axis(first_axis)
        } else {
            first_axis
        };
        let last = rays[1][axis_id(last_axis)];
        let (f_along, l_along) = (
            project(first_axis, first_end).0,
            project(last_axis, last_start).0,
        );
        if !(first.min..=first.max).contains(&f_along) || !(last.min..=last.max).contains(&l_along)
        {
            return Ok(());
        }
        let mut cost = distance(a, b)
            + turn(request.start_side.map(Side::axis), Some(first_axis))
            + turn(Some(first_axis), Some(last_axis))
            + turn(Some(last_axis), request.end_side.map(Side::axis));
        let mut contested = false;
        for (p, q) in [(a, first_end), (last_start, b)]
            .into_iter()
            .take(1 + usize::from(via.is_some()))
        {
            let leg = OrthoSegment::from_points(p, q).expect("nonzero orthogonal shortcut");
            if require_separation && trails.blocks(leg, work)? {
                return Ok(());
            }
            let tc = trails.cost(leg, None, work)?;
            contested |= tc > 0.0;
            cost += tc;
        }
        if cost.is_finite() && best.as_ref().is_none_or(|old| cost < old.cost) {
            best = Some(Quick {
                cost,
                contested,
                via: via.map(|p| RoutePoint::new(p.x, p.y, first_axis)),
            });
        }
        Ok(())
    };
    if let Some(leg) = OrthoSegment::from_points(a, b) {
        candidate(None, leg.axis)?;
    } else {
        candidate(Some(Point { x: a.x, y: b.y }), Axis::Vertical)?;
        candidate(Some(Point { x: b.x, y: a.y }), Axis::Horizontal)?;
    }
    Ok(best)
}

#[derive(Clone, Copy)]
struct Best {
    cost: f64,
    parent: Option<usize>,
    settled: bool,
    generation: usize,
}

const UNREACHED: Best = Best {
    cost: f64::INFINITY,
    parent: None,
    settled: false,
    generation: 0,
};

#[derive(Default)]
pub(super) struct Search {
    best: Vec<Best>,
    generation: usize,
    queue: PriorityQueue,
    chain: Vec<Point>,
    trail_lookup: TrailLookup,
}

impl Search {
    pub(super) fn route(
        &mut self,
        (grid, [source, target], search_bounds): (&Grid, [usize; 2], Option<Bounds>),
        request: OrthoRequest,
        goal: &Goal,
        trails: &Trails,
        (cutoff, mut remaining_expansions, separate): (f64, usize, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<(Vec<RoutePoint>, f64)>> {
        let states = grid
            .len()
            .checked_mul(2)
            .ok_or(WorkError::ArithmeticOverflow)?;
        self.begin_query(states, work)?;
        self.trail_lookup
            .prepare(trails, grid.lines.len(), states, work)?;
        let (first_axis, final_axis) = (request.start_side.map(Side::axis), goal.axis);
        let start = grid.node(source).at;
        self.queue
            .reset(goal.lower_bound(start, first_axis).to_bits());
        let (mut incumbent, mut target_state) = (f64::INFINITY, None);
        for axis in AXES {
            if first_axis.is_none_or(|expected| axis == expected) {
                let state = source * 2 + axis_id(axis);
                self.best[grid.node_index(source) * 2 + axis_id(axis)] = Best {
                    cost: 0.0,
                    generation: self.generation,
                    ..UNREACHED
                };
                self.queue.push(
                    (goal.lower_bound(start, Some(axis)).to_bits(), 0, state),
                    work,
                )?;
            }
        }
        while let Some((estimate, price, state)) = self.queue.pop(work)? {
            if f64::from_bits(estimate) >= cutoff || f64::from_bits(estimate) > incumbent {
                break;
            }
            let state_index = grid.node_index(state / 2) * 2 + state % 2;
            let best = self.best[state_index];
            if best.settled || best.cost.to_bits() != price {
                continue;
            }
            self.best[state_index].settled = true;
            let node = state / 2;
            if node == target {
                return Ok(Some((self.emit(state, grid, request, work)?, best.cost)));
            }
            if remaining_expansions == 0 {
                return target_state
                    .map(|s| self.emit(s, grid, request, work).map(|p| (p, incumbent)))
                    .transpose();
            }
            remaining_expansions -= 1;
            let incoming = AXES[state % 2];
            let current = grid.expand(node, work)?;
            let from = current.at;
            let parent = best.parent.map(|parent| parent / 2);
            for (direction, next) in current.neighbors() {
                if next == source || parent == Some(next) {
                    continue;
                }
                let axis = AXES[direction / 2];
                let next_state = next * 2 + axis_id(axis);
                let next_index = grid.node_index(next) * 2 + axis_id(axis);
                let destination = grid.node(next);
                let to = destination.at;
                if search_bounds.is_some_and(|window| !window.contains(to)) {
                    continue;
                }
                let prev = self.best[next_index];
                let prev = if prev.generation == self.generation {
                    prev
                } else {
                    UNREACHED
                };
                if prev.settled
                    || (node == source && !leaves(request.start_side, from, to))
                    || (next == target && !leaves(request.end_side, to, from))
                {
                    continue;
                }
                let leg = OrthoSegment::from_points(from, to)
                    .expect("adjacent visibility vertices are orthogonal");
                let mut price = best.cost + (leg.max - leg.min) + turn(Some(incoming), Some(axis));
                if next == target {
                    price += turn(Some(axis), final_axis);
                }
                let remaining = goal.lower_bound(to, Some(axis));
                if price >= prev.cost
                    || price + remaining >= cutoff
                    || price + remaining > incumbent
                {
                    continue;
                }
                let include = node != source && incoming == axis;
                let leg_key = grid.node_index(node.min(next)) * 2 + axis_id(axis);
                let Some(trail_cost) = self.trail_lookup.cost(
                    trails,
                    &grid.lines,
                    leg,
                    (leg_key, [&current, &destination]),
                    (include, separate),
                    work,
                )?
                else {
                    continue;
                };
                price += trail_cost;
                if price >= prev.cost {
                    continue;
                }
                let estimate = price + remaining;
                if estimate < cutoff && estimate <= incumbent {
                    if next == target {
                        incumbent = price;
                        target_state = Some(next_state);
                    }
                    self.best[next_index] = Best {
                        cost: price,
                        parent: Some(state),
                        settled: false,
                        generation: self.generation,
                    };
                    self.queue
                        .push((estimate.to_bits(), price.to_bits(), next_state), work)?;
                }
            }
        }
        Ok(None)
    }

    fn begin_query(&mut self, states: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let additional = states.saturating_sub(self.best.len());
        if additional > 0 {
            work.charge(additional)?;
            self.best
                .try_reserve(additional)
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.best.resize(states, UNREACHED);
        }
        Ok(())
    }

    fn emit(
        &mut self,
        mut state: usize,
        grid: &Grid,
        request: OrthoRequest,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<RoutePoint>> {
        self.chain.clear();
        loop {
            work.visit(1)?;
            push(&mut self.chain, grid.node(state / 2).at)?;
            let Some(parent) = self.best[grid.node_index(state / 2) * 2 + state % 2].parent else {
                break;
            };
            state = parent;
        }
        let mut points = reserved(self.chain.len().clamp(2, 8) + 2)?;
        points.push(request.start);
        for triple in self.chain.windows(3).rev() {
            work.visit(1)?;
            let (prev, p, next) = (triple[2], triple[1], triple[0]);
            let inc = OrthoSegment::from_points(prev, p).expect("path uses adjacent vertices");
            let out = OrthoSegment::from_points(p, next).expect("path uses adjacent vertices");
            if inc.axis != out.axis {
                push(&mut points, RoutePoint::new(p.x, p.y, inc.axis))?;
            }
        }
        push(&mut points, request.end)?;
        Ok(points)
    }
}
