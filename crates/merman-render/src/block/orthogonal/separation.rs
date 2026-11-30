//! Spread long parallel shafts when their bends have room to move.

use super::{
    Axis, EdgePlacement, OperationLayoutWorkControl, Point, Rect, Result, RoutePoint, RouteStyle,
    SolvedRequest, Spacing, Wall, WallSearch, containment, intersects, knot_point, minimum_pitch,
    parallel_spacing, rect_bounds,
};
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use std::ops::ControlFlow;

#[derive(Clone, Copy)]
struct Leg {
    axis: Axis,
    fixed: f64,
    span: [f64; 2],
}

impl Leg {
    fn between(a: Point, b: Point) -> Option<Self> {
        let (axis, fixed, x, y) = match (a.x == b.x, a.y == b.y) {
            (false, true) => (Axis::Horizontal, a.y, a.x, b.x),
            (true, false) => (Axis::Vertical, a.x, a.y, b.y),
            _ => return None,
        };
        Some(Self {
            axis,
            fixed,
            span: [x.min(y), x.max(y)],
        })
    }

    fn visible_overlap(self, other: Self, radius: f64, gap: f64) -> f64 {
        if self.axis != other.axis || (self.fixed - other.fixed).abs() >= gap {
            return 0.0;
        }
        self.overlap(other) - 2.0 * radius
    }

    fn overlap(self, other: Self) -> f64 {
        self.span[1].min(other.span[1]) - self.span[0].max(other.span[0])
    }

    fn reduces_parallel_clearance(self, original: Self, other: Self, gap: f64) -> bool {
        let separation = (self.fixed - other.fixed).abs();
        if self.axis != other.axis || separation >= gap {
            return false;
        }
        let overlap = self.overlap(other);
        overlap > 0.0
            && (overlap > original.overlap(other)
                || separation < (original.fixed - other.fixed).abs())
    }

    fn meets(self, other: Self) -> bool {
        if self.axis == other.axis {
            self.fixed == other.fixed
                && self.span[0] <= other.span[1]
                && other.span[0] <= self.span[1]
        } else {
            (self.span[0]..=self.span[1]).contains(&other.fixed)
                && (other.span[0]..=other.span[1]).contains(&self.fixed)
        }
    }
}

#[derive(Clone, Copy)]
struct Shaft {
    edge: usize,
    knot: usize,
    envelope: Rect,
}

impl Shaft {
    fn points(self, solved: &[Option<SolvedRequest>]) -> [Point; 2] {
        let points = &solved[self.edge].as_ref().expect("indexed shaft").points;
        [points[self.knot], points[self.knot + 1]].map(knot_point)
    }
}

fn clear(
    shafts: &Bvh<Shaft>,
    region: Rect,
    blocks: impl Fn(Shaft) -> bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    Ok(shafts
        .visit(|entry| -> Result<_> {
            work.charge_adapter(1)?;
            Ok(match entry {
                BvhEntry::Node(Bounds {
                    x: [x0, x1],
                    y: [y0, y1],
                }) => ControlFlow::Continue(touches(region, Rect::new(x0, y0, x1, y1))),
                BvhEntry::Item(&shaft) if touches(region, shaft.envelope) && blocks(shaft) => {
                    ControlFlow::Break(())
                }
                BvhEntry::Item(_) => ControlFlow::Continue(true),
            })
        })?
        .is_continue())
}

pub(super) fn separate(
    solved: &mut [Option<SolvedRequest>],
    walls: &[Wall],
    (frames, bounds): (&[Rect], &[Rect]),
    (style, margin): (RouteStyle, f64),
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Bvh<Wall>>> {
    let radius = match style {
        RouteStyle::Rounded(radius) => radius,
        RouteStyle::Step | RouteStyle::StepBefore | RouteStyle::StepAfter => 0.0,
        _ => return Ok(None),
    };
    let gap = minimum_pitch(margin);
    let pitch = parallel_spacing(margin).max(gap);
    // Two rounded corners can consume up to two radii of straight track.
    let minimum_overlap = Spacing::default().corner_clearance;
    work.charge_adapter(solved.len())?;
    if !solved.iter().flatten().any(can_shift) {
        return Ok(None);
    }
    let mut entries = Vec::new();
    for (edge, route) in solved.iter().enumerate() {
        let Some(route) = route else { continue };
        for (knot, leg) in route.points.windows(2).enumerate() {
            work.charge_adapter(1)?;
            entries.push(Shaft {
                edge,
                knot,
                envelope: Rect::from_points(knot_point(leg[0]), knot_point(leg[1]))
                    .inflate(pitch, pitch),
            });
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    // Each bend can move once along each axis. The original envelopes therefore
    // stay valid while queries read the current coordinates of earlier shifts.
    let index = Bvh::build_controlled(entries, |s| rect_bounds(s.envelope), work)
        .map_err(|error| work.map_shoal_error(error))?;
    let mut wall_index = None;
    for edge in 0..solved.len() {
        let Some(route) = &solved[edge] else { continue };
        let placement = route.request.placement;
        if !can_shift(route) {
            continue;
        }
        let count = route.points.len();
        // Keep the physical contacts and both reserved runway anchors fixed.
        for knot in 2..count - 3 {
            work.charge_adapter(1)?;
            let route = solved[edge].as_ref().expect("indexed route");
            let [a, b, c, d] = &route.points[knot - 1..knot + 3] else {
                unreachable!()
            };
            if [b, c]
                .into_iter()
                .any(|point| point.kind != merman_layout_shoal::KnotKind::Free)
            {
                continue;
            }
            let [a, b, c, d] = [a, b, c, d].map(|point| knot_point(*point));
            let (Some(first), Some(bar), Some(last)) =
                (Leg::between(a, b), Leg::between(b, c), Leg::between(c, d))
            else {
                continue;
            };
            if first.axis == bar.axis
                || last.axis == bar.axis
                || bar.span[1] - bar.span[0] < minimum_overlap + 2.0 * radius
            {
                continue;
            }
            let area = Rect::from_points(b, c).inflate(gap, gap);
            if clear(
                &index,
                area,
                |other| {
                    other.edge != edge
                        && !same_endpoint(
                            placement,
                            solved[other.edge]
                                .as_ref()
                                .expect("indexed route")
                                .request
                                .placement,
                        )
                        && {
                            let [a, b] = other.points(solved);
                            Leg::between(a, b).is_some_and(|other| {
                                bar.visible_overlap(other, radius, gap) >= minimum_overlap
                            })
                        }
                },
                work,
            )? {
                continue;
            }

            let walls = match &wall_index {
                Some(index) => WallSearch::with_index(walls, index),
                None => WallSearch::with_index(
                    walls,
                    wall_index.insert(WallSearch::build(walls, work)?),
                ),
            }
            .with_exterior(placement, bounds);
            for offset in [-gap, gap, -pitch, pitch]
                .into_iter()
                .take(if gap == pitch { 2 } else { 4 })
            {
                let fixed = bar.fixed + offset;
                if fixed == bar.fixed || !fixed.is_finite() {
                    continue;
                }
                let across = |p: Point| {
                    if bar.axis == Axis::Horizontal {
                        p.y
                    } else {
                        p.x
                    }
                };
                let arm = |at: Point| {
                    let old = bar.fixed - across(at);
                    let new = fixed - across(at);
                    new.abs() >= old.abs().min(radius)
                        && new.is_sign_positive() == old.is_sign_positive()
                        && new != 0.0
                };
                if !arm(a) || !arm(d) {
                    continue;
                }
                let moved = [at(b, bar.axis, fixed), at(c, bar.axis, fixed)];
                let swept = Rect::from_points(b, moved[1]);
                if placement
                    .enclosure()
                    .is_some_and(|body| !containment::encloses(frames[body as usize], swept))
                    || !walls.clear(
                        swept,
                        margin,
                        |wall| intersects(swept, wall.rect.inflate(margin, margin)),
                        work,
                    )?
                {
                    continue;
                }
                let changed = [(a, moved[0]), (moved[0], moved[1]), (moved[1], d)]
                    .map(|(a, b)| Leg::between(a, b).expect("axis-preserving shift"));
                let originals = [first, bar, last];
                let ok = clear(
                    &index,
                    swept.inflate(gap, gap),
                    |other| {
                        if other.edge == edge && other.knot.abs_diff(knot) <= 1 {
                            return false;
                        }
                        let [u, v] = other.points(solved);
                        let Some(leg) = Leg::between(u, v) else {
                            return touches(swept, Rect::from_points(u, v));
                        };
                        changed.into_iter().zip(originals).enumerate().any(
                            |(i, (trial, original))| {
                                if other.edge == edge {
                                    let trial_knot = knot - 1 + i;
                                    return other.knot.abs_diff(trial_knot) > 1
                                        && (trial.meets(leg)
                                            || trial
                                                .reduces_parallel_clearance(original, leg, gap));
                                }
                                let overlap = trial.visible_overlap(leg, radius, gap);
                                (trial.axis != leg.axis && trial.meets(leg) && !original.meets(leg))
                                    || trial.reduces_parallel_clearance(original, leg, gap)
                                    || (overlap >= minimum_overlap
                                        && (i == 1
                                            || overlap
                                                > original.visible_overlap(leg, radius, gap)))
                            },
                        )
                    },
                    work,
                )?;
                if ok {
                    let points = &mut solved[edge].as_mut().expect("indexed route").points;
                    for (point, at) in points[knot..knot + 2].iter_mut().zip(moved) {
                        *point = RoutePoint {
                            x: at.x,
                            y: at.y,
                            ..*point
                        };
                    }
                    break;
                }
            }
        }
    }
    Ok(wall_index)
}

fn can_shift(route: &SolvedRequest) -> bool {
    !route.reserved_shaft && route.request.label.is_none() && route.points.len() >= 6
}

fn touches(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

fn at(p: Point, axis: Axis, fixed: f64) -> Point {
    match axis {
        Axis::Horizontal => Point { y: fixed, ..p },
        Axis::Vertical => Point { x: fixed, ..p },
    }
}

fn same_endpoint(a: EdgePlacement, b: EdgePlacement) -> bool {
    a.bodies.into_iter().any(|body| b.bodies.contains(&body))
}
