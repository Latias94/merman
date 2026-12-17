//! Axis-tangent sweep geometry and sampled arc-length inversion for route captions.
use crate::{Axis, KnotKind, Point, RoutePoint, RoutingStyle, sweep_handle_fraction};

#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    pub(crate) at: Point,
    pub(crate) tangent: Point,
    pub(crate) fraction: f64,
    pub(crate) bend_room: f64,
}

pub(crate) const ARC_STEPS: usize = 12;
pub(crate) const OPTICAL_FRACTIONS: [f64; 11] = [
    0.5, 0.475, 0.525, 0.45, 0.55, 0.425, 0.575, 0.4, 0.6, 0.35, 0.65,
];
pub(crate) type ArcTable = [f64; ARC_STEPS + 1];

pub(crate) fn arc_samples(
    a: RoutePoint,
    b: RoutePoint,
    style: RoutingStyle,
) -> [f64; ARC_STEPS + 1] {
    sample_leg(a, b, style, |_, _| {})
}

pub(crate) fn sample_leg(
    a: RoutePoint,
    b: RoutePoint,
    style: RoutingStyle,
    mut segment: impl FnMut(Point, Point),
) -> ArcTable {
    let mut lengths = [0.0; ARC_STEPS + 1];
    let mut previous = Point { x: a.x, y: a.y };
    for i in 1..=ARC_STEPS {
        let t = i as f64 / ARC_STEPS as f64;
        let at = anchor(a, b, t, style, t).at;
        segment(previous, at);
        lengths[i] = lengths[i - 1] + (at.x - previous.x).hypot(at.y - previous.y);
        previous = at;
    }
    lengths
}

pub(crate) fn anchor(
    a: RoutePoint,
    b: RoutePoint,
    t: f64,
    style: RoutingStyle,
    fraction: f64,
) -> Anchor {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let straight_len = dx.hypot(dy);
    let (mut sx, mut sy) = (t, t);
    let (mut vx, mut vy) = (dx, dy);
    if dx != 0.0 && dy != 0.0 && style == RoutingStyle::Curved {
        let (across, along) = match b.axis {
            Axis::Vertical => (dx, dy),
            Axis::Horizontal => (dy, dx),
        };
        let ease = sweep_handle_fraction(across, along);
        let blend = t * t * (3.0 - 2.0 * t);
        let slope = 6.0 * t * (1.0 - t);
        let run = blend + ease * 3.0 * t * (1.0 - t) * (1.0 - 2.0 * t);
        let tangent = slope + ease * (3.0 - 3.0 * slope);
        let shoulder = if a.kind == KnotKind::ContourDeparture {
            (0.35 * ease * along.abs() / across.abs()).min(0.25)
        } else {
            0.0
        };
        let side = blend + 3.0 * shoulder * t * (1.0 - t).powi(2);
        let side_tangent = slope + 3.0 * shoulder * (1.0 - t) * (1.0 - 3.0 * t);
        match b.axis {
            Axis::Vertical => (sx, sy, vx, vy) = (side, run, dx * side_tangent, dy * tangent),
            Axis::Horizontal => (sx, sy, vx, vy) = (run, side, dx * tangent, dy * side_tangent),
        }
    }
    let len = vx.hypot(vy);
    let tangent = if len > 0.0 && len.is_finite() {
        Point {
            x: vx / len,
            y: vy / len,
        }
    } else {
        Point {
            x: dx / straight_len,
            y: dy / straight_len,
        }
    };
    Anchor {
        at: Point {
            x: dx.mul_add(sx, a.x),
            y: dy.mul_add(sy, a.y),
        },
        tangent,
        fraction,
        bend_room: t.min(1.0 - t) * straight_len,
    }
}

pub(crate) fn parameter(arc: &ArcTable, distance: f64) -> f64 {
    let hi = arc.partition_point(|&at| at < distance).clamp(1, ARC_STEPS);
    let lo = hi - 1;
    let length = arc[hi] - arc[lo];
    (lo as f64
        + if length > 0.0 {
            (distance - arc[lo]) / length
        } else {
            0.0
        })
        / ARC_STEPS as f64
}
