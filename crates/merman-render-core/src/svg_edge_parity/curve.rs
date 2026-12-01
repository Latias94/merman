use kurbo::{CubicBez, Line, ParamCurveArclen, Point, QuadBez};

use crate::LayoutPoint;
use crate::route_types::SVG_LENGTH_ACCURACY;
use crate::svg_bounds::{
    CubicBezier, SvgPathBounds, svg_path_bounds_include_cubic, svg_path_bounds_include_quadratic,
};

use super::path_numbers::{fmt_path_coordinate_into, fmt_path_into};

#[derive(Debug, Clone, Copy)]
struct PathPoint {
    x: f64,
    y: f64,
}

impl PathPoint {
    const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    const fn nan() -> Self {
        Self {
            x: f64::NAN,
            y: f64::NAN,
        }
    }

    fn from_layout(p: &LayoutPoint) -> Self {
        Self { x: p.x, y: p.y }
    }

    const fn swap_xy(self) -> Self {
        Self {
            x: self.y,
            y: self.x,
        }
    }

    fn into_kurbo(self) -> Point {
        Point::new(self.x, self.y)
    }
}

#[derive(Debug, Clone, Copy)]
struct PathCubic {
    c1: PathPoint,
    c2: PathPoint,
    end: PathPoint,
}

impl PathCubic {
    const fn new(c1: PathPoint, c2: PathPoint, end: PathPoint) -> Self {
        Self { c1, c2, end }
    }

    const fn swap_xy(self) -> Self {
        Self {
            c1: self.c1.swap_xy(),
            c2: self.c2.swap_xy(),
            end: self.end.swap_xy(),
        }
    }
}

#[derive(Debug, Default)]
struct CurveMetrics {
    bounds: Option<SvgPathBounds>,
    cur: Option<PathPoint>,
    serialized_coordinates: bool,
    length: Option<f64>,
}

impl CurveMetrics {
    fn include_point(&mut self, point: PathPoint) {
        self.bounds
            .get_or_insert_with(|| SvgPathBounds::at(point.x, point.y))
            .include_point(point.x, point.y);
    }

    fn on_pair(&mut self, command: char, point: PathPoint) {
        self.include_point(point);
        let previous = self.cur.replace(point);
        if command == 'L'
            && let (Some(length), Some(previous)) = (&mut self.length, previous)
        {
            *length +=
                Line::new(previous.into_kurbo(), point.into_kurbo()).arclen(SVG_LENGTH_ACCURACY);
        }
    }

    fn on_cubic(&mut self, cubic: PathCubic) {
        let Some(start) = self.cur.replace(cubic.end) else {
            // Defensive: cubic without a current point is invalid; fall back to including end point.
            self.include_point(cubic.end);
            return;
        };

        let bounds = self
            .bounds
            .get_or_insert_with(|| SvgPathBounds::at(start.x, start.y));
        svg_path_bounds_include_cubic(
            bounds,
            CubicBezier {
                x0: start.x,
                y0: start.y,
                x1: cubic.c1.x,
                y1: cubic.c1.y,
                x2: cubic.c2.x,
                y2: cubic.c2.y,
                x3: cubic.end.x,
                y3: cubic.end.y,
            },
        );
        if let Some(length) = &mut self.length {
            *length += CubicBez::new(
                start.into_kurbo(),
                cubic.c1.into_kurbo(),
                cubic.c2.into_kurbo(),
                cubic.end.into_kurbo(),
            )
            .arclen(SVG_LENGTH_ACCURACY);
        }
    }

    fn on_quadratic(&mut self, control: PathPoint, end: PathPoint) {
        let Some(start) = self.cur.replace(end) else {
            self.include_point(end);
            return;
        };
        let bounds = self
            .bounds
            .get_or_insert_with(|| SvgPathBounds::at(start.x, start.y));
        svg_path_bounds_include_quadratic(
            bounds, start.x, start.y, control.x, control.y, end.x, end.y,
        );
        if let Some(length) = &mut self.length {
            *length += QuadBez::new(start.into_kurbo(), control.into_kurbo(), end.into_kurbo())
                .arclen(SVG_LENGTH_ACCURACY);
        }
    }
}

#[inline]
fn emit_point(out: &mut String, point: PathPoint, serialized_coordinates: bool) -> PathPoint {
    if serialized_coordinates {
        let x = fmt_path_coordinate_into(out, point.x);
        out.push(',');
        let y = fmt_path_coordinate_into(out, point.y);
        PathPoint::new(x, y)
    } else {
        fmt_path_into(out, point.x);
        out.push(',');
        fmt_path_into(out, point.y);
        point
    }
}

fn emit_cmd_pair_impl(
    out: &mut String,
    bounds: Option<&mut CurveMetrics>,
    cmd: char,
    point: PathPoint,
) {
    out.push(cmd);
    let point = emit_point(
        out,
        point,
        bounds.as_ref().is_some_and(|b| b.serialized_coordinates),
    );
    if let Some(b) = bounds {
        b.on_pair(cmd, point);
    }
}

fn emit_cmd_cubic_impl(out: &mut String, bounds: Option<&mut CurveMetrics>, cubic: PathCubic) {
    let serialized = bounds.as_ref().is_some_and(|b| b.serialized_coordinates);
    out.push('C');
    let c1 = emit_point(out, cubic.c1, serialized);
    out.push(',');
    let c2 = emit_point(out, cubic.c2, serialized);
    out.push(',');
    let end = emit_point(out, cubic.end, serialized);
    if let Some(b) = bounds {
        b.on_cubic(PathCubic::new(c1, c2, end));
    }
}

fn emit_cmd_quadratic(
    out: &mut String,
    bounds: Option<&mut CurveMetrics>,
    control: PathPoint,
    end: PathPoint,
) {
    let serialized = bounds.as_ref().is_some_and(|b| b.serialized_coordinates);
    out.push('Q');
    let control = emit_point(out, control, serialized);
    out.push(' ');
    let end = emit_point(out, end, serialized);
    if let Some(b) = bounds {
        b.on_quadratic(control, end);
    }
}

pub struct CurveGeometry {
    pub d: String,
    pub bounds: Option<SvgPathBounds>,
    /// Centerline length in the SVG DOM's float precision, when requested.
    pub centerline_length: Option<f64>,
}

pub fn curve_geometry(
    points: &[LayoutPoint],
    interpolate: &str,
    rounded_radius: f64,
    measure_length: bool,
) -> CurveGeometry {
    let mut metrics = CurveMetrics {
        serialized_coordinates: true,
        // Match the additive identity for `f64` used by Kurbo's iterator sum.
        length: measure_length.then_some(-0.0),
        ..CurveMetrics::default()
    };
    let d = interpolate_path(points, interpolate, rounded_radius, Some(&mut metrics));
    CurveGeometry {
        d,
        bounds: metrics.bounds,
        centerline_length: metrics
            .length
            .map(|length| f64::from(length as f32))
            .filter(|length| length.is_finite()),
    }
}

pub fn interpolated_path_d(points: &[LayoutPoint], interpolate: &str) -> String {
    interpolate_path(points, interpolate, 5.0, None)
}

fn interpolate_path(
    points: &[LayoutPoint],
    interpolate: &str,
    rounded_radius: f64,
    bounds: Option<&mut CurveMetrics>,
) -> String {
    match interpolate {
        "linear" => curve_linear_path_d_impl(points, bounds),
        "natural" => curve_natural_path_d_impl(points, bounds),
        "bumpX" => curve_bump_path_d_impl(points, bounds, false),
        "bumpY" => curve_bump_path_d_impl(points, bounds, true),
        "catmullRom" => curve_catmull_rom_path_d_with_alpha_impl(points, 0.5, bounds),
        "step" => curve_step_path_d_impl(points, bounds),
        "stepAfter" => curve_step_after_path_d_impl(points, bounds),
        "stepBefore" => curve_step_before_path_d_impl(points, bounds),
        "cardinal" => curve_cardinal_path_d_impl(points, 0.0, bounds),
        "monotoneX" => curve_monotone_path_d_impl(points, false, bounds),
        "monotoneY" => curve_monotone_path_d_impl(points, true, bounds),
        "rounded" => curve_rounded_path_d_impl(points, rounded_radius, bounds),
        // Unknown curve names fall back to Mermaid's historical basis curve.
        _ => curve_basis_path_d_impl(points, bounds),
    }
}

fn curve_monotone_path_d_impl(
    points: &[LayoutPoint],
    swap_xy: bool,
    bounds: Option<&mut CurveMetrics>,
) -> String {
    fn sign(v: f64) -> f64 {
        if v < 0.0 { -1.0 } else { 1.0 }
    }

    fn to_monotone_point(p: &LayoutPoint, swap_xy: bool) -> PathPoint {
        let point = PathPoint::from_layout(p);
        if swap_xy { point.swap_xy() } else { point }
    }

    fn emit_pair_to(
        out: &mut String,
        cmd: char,
        point: PathPoint,
        swap_xy: bool,
        bounds: Option<&mut CurveMetrics>,
    ) {
        let point = if swap_xy { point.swap_xy() } else { point };
        emit_cmd_pair_impl(out, bounds, cmd, point);
    }

    fn emit_cubic_to(
        out: &mut String,
        cubic: PathCubic,
        swap_xy: bool,
        bounds: Option<&mut CurveMetrics>,
    ) {
        let cubic = if swap_xy { cubic.swap_xy() } else { cubic };
        emit_cmd_cubic_impl(out, bounds, cubic);
    }

    fn slope3(p0: PathPoint, p1: PathPoint, p2: PathPoint) -> f64 {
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

    fn slope2(p0: PathPoint, p1: PathPoint, t: f64) -> f64 {
        let h = p1.x - p0.x;
        if h != 0.0 {
            (3.0 * (p1.y - p0.y) / h - t) / 2.0
        } else {
            t
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct HermiteSegment {
        start: PathPoint,
        end: PathPoint,
        t0: f64,
        t1: f64,
    }

    fn hermite_segment(
        out: &mut String,
        segment: HermiteSegment,
        swap_xy: bool,
        bounds: Option<&mut CurveMetrics>,
    ) {
        let HermiteSegment { start, end, t0, t1 } = segment;
        // dx is in the monotone coordinate system; we swap at emit-time if needed.
        let dx = (end.x - start.x) / 3.0;
        emit_cubic_to(
            out,
            PathCubic::new(
                PathPoint::new(start.x + dx, start.y + dx * t0),
                PathPoint::new(end.x - dx, end.y - dx * t1),
                end,
            ),
            swap_xy,
            bounds,
        );
    }

    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(64));
    if points.is_empty() {
        return out;
    }

    let mut point_state: u8 = 0;
    let mut p0 = PathPoint::nan();
    let mut p1 = PathPoint::nan();
    let mut t0 = f64::NAN;

    for p in points {
        let point = to_monotone_point(p, swap_xy);

        if point.x == p1.x && point.y == p1.y {
            continue;
        }

        let mut t1 = f64::NAN;
        match point_state {
            0 => {
                point_state = 1;
                emit_pair_to(&mut out, 'M', point, swap_xy, bounds.as_deref_mut());
            }
            1 => {
                point_state = 2;
            }
            2 => {
                point_state = 3;
                t1 = slope3(p0, p1, point);
                let t0_local = slope2(p0, p1, t1);
                hermite_segment(
                    &mut out,
                    HermiteSegment {
                        start: p0,
                        end: p1,
                        t0: t0_local,
                        t1,
                    },
                    swap_xy,
                    bounds.as_deref_mut(),
                );
            }
            _ => {
                t1 = slope3(p0, p1, point);
                hermite_segment(
                    &mut out,
                    HermiteSegment {
                        start: p0,
                        end: p1,
                        t0,
                        t1,
                    },
                    swap_xy,
                    bounds.as_deref_mut(),
                );
            }
        }

        p0 = p1;
        p1 = point;
        t0 = t1;
    }

    match point_state {
        2 => emit_pair_to(&mut out, 'L', p1, swap_xy, bounds.as_deref_mut()),
        3 => {
            let t1 = slope2(p0, p1, t0);
            hermite_segment(
                &mut out,
                HermiteSegment {
                    start: p0,
                    end: p1,
                    t0,
                    t1,
                },
                swap_xy,
                bounds,
            );
        }
        _ => {}
    }

    out
}

// Ported from D3 `curveBasis` (d3-shape v3.x), used by Mermaid ER renderer `@11.12.2`.
pub fn curve_basis_path_d(points: &[LayoutPoint]) -> String {
    curve_basis_path_d_impl(points, None)
}

pub fn curve_basis_path_d_and_bounds(points: &[LayoutPoint]) -> (String, Option<SvgPathBounds>) {
    let mut b = CurveMetrics::default();
    let d = curve_basis_path_d_impl(points, Some(&mut b));
    (d, b.bounds)
}

fn curve_basis_path_d_impl(points: &[LayoutPoint], bounds: Option<&mut CurveMetrics>) -> String {
    let mut out = String::with_capacity(points.len().saturating_mul(64));
    let mut bounds = bounds;
    basis_commands(points, |command| match command {
        BasisCommand::Move(p) => emit_cmd_pair_impl(&mut out, bounds.as_deref_mut(), 'M', p),
        BasisCommand::Line(p) => emit_cmd_pair_impl(&mut out, bounds.as_deref_mut(), 'L', p),
        BasisCommand::Cubic(c) => emit_cmd_cubic_impl(&mut out, bounds.as_deref_mut(), c),
    });
    out
}

/// The same three-decimal path used by the basis SVG writer, without serializing it.
#[doc(hidden)]
#[cfg(feature = "layout-shoal")]
pub fn curve_basis_bez_path(points: &[LayoutPoint]) -> kurbo::BezPath {
    use super::path_numbers::path_coordinate_thousandths;

    let geometry = |p: PathPoint| {
        let coordinate = |v| {
            let thousandths = path_coordinate_thousandths(v);
            if thousandths.unsigned_abs() <= (1 << 53) {
                thousandths as f64 / 1000.0
            } else {
                fmt_path_coordinate_into(&mut String::new(), v)
            }
        };
        Point::new(coordinate(p.x), coordinate(p.y))
    };
    let mut path = kurbo::BezPath::with_capacity(points.len().saturating_add(1));
    basis_commands(points, |command| match command {
        BasisCommand::Move(p) => path.move_to(geometry(p)),
        BasisCommand::Line(p) => path.line_to(geometry(p)),
        BasisCommand::Cubic(c) => {
            path.curve_to(geometry(c.c1), geometry(c.c2), geometry(c.end));
        }
    });
    path
}

enum BasisCommand {
    Move(PathPoint),
    Line(PathPoint),
    Cubic(PathCubic),
}

fn basis_commands(points: &[LayoutPoint], mut visit: impl FnMut(BasisCommand)) {
    fn cubic(previous: PathPoint, current: PathPoint, next: PathPoint) -> BasisCommand {
        BasisCommand::Cubic(PathCubic::new(
            PathPoint::new(
                (2.0 * previous.x + current.x) / 3.0,
                (2.0 * previous.y + current.y) / 3.0,
            ),
            PathPoint::new(
                (previous.x + 2.0 * current.x) / 3.0,
                (previous.y + 2.0 * current.y) / 3.0,
            ),
            PathPoint::new(
                (previous.x + 4.0 * current.x + next.x) / 6.0,
                (previous.y + 4.0 * current.y + next.y) / 6.0,
            ),
        ))
    }

    let [first, rest @ ..] = points else { return };
    let first = PathPoint::from_layout(first);
    visit(BasisCommand::Move(first));
    let [second, ..] = rest else { return };
    let last = PathPoint::from_layout(points.last().expect("basis has two points"));
    if rest.len() > 1 {
        let second = PathPoint::from_layout(second);
        visit(BasisCommand::Line(PathPoint::new(
            (5.0 * first.x + second.x) / 6.0,
            (5.0 * first.y + second.y) / 6.0,
        )));
        for [a, b, c] in points.array_windows::<3>() {
            visit(cubic(
                PathPoint::from_layout(a),
                PathPoint::from_layout(b),
                PathPoint::from_layout(c),
            ));
        }
        visit(cubic(
            PathPoint::from_layout(&points[points.len() - 2]),
            last,
            last,
        ));
    }
    visit(BasisCommand::Line(last));
}

#[cfg(all(test, feature = "layout-shoal"))]
#[test]
fn basis_geometry_uses_the_same_coordinates_as_svg() {
    let points = [
        LayoutPoint { x: 0.0, y: -1.0 },
        LayoutPoint {
            x: -4.3219,
            y: 0.0005,
        },
        LayoutPoint {
            x: 10.0045,
            y: 7.5555,
        },
        LayoutPoint {
            x: 9.0e13 + 0.02,
            y: 3.0,
        },
    ];
    for count in 1..=points.len() {
        let points = &points[..count];
        let svg = kurbo::BezPath::from_svg(&curve_basis_path_d(points)).unwrap();
        assert_eq!(curve_basis_bez_path(points), svg);
    }
}

pub fn curve_linear_path_d(points: &[LayoutPoint]) -> String {
    curve_linear_path_d_impl(points, None)
}

pub fn curve_linear_path_d_and_bounds(points: &[LayoutPoint]) -> (String, Option<SvgPathBounds>) {
    let mut b = CurveMetrics::default();
    let d = curve_linear_path_d_impl(points, Some(&mut b));
    (d, b.bounds)
}

fn curve_linear_path_d_impl(points: &[LayoutPoint], bounds: Option<&mut CurveMetrics>) -> String {
    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(32));
    let Some(first) = points.first() else {
        return out;
    };
    emit_cmd_pair_impl(
        &mut out,
        bounds.as_deref_mut(),
        'M',
        PathPoint::from_layout(first),
    );
    for p in points.iter().skip(1) {
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::from_layout(p),
        );
    }
    out
}

pub fn curve_rounded_path_d(points: &[LayoutPoint], radius: f64) -> String {
    curve_rounded_path_d_impl(points, radius, None)
}

fn curve_rounded_path_d_impl(
    points: &[LayoutPoint],
    radius: f64,
    mut bounds: Option<&mut CurveMetrics>,
) -> String {
    if points.len() < 2 {
        return String::new();
    }

    let mut out = String::with_capacity(points.len().saturating_mul(48));
    let epsilon = 1e-5;

    for (idx, curr) in points.iter().enumerate() {
        if idx == 0 {
            emit_cmd_pair_impl(
                &mut out,
                bounds.as_deref_mut(),
                'M',
                PathPoint::from_layout(curr),
            );
            continue;
        }
        if idx + 1 == points.len() {
            emit_cmd_pair_impl(
                &mut out,
                bounds.as_deref_mut(),
                'L',
                PathPoint::from_layout(curr),
            );
            continue;
        }

        let prev = &points[idx - 1];
        let next = &points[idx + 1];
        let dx1 = curr.x - prev.x;
        let dy1 = curr.y - prev.y;
        let dx2 = next.x - curr.x;
        let dy2 = next.y - curr.y;
        let len1 = dx1.hypot(dy1);
        let len2 = dx2.hypot(dy2);
        if len1 < epsilon || len2 < epsilon {
            emit_cmd_pair_impl(
                &mut out,
                bounds.as_deref_mut(),
                'L',
                PathPoint::from_layout(curr),
            );
            continue;
        }

        let nx1 = dx1 / len1;
        let ny1 = dy1 / len1;
        let nx2 = dx2 / len2;
        let ny2 = dy2 / len2;
        let dot = (nx1 * nx2 + ny1 * ny2).clamp(-1.0, 1.0);
        let angle = dot.acos();
        if angle < epsilon || (std::f64::consts::PI - angle).abs() < epsilon {
            emit_cmd_pair_impl(
                &mut out,
                bounds.as_deref_mut(),
                'L',
                PathPoint::from_layout(curr),
            );
            continue;
        }

        let cut_len = (radius / (angle / 2.0).sin())
            .min(len1 / 2.0)
            .min(len2 / 2.0);
        let start = PathPoint::new(curr.x - nx1 * cut_len, curr.y - ny1 * cut_len);
        let end = PathPoint::new(curr.x + nx2 * cut_len, curr.y + ny2 * cut_len);

        emit_cmd_pair_impl(&mut out, bounds.as_deref_mut(), 'L', start);
        emit_cmd_quadratic(
            &mut out,
            bounds.as_deref_mut(),
            PathPoint::from_layout(curr),
            end,
        );
    }

    out
}

// Ported from D3 `curveNatural` (d3-shape v3.x).
fn curve_natural_path_d_impl(points: &[LayoutPoint], bounds: Option<&mut CurveMetrics>) -> String {
    fn compute_control_points(coords: &[f64]) -> (Vec<f64>, Vec<f64>) {
        // `coords` contains the knot coordinates for points[0..=n], where n = segment count.
        let n = coords.len().saturating_sub(1);
        let mut c1 = vec![0.0f64; n];
        let mut c2 = vec![0.0f64; n];
        if n == 0 {
            return (c1, c2);
        }

        // Tridiagonal solve for first control points (Thomas algorithm).
        let mut a = vec![0.0f64; n];
        let mut b = vec![0.0f64; n];
        let mut c = vec![0.0f64; n];
        let mut rhs = vec![0.0f64; n];

        b[0] = 2.0;
        c[0] = 1.0;
        rhs[0] = coords[0] + 2.0 * coords[1];

        for i in 1..n.saturating_sub(1) {
            a[i] = 1.0;
            b[i] = 4.0;
            c[i] = 1.0;
            rhs[i] = 4.0 * coords[i] + 2.0 * coords[i + 1];
        }

        if n > 1 {
            a[n - 1] = 2.0;
            b[n - 1] = 7.0;
            rhs[n - 1] = 8.0 * coords[n - 1] + coords[n];
        } else {
            // Single segment (2 points): not used (caller returns a line), but keep the solver
            // stable anyway.
            b[0] = 2.0;
            rhs[0] = coords[0] + coords[1];
        }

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

        (c1, c2)
    }

    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(64));
    let Some(first) = points.first() else {
        return out;
    };
    emit_cmd_pair_impl(
        &mut out,
        bounds.as_deref_mut(),
        'M',
        PathPoint::from_layout(first),
    );
    if points.len() == 1 {
        return out;
    }
    if points.len() == 2 {
        let p1 = &points[1];
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::from_layout(p1),
        );
        return out;
    }

    let mut xs: Vec<f64> = Vec::with_capacity(points.len());
    let mut ys: Vec<f64> = Vec::with_capacity(points.len());
    for p in points {
        xs.push(p.x);
        ys.push(p.y);
    }

    let (x1, x2) = compute_control_points(&xs);
    let (y1, y2) = compute_control_points(&ys);

    for i in 0..points.len().saturating_sub(1) {
        let p = &points[i + 1];
        emit_cmd_cubic_impl(
            &mut out,
            bounds.as_deref_mut(),
            PathCubic::new(
                PathPoint::new(x1[i], y1[i]),
                PathPoint::new(x2[i], y2[i]),
                PathPoint::from_layout(p),
            ),
        );
    }

    out
}

// Ported from D3 `curveStepAfter` (d3-shape v3.x).
fn curve_step_after_path_d_impl(
    points: &[LayoutPoint],
    bounds: Option<&mut CurveMetrics>,
) -> String {
    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(32));
    let Some(first) = points.first() else {
        return out;
    };
    let mut prev_y = first.y;
    emit_cmd_pair_impl(
        &mut out,
        bounds.as_deref_mut(),
        'M',
        PathPoint::from_layout(first),
    );
    for p in points.iter().skip(1) {
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::new(p.x, prev_y),
        );
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::from_layout(p),
        );
        prev_y = p.y;
    }
    out
}

// Ported from D3 `curveStepBefore` (d3-shape v3.x).
fn curve_step_before_path_d_impl(
    points: &[LayoutPoint],
    bounds: Option<&mut CurveMetrics>,
) -> String {
    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(32));
    let Some(first) = points.first() else {
        return out;
    };
    let mut prev_x = first.x;
    emit_cmd_pair_impl(
        &mut out,
        bounds.as_deref_mut(),
        'M',
        PathPoint::from_layout(first),
    );
    for p in points.iter().skip(1) {
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::new(prev_x, p.y),
        );
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::from_layout(p),
        );
        prev_x = p.x;
    }
    out
}

// Ported from D3 `curveStep` (d3-shape v3.x).
pub fn curve_step_path_d_and_bounds(points: &[LayoutPoint]) -> (String, Option<SvgPathBounds>) {
    let mut b = CurveMetrics::default();
    let d = curve_step_path_d_impl(points, Some(&mut b));
    (d, b.bounds)
}

fn curve_step_path_d_impl(points: &[LayoutPoint], bounds: Option<&mut CurveMetrics>) -> String {
    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(32));
    let Some(first) = points.first() else {
        return out;
    };
    emit_cmd_pair_impl(
        &mut out,
        bounds.as_deref_mut(),
        'M',
        PathPoint::from_layout(first),
    );
    let mut prev = first;
    for p in points.iter().skip(1) {
        let mid_x = (prev.x + p.x) / 2.0;
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::new(mid_x, prev.y),
        );
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::new(mid_x, p.y),
        );
        emit_cmd_pair_impl(
            &mut out,
            bounds.as_deref_mut(),
            'L',
            PathPoint::from_layout(p),
        );
        prev = p;
    }
    out
}

// Ported from D3 `curveCardinal` (d3-shape v3.x).
fn curve_cardinal_path_d_impl(
    points: &[LayoutPoint],
    tension: f64,
    bounds: Option<&mut CurveMetrics>,
) -> String {
    let mut bounds = bounds;
    let mut out = String::with_capacity(points.len().saturating_mul(64));
    if points.is_empty() {
        return out;
    }

    let k = (1.0 - tension) / 6.0;

    #[derive(Debug, Clone, Copy)]
    struct CardinalSegment {
        k: f64,
        previous: PathPoint,
        current: PathPoint,
        next: PathPoint,
        target: PathPoint,
    }

    fn cardinal_point(
        out: &mut String,
        segment: CardinalSegment,
        bounds: Option<&mut CurveMetrics>,
    ) {
        let CardinalSegment {
            k,
            previous,
            current,
            next,
            target,
        } = segment;
        let c1 = PathPoint::new(
            current.x + k * (next.x - previous.x),
            current.y + k * (next.y - previous.y),
        );
        let c2 = PathPoint::new(
            next.x + k * (current.x - target.x),
            next.y + k * (current.y - target.y),
        );
        emit_cmd_cubic_impl(out, bounds, PathCubic::new(c1, c2, next));
    }

    let mut point_state = 0u8;
    let mut p0 = PathPoint::nan();
    let mut p1 = PathPoint::nan();
    let mut p2 = PathPoint::nan();

    for pt in points {
        let point = PathPoint::from_layout(pt);
        match point_state {
            0 => {
                point_state = 1;
                emit_cmd_pair_impl(&mut out, bounds.as_deref_mut(), 'M', point);
            }
            1 => {
                point_state = 2;
                p1 = point;
            }
            2 => {
                point_state = 3;
                cardinal_point(
                    &mut out,
                    CardinalSegment {
                        k,
                        previous: p0,
                        current: p1,
                        next: p2,
                        target: point,
                    },
                    bounds.as_deref_mut(),
                );
            }
            _ => {
                cardinal_point(
                    &mut out,
                    CardinalSegment {
                        k,
                        previous: p0,
                        current: p1,
                        next: p2,
                        target: point,
                    },
                    bounds.as_deref_mut(),
                );
            }
        }

        p0 = p1;
        p1 = p2;
        p2 = point;
    }

    match point_state {
        2 => {
            emit_cmd_pair_impl(&mut out, bounds.as_deref_mut(), 'L', p2);
        }
        3 => {
            cardinal_point(
                &mut out,
                CardinalSegment {
                    k,
                    previous: p0,
                    current: p1,
                    next: p2,
                    target: p1,
                },
                bounds,
            );
        }
        _ => {}
    }

    out
}

// Ported from D3 `curveBumpY` (d3-shape v3.x).
//
// This is used by Mermaid flowchart edge-id curve overrides (e.g. `e1@{ curve: bumpY }`).
fn curve_bump_path_d_impl(
    points: &[LayoutPoint],
    bounds: Option<&mut CurveMetrics>,
    vertical: bool,
) -> String {
    let mut bounds = bounds;
    let mut out = String::new();
    let Some(first) = points.first() else {
        return out;
    };

    let mut previous = PathPoint::from_layout(first);
    emit_cmd_pair_impl(&mut out, bounds.as_deref_mut(), 'M', previous);

    for p in points.iter().skip(1) {
        let point = PathPoint::from_layout(p);
        let (c1, c2) = if vertical {
            let mid = (previous.y + point.y) / 2.0;
            (
                PathPoint::new(previous.x, mid),
                PathPoint::new(point.x, mid),
            )
        } else {
            let mid = (previous.x + point.x) / 2.0;
            (
                PathPoint::new(mid, previous.y),
                PathPoint::new(mid, point.y),
            )
        };
        emit_cmd_cubic_impl(
            &mut out,
            bounds.as_deref_mut(),
            PathCubic::new(c1, c2, point),
        );
        previous = point;
    }

    out
}

// Ported from D3 `curveCatmullRom` (d3-shape v3.x), with the default alpha=0.5.
//
// This is used by Mermaid flowchart edge-id curve overrides (e.g. `e1@{ curve: catmullRom }`).
fn curve_catmull_rom_path_d_with_alpha_impl(
    points: &[LayoutPoint],
    alpha: f64,
    bounds: Option<&mut CurveMetrics>,
) -> String {
    const EPSILON: f64 = 1e-12;

    #[derive(Debug, Clone, Copy)]
    struct CatmullRomState {
        alpha: f64,
        point_state: u8,
        p0: PathPoint,
        p1: PathPoint,
        p2: PathPoint,
        l01_a: f64,
        l12_a: f64,
        l23_a: f64,
        l01_2a: f64,
        l12_2a: f64,
        l23_2a: f64,
    }

    impl CatmullRomState {
        fn new(alpha: f64) -> Self {
            Self {
                alpha,
                point_state: 0,
                p0: PathPoint::nan(),
                p1: PathPoint::nan(),
                p2: PathPoint::nan(),
                l01_a: 0.0,
                l12_a: 0.0,
                l23_a: 0.0,
                l01_2a: 0.0,
                l12_2a: 0.0,
                l23_2a: 0.0,
            }
        }

        fn emit_segment(
            &self,
            out: &mut String,
            target: PathPoint,
            bounds: Option<&mut CurveMetrics>,
        ) {
            let mut c1 = self.p1;
            let mut c2 = self.p2;

            if self.l01_a > EPSILON {
                let a = 2.0 * self.l01_2a + 3.0 * self.l01_a * self.l12_a + self.l12_2a;
                let n = 3.0 * self.l01_a * (self.l01_a + self.l12_a);
                if n != 0.0 && n.is_finite() {
                    c1.x = (c1.x * a - self.p0.x * self.l12_2a + self.p2.x * self.l01_2a) / n;
                    c1.y = (c1.y * a - self.p0.y * self.l12_2a + self.p2.y * self.l01_2a) / n;
                }
            }

            if self.l23_a > EPSILON {
                let b = 2.0 * self.l23_2a + 3.0 * self.l23_a * self.l12_a + self.l12_2a;
                let m = 3.0 * self.l23_a * (self.l23_a + self.l12_a);
                if m != 0.0 && m.is_finite() {
                    // Note: D3 uses the original (unadjusted) `_x1/_y1` here.
                    c2.x = (c2.x * b + self.p1.x * self.l23_2a - target.x * self.l12_2a) / m;
                    c2.y = (c2.y * b + self.p1.y * self.l23_2a - target.y * self.l12_2a) / m;
                }
            }

            emit_cmd_cubic_impl(out, bounds, PathCubic::new(c1, c2, self.p2));
        }

        fn point(&mut self, out: &mut String, point: PathPoint, bounds: Option<&mut CurveMetrics>) {
            if self.point_state != 0 {
                let dx = self.p2.x - point.x;
                let dy = self.p2.y - point.y;
                self.l23_2a = (dx * dx + dy * dy).powf(self.alpha);
                self.l23_a = self.l23_2a.sqrt();
            }

            match self.point_state {
                0 => {
                    self.point_state = 1;
                    emit_cmd_pair_impl(out, bounds, 'M', point);
                }
                1 => {
                    self.point_state = 2;
                }
                2 => {
                    self.point_state = 3;
                    self.emit_segment(out, point, bounds);
                }
                _ => {
                    self.emit_segment(out, point, bounds);
                }
            }

            self.l01_a = self.l12_a;
            self.l12_a = self.l23_a;
            self.l01_2a = self.l12_2a;
            self.l12_2a = self.l23_2a;

            self.p0 = self.p1;
            self.p1 = self.p2;
            self.p2 = point;
        }

        fn line_end(&mut self, out: &mut String, bounds: Option<&mut CurveMetrics>) {
            match self.point_state {
                2 => {
                    emit_cmd_pair_impl(out, bounds, 'L', self.p2);
                }
                3 => {
                    // Mirror D3's `lineEnd` behavior: `this.point(this._x2, this._y2)`.
                    self.l23_a = 0.0;
                    self.l23_2a = 0.0;
                    self.emit_segment(out, self.p2, bounds);
                }
                _ => {}
            }
        }
    }

    let mut bounds = bounds;
    let mut out = String::new();
    if points.is_empty() {
        return out;
    }

    let mut state = CatmullRomState::new(alpha);
    for p in points {
        state.point(&mut out, PathPoint::from_layout(p), bounds.as_deref_mut());
    }
    state.line_end(&mut out, bounds);

    out
}
