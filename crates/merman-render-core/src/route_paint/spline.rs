//! D3-compatible cubic spline interpolation over canonical route knots.
//!
//! Mirrors `d3-shape` v3.x (`curveCardinal`, `curveMonotoneX`, `curveMonotoneY`,
//! `curveBumpX`, `curveBumpY`, `curveCatmullRom` with `alpha = 0.5`, and `curveNatural`)
//! while emitting typed segments through `route_paint`'s work-metered `Pen` and clearance
//! pipeline.

use super::{RouteCommandError, RoutePaintError, RoutePaintWork, SplineCurve};
use kurbo::Point;

#[derive(Debug, Clone, Copy)]
pub(super) enum SplineSegment {
    Line(Point),
    Cubic { c1: Point, c2: Point, end: Point },
}

pub(super) fn emit_spline<E>(
    spline: SplineCurve,
    points: &[Point],
    work: RoutePaintWork<'_>,
    mut emit: impl FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
) -> Result<(), RouteCommandError<E>> {
    if points.len() < 2 {
        return Ok(());
    }
    work.debit(points.len())?;
    match spline {
        SplineCurve::Cardinal => emit_cardinal(points, 0.0, &mut emit),
        SplineCurve::MonotoneX => emit_monotone(points, false, &mut emit),
        SplineCurve::MonotoneY => emit_monotone(points, true, &mut emit),
        SplineCurve::BumpX => emit_bump(points, false, &mut emit),
        SplineCurve::BumpY => emit_bump(points, true, &mut emit),
        SplineCurve::CatmullRom => emit_catmull_rom(points, 0.5, &mut emit),
        SplineCurve::Natural => emit_natural(points, work, &mut emit),
    }
}

fn swap_xy(p: Point) -> Point {
    Point::new(p.y, p.x)
}

fn emit_bump<E>(
    points: &[Point],
    vertical: bool,
    emit: &mut impl FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
) -> Result<(), RouteCommandError<E>> {
    let mut previous = points[0];
    for &point in &points[1..] {
        let (c1, c2) = if vertical {
            let mid = previous.y.midpoint(point.y);
            (Point::new(previous.x, mid), Point::new(point.x, mid))
        } else {
            let mid = previous.x.midpoint(point.x);
            (Point::new(mid, previous.y), Point::new(mid, point.y))
        };
        emit(SplineSegment::Cubic { c1, c2, end: point })?;
        previous = point;
    }
    Ok(())
}

fn emit_cardinal<E>(
    points: &[Point],
    tension: f64,
    emit: &mut impl FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
) -> Result<(), RouteCommandError<E>> {
    let k = (1.0 - tension) / 6.0;
    let mut emit_segment = |previous: Point, current: Point, next: Point, target: Point| {
        let c1 = Point::new(
            current.x + k * (next.x - previous.x),
            current.y + k * (next.y - previous.y),
        );
        let c2 = Point::new(
            next.x + k * (current.x - target.x),
            next.y + k * (current.y - target.y),
        );
        emit(SplineSegment::Cubic { c1, c2, end: next })
    };

    let mut point_state = 0u8;
    let mut p0 = Point::new(f64::NAN, f64::NAN);
    let mut p1 = Point::new(f64::NAN, f64::NAN);
    let mut p2 = Point::new(f64::NAN, f64::NAN);

    for &point in points {
        match point_state {
            0 => point_state = 1,
            1 => {
                point_state = 2;
                p1 = point;
            }
            2 => {
                point_state = 3;
                emit_segment(p0, p1, p2, point)?;
            }
            _ => {
                emit_segment(p0, p1, p2, point)?;
            }
        }
        p0 = p1;
        p1 = p2;
        p2 = point;
    }

    match point_state {
        2 => emit(SplineSegment::Line(p2))?,
        3 => emit_segment(p0, p1, p2, p1)?,
        _ => {}
    }
    Ok(())
}

fn emit_monotone<E>(
    points: &[Point],
    swap: bool,
    emit: &mut impl FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
) -> Result<(), RouteCommandError<E>> {
    fn sign(v: f64) -> f64 {
        if v < 0.0 { -1.0 } else { 1.0 }
    }

    fn slope3(p0: Point, p1: Point, p2: Point) -> f64 {
        let h0 = p1.x - p0.x;
        let h1 = p2.x - p1.x;
        let denom0 = if h0 != 0.0 {
            h0
        } else if h1 < 0.0 {
            -0.0
        } else {
            0.0
        };
        let denom1 = if h1 != 0.0 {
            h1
        } else if h0 < 0.0 {
            -0.0
        } else {
            0.0
        };
        let s0 = (p1.y - p0.y) / denom0;
        let s1 = (p2.y - p1.y) / denom1;
        let p = (s0 * h1 + s1 * h0) / (h0 + h1);
        let v = (sign(s0) + sign(s1)) * s0.abs().min(s1.abs()).min(0.5 * p.abs());
        if v.is_finite() { v } else { 0.0 }
    }

    fn slope2(p0: Point, p1: Point, t: f64) -> f64 {
        let h = p1.x - p0.x;
        if h != 0.0 {
            (3.0 * (p1.y - p0.y) / h - t) / 2.0
        } else {
            t
        }
    }

    let mut emit_hermite = |start: Point, end: Point, t0: f64, t1: f64| {
        let dx = (end.x - start.x) / 3.0;
        let mut c1 = Point::new(start.x + dx, start.y + dx * t0);
        let mut c2 = Point::new(end.x - dx, end.y - dx * t1);
        let mut target = end;
        if swap {
            c1 = swap_xy(c1);
            c2 = swap_xy(c2);
            target = swap_xy(target);
        }
        emit(SplineSegment::Cubic {
            c1,
            c2,
            end: target,
        })
    };

    let mut point_state = 0u8;
    let mut p0 = Point::new(f64::NAN, f64::NAN);
    let mut p1 = Point::new(f64::NAN, f64::NAN);
    let mut t0 = f64::NAN;

    for &raw in points {
        let point = if swap { swap_xy(raw) } else { raw };
        if point.x == p1.x && point.y == p1.y {
            continue;
        }
        let mut t1 = f64::NAN;
        match point_state {
            0 => point_state = 1,
            1 => point_state = 2,
            2 => {
                point_state = 3;
                t1 = slope3(p0, p1, point);
                let t0_local = slope2(p0, p1, t1);
                emit_hermite(p0, p1, t0_local, t1)?;
            }
            _ => {
                t1 = slope3(p0, p1, point);
                emit_hermite(p0, p1, t0, t1)?;
            }
        }
        p0 = p1;
        p1 = point;
        t0 = t1;
    }

    match point_state {
        2 => {
            let target = if swap { swap_xy(p1) } else { p1 };
            emit(SplineSegment::Line(target))?;
        }
        3 => {
            let t1 = slope2(p0, p1, t0);
            emit_hermite(p0, p1, t0, t1)?;
        }
        _ => {}
    }
    Ok(())
}

fn emit_catmull_rom<E>(
    points: &[Point],
    alpha: f64,
    emit: &mut impl FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
) -> Result<(), RouteCommandError<E>> {
    const EPSILON: f64 = 1e-12;

    let mut point_state = 0u8;
    let mut p0 = Point::new(f64::NAN, f64::NAN);
    let mut p1 = Point::new(f64::NAN, f64::NAN);
    let mut p2 = Point::new(f64::NAN, f64::NAN);
    let mut l01_a = 0.0_f64;
    let mut l12_a = 0.0_f64;
    let mut l23_a = 0.0_f64;
    let mut l01_2a = 0.0_f64;
    let mut l12_2a = 0.0_f64;
    let mut l23_2a = 0.0_f64;

    let emit_segment = |emit: &mut dyn FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
                        p0: Point,
                        p1: Point,
                        p2: Point,
                        target: Point,
                        (l01_a, l12_a, l23_a): (f64, f64, f64),
                        (l01_2a, l12_2a, l23_2a): (f64, f64, f64)|
     -> Result<(), RouteCommandError<E>> {
        let mut c1 = p1;
        let mut c2 = p2;
        if l01_a > EPSILON {
            let a = 2.0 * l01_2a + 3.0 * l01_a * l12_a + l12_2a;
            let n = 3.0 * l01_a * (l01_a + l12_a);
            if n != 0.0 && n.is_finite() {
                c1.x = (c1.x * a - p0.x * l12_2a + p2.x * l01_2a) / n;
                c1.y = (c1.y * a - p0.y * l12_2a + p2.y * l01_2a) / n;
            }
        }
        if l23_a > EPSILON {
            let b = 2.0 * l23_2a + 3.0 * l23_a * l12_a + l12_2a;
            let m = 3.0 * l23_a * (l23_a + l12_a);
            if m != 0.0 && m.is_finite() {
                c2.x = (c2.x * b + p1.x * l23_2a - target.x * l12_2a) / m;
                c2.y = (c2.y * b + p1.y * l23_2a - target.y * l12_2a) / m;
            }
        }
        emit(SplineSegment::Cubic { c1, c2, end: p2 })
    };

    for &point in points {
        if point_state != 0 {
            let dx = p2.x - point.x;
            let dy = p2.y - point.y;
            l23_2a = (dx * dx + dy * dy).powf(alpha);
            l23_a = l23_2a.sqrt();
        }
        match point_state {
            0 => point_state = 1,
            1 => point_state = 2,
            2 => {
                point_state = 3;
                emit_segment(
                    emit,
                    p0,
                    p1,
                    p2,
                    point,
                    (l01_a, l12_a, l23_a),
                    (l01_2a, l12_2a, l23_2a),
                )?;
            }
            _ => {
                emit_segment(
                    emit,
                    p0,
                    p1,
                    p2,
                    point,
                    (l01_a, l12_a, l23_a),
                    (l01_2a, l12_2a, l23_2a),
                )?;
            }
        }
        l01_a = l12_a;
        l12_a = l23_a;
        l01_2a = l12_2a;
        l12_2a = l23_2a;
        p0 = p1;
        p1 = p2;
        p2 = point;
    }

    match point_state {
        2 => emit(SplineSegment::Line(p2))?,
        3 => emit_segment(
            emit,
            p0,
            p1,
            p2,
            p2,
            (l01_a, l12_a, 0.0),
            (l01_2a, l12_2a, 0.0),
        )?,
        _ => {}
    }
    Ok(())
}

fn emit_natural<E>(
    points: &[Point],
    work: RoutePaintWork<'_>,
    emit: &mut impl FnMut(SplineSegment) -> Result<(), RouteCommandError<E>>,
) -> Result<(), RouteCommandError<E>> {
    if points.len() == 2 {
        return emit(SplineSegment::Line(points[1]));
    }
    let n = points.len() - 1;
    work.debit(n.saturating_mul(2))?;

    fn try_zeroed(len: usize) -> Result<Vec<f64>, RoutePaintError> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|_| RoutePaintError::ShaftAllocationFailed)?;
        buf.resize(len, 0.0);
        Ok(buf)
    }

    fn compute_controls(coords: &[f64]) -> Result<(Vec<f64>, Vec<f64>), RoutePaintError> {
        let n = coords.len() - 1;
        let mut c1 = try_zeroed(n)?;
        let mut c2 = try_zeroed(n)?;
        let mut a = try_zeroed(n)?;
        let mut b = try_zeroed(n)?;
        let mut c = try_zeroed(n)?;
        let mut rhs = try_zeroed(n)?;

        b[0] = 2.0;
        c[0] = 1.0;
        rhs[0] = coords[0] + 2.0 * coords[1];

        for i in 1..n.saturating_sub(1) {
            a[i] = 1.0;
            b[i] = 4.0;
            c[i] = 1.0;
            rhs[i] = 4.0 * coords[i] + 2.0 * coords[i + 1];
        }

        a[n - 1] = 2.0;
        b[n - 1] = 7.0;
        rhs[n - 1] = 8.0 * coords[n - 1] + coords[n];

        for i in 1..n {
            let m = a[i] / b[i - 1];
            b[i] -= m * c[i - 1];
            rhs[i] -= m * rhs[i - 1];
        }

        c1[n - 1] = rhs[n - 1] / b[n - 1];
        for i in (0..n.saturating_sub(1)).rev() {
            c1[i] = (rhs[i] - c[i] * c1[i + 1]) / b[i];
        }

        for i in 0..n.saturating_sub(1) {
            c2[i] = 2.0 * coords[i + 1] - c1[i + 1];
        }
        c2[n - 1] = (coords[n] + c1[n - 1]) / 2.0;

        Ok((c1, c2))
    }

    let mut xs = Vec::new();
    let mut ys = Vec::new();
    xs.try_reserve_exact(points.len())
        .map_err(|_| RoutePaintError::ShaftAllocationFailed)?;
    ys.try_reserve_exact(points.len())
        .map_err(|_| RoutePaintError::ShaftAllocationFailed)?;
    for p in points {
        xs.push(p.x);
        ys.push(p.y);
    }

    let (x1, x2) = compute_controls(&xs)?;
    let (y1, y2) = compute_controls(&ys)?;

    for i in 0..n {
        emit(SplineSegment::Cubic {
            c1: Point::new(x1[i], y1[i]),
            c2: Point::new(x2[i], y2[i]),
            end: points[i + 1],
        })?;
    }
    Ok(())
}
