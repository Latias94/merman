// Shared SVG path bounds helper extracted from parity.rs.
//
// Keep behavior identical to Mermaid@11.12.2 DOM parity baselines.

#[derive(Debug, Clone, Copy)]
pub struct SvgPathBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl SvgPathBounds {
    pub fn at(x: f64, y: f64) -> Self {
        Self {
            min_x: x,
            min_y: y,
            max_x: x,
            max_y: y,
        }
    }

    pub fn include_point(&mut self, x: f64, y: f64) {
        if !(x.is_finite() && y.is_finite()) {
            return;
        }
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CubicBezier {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub x3: f64,
    pub y3: f64,
}

fn cubic_eval(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 3.0 * p0 - 6.0 * p1 + 3.0 * p2;
    let c = -3.0 * p0 + 3.0 * p1;
    ((a * t + b) * t + c) * t + p0
}

pub fn svg_path_bounds_include_cubic(b: &mut SvgPathBounds, c: CubicBezier) {
    b.include_point(c.x0, c.y0);
    b.include_point(c.x3, c.y3);

    fn include_extrema(b: &mut SvgPathBounds, primary: [f64; 4], secondary: [f64; 4], is_x: bool) {
        let [p0, p1, p2, p3] = primary;
        let [fixed0, fixed1, fixed2, fixed3] = secondary;
        let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
        let bb = 3.0 * p0 - 6.0 * p1 + 3.0 * p2;
        let c = -3.0 * p0 + 3.0 * p1;
        let qa = 3.0 * a;
        let qb = 2.0 * bb;
        let qc = c;

        const EPS: f64 = 1e-12;
        let mut roots: [f64; 2] = [f64::NAN, f64::NAN];
        let mut root_count = 0usize;
        if qa.abs() <= EPS {
            if qb.abs() > EPS {
                let t = -qc / qb;
                roots[0] = t;
                root_count = 1;
            }
        } else {
            let disc = qb * qb - 4.0 * qa * qc;
            let tol = 1e-12 * (qb * qb + (4.0 * qa * qc).abs() + 1.0);
            if disc >= -tol {
                let s = disc.max(0.0).sqrt();
                roots[0] = (-qb + s) / (2.0 * qa);
                roots[1] = (-qb - s) / (2.0 * qa);
                root_count = 2;
            }
        }

        for &t in roots.iter().take(root_count) {
            if !(0.0 < t && t < 1.0) {
                continue;
            }
            let v = cubic_eval(p0, p1, p2, p3, t);
            let other = cubic_eval(fixed0, fixed1, fixed2, fixed3, t);
            if is_x {
                b.include_point(v, other);
            } else {
                b.include_point(other, v);
            }
        }
    }

    include_extrema(b, [c.x0, c.x1, c.x2, c.x3], [c.y0, c.y1, c.y2, c.y3], true);
    include_extrema(b, [c.y0, c.y1, c.y2, c.y3], [c.x0, c.x1, c.x2, c.x3], false);
}

pub fn svg_path_bounds_include_quadratic(
    b: &mut SvgPathBounds,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
) {
    // Convert quadratic to cubic for extrema math:
    // https://pomax.github.io/bezierinfo/#circles_cubic
    svg_path_bounds_include_cubic(
        b,
        CubicBezier {
            x0,
            y0,
            x1: x0 + (2.0 / 3.0) * (x1 - x0),
            y1: y0 + (2.0 / 3.0) * (y1 - y0),
            x2: x2 + (2.0 / 3.0) * (x1 - x2),
            y2: y2 + (2.0 / 3.0) * (y1 - y2),
            x3: x2,
            y3: y2,
        },
    );
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SvgEndpointArc {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub radii: [f64; 2],
    pub x_axis_rotation_deg: f64,
    pub large_arc: bool,
    pub sweep: bool,
}

pub(crate) struct ArcCenter {
    center: [f64; 2],
    radii: [f64; 2],
    rotation: [f64; 2],
    endpoint_angles: [f64; 2],
    delta: f64,
}

impl SvgEndpointArc {
    pub(crate) fn to_center(self) -> Option<ArcCenter> {
        use std::f64::consts::TAU;

        let [x0, y0] = self.start;
        let [x1, y1] = self.end;
        let [mut rx, mut ry] = self.radii.map(f64::abs);
        if self.start == self.end || rx == 0.0 || ry == 0.0 {
            return None;
        }

        let (sin_phi, cos_phi) = self
            .x_axis_rotation_deg
            .rem_euclid(360.0)
            .to_radians()
            .sin_cos();
        let dx = x0.midpoint(-x1);
        let dy = y0.midpoint(-y1);
        let dxp = cos_phi * dx + sin_phi * dy;
        let dyp = -sin_phi * dx + cos_phi * dy;
        let needs_correction = dxp.abs() > rx || dyp.abs() > ry;
        if needs_correction {
            (rx, ry) = (
                dxp.hypot(scale_arc_component(dyp.abs(), rx, ry)),
                dyp.hypot(scale_arc_component(dxp.abs(), ry, rx)),
            );
            if !rx.is_finite() || !ry.is_finite() {
                return None;
            }
        }
        let mut chord_x = dxp / rx;
        let mut chord_y = dyp / ry;
        let half_chord = chord_x.hypot(chord_y);

        let sign = if self.large_arc == self.sweep {
            -1.0
        } else {
            1.0
        };
        let (center_x, center_y, minor_arc_angle) = if needs_correction || half_chord >= 1.0 {
            if !needs_correction {
                rx *= half_chord;
                ry *= half_chord;
            }
            chord_x /= half_chord;
            chord_y /= half_chord;
            (0.0, 0.0, std::f64::consts::PI)
        } else {
            let [unit_x, unit_y] = if half_chord.is_normal() {
                [chord_x / half_chord, chord_y / half_chord]
            } else {
                let (dxp, dyp) = if dx == 0.0 && dy == 0.0 {
                    let dx = x0 - x1;
                    let dy = y0 - y1;
                    (cos_phi * dx + sin_phi * dy, -sin_phi * dx + cos_phi * dy)
                } else {
                    (dxp, dyp)
                };
                let log_x = dxp.abs().log2() - rx.log2();
                let log_y = dyp.abs().log2() - ry.log2();
                let scale = log_x.max(log_y);
                let unit_x = (log_x - scale).exp2().copysign(dxp);
                let unit_y = (log_y - scale).exp2().copysign(dyp);
                let norm = unit_x.hypot(unit_y);
                [unit_x / norm, unit_y / norm]
            };
            let offset = sign * ((1.0 - half_chord) * (1.0 + half_chord)).sqrt();
            (offset * unit_y, -offset * unit_x, 2.0 * half_chord.asin())
        };

        let cxp = rx * center_x;
        let cyp = ry * center_y;
        let extent = if self.large_arc {
            TAU - minor_arc_angle
        } else {
            minor_arc_angle
        };

        let center = [
            cos_phi * cxp - sin_phi * cyp + x0.midpoint(x1),
            sin_phi * cxp + cos_phi * cyp + y0.midpoint(y1),
        ];
        if ![center[0], center[1], rx, ry]
            .into_iter()
            .all(f64::is_finite)
        {
            return None;
        }
        Some(ArcCenter {
            center,
            radii: [rx, ry],
            rotation: [cos_phi, sin_phi],
            endpoint_angles: [1.0, -1.0]
                .map(|side| (side * chord_y - center_y).atan2(side * chord_x - center_x)),
            delta: if self.sweep { extent } else { -extent },
        })
    }
}

fn scale_arc_component(component: f64, radius: f64, other_radius: f64) -> f64 {
    if component == 0.0 {
        return 0.0;
    }
    let radius_ratio = radius / other_radius;
    if radius_ratio.is_normal() {
        return component * radius_ratio;
    }
    let component_ratio = component / other_radius;
    if component_ratio.is_normal() {
        return radius * component_ratio;
    }
    (component * radius) / other_radius
}

impl ArcCenter {
    #[cfg(feature = "lean-paint-scene")]
    pub(crate) fn tangent_angles(&self) -> [f64; 2] {
        let [rx, ry] = self.radii;
        let [cos_phi, sin_phi] = self.rotation;
        let scale = rx.max(ry);
        self.endpoint_angles.map(|angle| {
            let (sin, cos) = angle.sin_cos();
            let dx = -rx / scale * sin * self.delta.signum();
            let dy = ry / scale * cos * self.delta.signum();
            (sin_phi * dx + cos_phi * dy).atan2(cos_phi * dx - sin_phi * dy)
        })
    }
}

pub fn svg_path_bounds_from_d(d: &str) -> Option<SvgPathBounds> {
    use std::f64::consts::PI;

    fn skip_sep(bytes: &[u8], i: &mut usize) {
        while *i < bytes.len() {
            match bytes[*i] {
                b' ' | b'\n' | b'\r' | b'\t' | b',' => *i += 1,
                _ => break,
            }
        }
    }

    fn parse_number(d: &str, bytes: &[u8], i: &mut usize) -> Option<f64> {
        skip_sep(bytes, i);
        if *i >= bytes.len() {
            return None;
        }
        let start = *i;
        if matches!(bytes[*i], b'+' | b'-') {
            *i += 1;
        }
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        if *i < bytes.len() && bytes[*i] == b'.' {
            *i += 1;
            while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                *i += 1;
            }
        }
        if *i < bytes.len() && matches!(bytes[*i], b'e' | b'E') {
            *i += 1;
            if *i < bytes.len() && matches!(bytes[*i], b'+' | b'-') {
                *i += 1;
            }
            while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                *i += 1;
            }
        }
        d[start..*i].parse::<f64>().ok().filter(|n| n.is_finite())
    }

    fn try_parse_number(d: &str, bytes: &[u8], i: &mut usize) -> Option<f64> {
        let save = *i;
        let v = parse_number(d, bytes, i);
        if v.is_none() {
            *i = save;
        }
        v
    }

    fn parse_pair(d: &str, bytes: &[u8], i: &mut usize) -> Option<(f64, f64)> {
        let x = parse_number(d, bytes, i)?;
        let y = parse_number(d, bytes, i)?;
        Some((x, y))
    }

    fn try_parse_pair(d: &str, bytes: &[u8], i: &mut usize) -> Option<(f64, f64)> {
        let save = *i;
        let v = parse_pair(d, bytes, i);
        if v.is_none() {
            *i = save;
        }
        v
    }

    fn normalize_angle(mut a: f64) -> f64 {
        let two_pi = 2.0 * PI;
        a %= two_pi;
        if a < 0.0 {
            a += two_pi;
        }
        a
    }

    fn angle_between(theta: f64, start: f64, delta: f64) -> bool {
        let two_pi = 2.0 * PI;
        let eps = 1e-9;
        let t = normalize_angle(theta - start);
        if delta >= 0.0 {
            t <= delta + eps
        } else {
            t >= two_pi + delta - eps
        }
    }

    fn vec_angle(ux: f64, uy: f64, vx: f64, vy: f64) -> f64 {
        let dot = ux * vx + uy * vy;
        let det = ux * vy - uy * vx;
        det.atan2(dot)
    }

    fn arc_include_bounds(bounds: &mut SvgPathBounds, arc: SvgEndpointArc) {
        let [x0, y0] = arc.start;
        let [x1, y1] = arc.end;
        let [rx0, ry0] = arc.radii;
        let SvgEndpointArc {
            x_axis_rotation_deg,
            large_arc,
            sweep,
            ..
        } = arc;
        bounds.include_point(x0, y0);
        bounds.include_point(x1, y1);

        // Preserve the exact IEEE-754 arithmetic order for ordinary radii so
        // downstream force-directed layout snapshots remain bit-stable; fall
        // back to scale-normalized `to_center` for extreme or subnormal scales.
        let standard = (|| -> Option<ArcCenter> {
            if rx0.abs() < 1e-12 || ry0.abs() < 1e-12 {
                return None;
            }
            let phi = x_axis_rotation_deg.to_radians();
            let (cos_phi, sin_phi) = (phi.cos(), phi.sin());
            let mut rx = rx0.abs();
            let mut ry = ry0.abs();

            let dx2 = (x0 - x1) / 2.0;
            let dy2 = (y0 - y1) / 2.0;

            let x1p = cos_phi * dx2 + sin_phi * dy2;
            let y1p = -sin_phi * dx2 + cos_phi * dy2;

            let x1p2 = x1p * x1p;
            let y1p2 = y1p * y1p;

            let lam = x1p2 / (rx * rx) + y1p2 / (ry * ry);
            if !lam.is_finite() {
                return None;
            }
            if lam > 1.0 {
                let s = lam.sqrt();
                rx *= s;
                ry *= s;
            }

            let rx2 = rx * rx;
            let ry2 = ry * ry;

            let num = (rx2 * ry2) - (rx2 * y1p2) - (ry2 * x1p2);
            let den = (rx2 * y1p2) + (ry2 * x1p2);
            if !den.is_finite() || den.abs() < 1e-24 {
                return None;
            }
            let mut sq = num / den;
            if !sq.is_finite() {
                return None;
            }
            if sq < 0.0 {
                sq = 0.0;
            }
            let sign = if large_arc == sweep { -1.0 } else { 1.0 };
            let coef = sign * sq.sqrt();

            let cxp = coef * (rx * y1p) / ry;
            let cyp = coef * (-ry * x1p) / rx;

            let cx = cos_phi * cxp - sin_phi * cyp + (x0 + x1) / 2.0;
            let cy = sin_phi * cxp + cos_phi * cyp + (y0 + y1) / 2.0;

            let ux = (x1p - cxp) / rx;
            let uy = (y1p - cyp) / ry;
            let vx = (-x1p - cxp) / rx;
            let vy = (-y1p - cyp) / ry;

            let theta1 = vec_angle(1.0, 0.0, ux, uy);
            let mut delta = vec_angle(ux, uy, vx, vy);

            if !sweep && delta > 0.0 {
                delta -= 2.0 * PI;
            } else if sweep && delta < 0.0 {
                delta += 2.0 * PI;
            }

            let start = theta1;
            let end = theta1 + delta;
            if ![cx, cy, rx, ry, start, end, delta]
                .into_iter()
                .all(f64::is_finite)
            {
                return None;
            }
            Some(ArcCenter {
                center: [cx, cy],
                radii: [rx, ry],
                rotation: [cos_phi, sin_phi],
                endpoint_angles: [start, end],
                delta,
            })
        })();

        let Some(ArcCenter {
            center: [cx, cy],
            radii: [rx, ry],
            rotation: [cos_phi, sin_phi],
            endpoint_angles: [start, end],
            delta,
        }) = standard.or_else(|| arc.to_center())
        else {
            return;
        };
        let arc_point = |theta: f64| -> (f64, f64) {
            let (ct, st) = (theta.cos(), theta.sin());
            let x = cx + rx * ct * cos_phi - ry * st * sin_phi;
            let y = cy + rx * ct * sin_phi + ry * st * cos_phi;
            (x, y)
        };

        let (sx, sy) = arc_point(start);
        let (ex, ey) = arc_point(end);
        bounds.include_point(sx, sy);
        bounds.include_point(ex, ey);

        // Extrema angles for rotated ellipse. See derivative analysis in many references.
        // x extrema: tan(theta) = -(ry*sin(phi)) / (rx*cos(phi))
        // y extrema: tan(theta) =  (ry*cos(phi)) / (rx*sin(phi))
        let tx_base = (-ry * sin_phi).atan2(rx * cos_phi);
        for k in 0..2 {
            let t = tx_base + (k as f64) * PI;
            if angle_between(t, start, delta) {
                let (x, y) = arc_point(t);
                bounds.include_point(x, y);
            }
        }

        let ty_base = (ry * cos_phi).atan2(rx * sin_phi);
        for k in 0..2 {
            let t = ty_base + (k as f64) * PI;
            if angle_between(t, start, delta) {
                let (x, y) = arc_point(t);
                bounds.include_point(x, y);
            }
        }
    }

    let bytes = d.as_bytes();
    let mut i = 0usize;
    let mut cmd: u8 = 0;
    let mut cx = 0.0f64;
    let mut cy = 0.0f64;
    let (mut sx, mut sy) = (0.0f64, 0.0f64);
    let mut last_cubic_ctrl: Option<(f64, f64)> = None;
    let mut last_quad_ctrl: Option<(f64, f64)> = None;
    let mut prev_cmd: u8 = 0;
    let mut b: Option<SvgPathBounds> = None;

    while i < bytes.len() {
        skip_sep(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        let ch = bytes[i];
        if ch.is_ascii_alphabetic() {
            cmd = ch;
            i += 1;
        } else if cmd == 0 {
            return None;
        }

        let is_rel = cmd.is_ascii_lowercase();
        let ucmd = cmd.to_ascii_uppercase();

        fn ensure_bounds(b: &mut Option<SvgPathBounds>, x: f64, y: f64) -> &mut SvgPathBounds {
            b.get_or_insert_with(|| SvgPathBounds::at(x, y))
        }

        match ucmd {
            b'M' => {
                // First pair is move-to; subsequent pairs are implicit line-to.
                let (mut x, mut y) = parse_pair(d, bytes, &mut i)?;
                if is_rel {
                    x += cx;
                    y += cy;
                }
                cx = x;
                cy = y;
                sx = x;
                sy = y;
                ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                prev_cmd = ucmd;

                while let Some((mut nx, mut ny)) = try_parse_pair(d, bytes, &mut i) {
                    if is_rel {
                        nx += cx;
                        ny += cy;
                    }
                    cx = nx;
                    cy = ny;
                    ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                    prev_cmd = b'L';
                }
            }
            b'Z' => {
                // Close path: line to subpath start.
                let cur = ensure_bounds(&mut b, cx, cy);
                cur.include_point(cx, cy);
                cur.include_point(sx, sy);
                cx = sx;
                cy = sy;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                prev_cmd = ucmd;
                cmd = 0;
            }
            b'L' => {
                let (mut x, mut y) = parse_pair(d, bytes, &mut i)?;
                if is_rel {
                    x += cx;
                    y += cy;
                }
                cx = x;
                cy = y;
                ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                prev_cmd = ucmd;

                while let Some((mut nx, mut ny)) = try_parse_pair(d, bytes, &mut i) {
                    if is_rel {
                        nx += cx;
                        ny += cy;
                    }
                    cx = nx;
                    cy = ny;
                    ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                    prev_cmd = ucmd;
                }
            }
            b'H' => {
                let mut x = parse_number(d, bytes, &mut i)?;
                if is_rel {
                    x += cx;
                }
                cx = x;
                ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                prev_cmd = ucmd;

                while let Some(mut nx) = try_parse_number(d, bytes, &mut i) {
                    if is_rel {
                        nx += cx;
                    }
                    cx = nx;
                    ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                    prev_cmd = ucmd;
                }
            }
            b'V' => {
                let mut y = parse_number(d, bytes, &mut i)?;
                if is_rel {
                    y += cy;
                }
                cy = y;
                ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                prev_cmd = ucmd;

                while let Some(mut ny) = try_parse_number(d, bytes, &mut i) {
                    if is_rel {
                        ny += cy;
                    }
                    cy = ny;
                    ensure_bounds(&mut b, cx, cy).include_point(cx, cy);
                    prev_cmd = ucmd;
                }
            }
            b'C' => {
                let mut x1 = parse_number(d, bytes, &mut i)?;
                let mut y1 = parse_number(d, bytes, &mut i)?;
                let mut x2 = parse_number(d, bytes, &mut i)?;
                let mut y2 = parse_number(d, bytes, &mut i)?;
                let mut x3 = parse_number(d, bytes, &mut i)?;
                let mut y3 = parse_number(d, bytes, &mut i)?;
                if is_rel {
                    x1 += cx;
                    y1 += cy;
                    x2 += cx;
                    y2 += cy;
                    x3 += cx;
                    y3 += cy;
                }
                let cur = ensure_bounds(&mut b, cx, cy);
                svg_path_bounds_include_cubic(
                    cur,
                    CubicBezier {
                        x0: cx,
                        y0: cy,
                        x1,
                        y1,
                        x2,
                        y2,
                        x3,
                        y3,
                    },
                );
                cx = x3;
                cy = y3;
                last_cubic_ctrl = Some((x2, y2));
                last_quad_ctrl = None;
                prev_cmd = ucmd;

                loop {
                    let save = i;
                    let Some(mut nx1) = try_parse_number(d, bytes, &mut i) else {
                        break;
                    };
                    let Some(mut ny1) = try_parse_number(d, bytes, &mut i) else {
                        i = save;
                        break;
                    };
                    let Some(mut nx2) = try_parse_number(d, bytes, &mut i) else {
                        i = save;
                        break;
                    };
                    let Some(mut ny2) = try_parse_number(d, bytes, &mut i) else {
                        i = save;
                        break;
                    };
                    let Some(mut nx3) = try_parse_number(d, bytes, &mut i) else {
                        i = save;
                        break;
                    };
                    let Some(mut ny3) = try_parse_number(d, bytes, &mut i) else {
                        i = save;
                        break;
                    };
                    if is_rel {
                        nx1 += cx;
                        ny1 += cy;
                        nx2 += cx;
                        ny2 += cy;
                        nx3 += cx;
                        ny3 += cy;
                    }
                    let cur = ensure_bounds(&mut b, cx, cy);
                    svg_path_bounds_include_cubic(
                        cur,
                        CubicBezier {
                            x0: cx,
                            y0: cy,
                            x1: nx1,
                            y1: ny1,
                            x2: nx2,
                            y2: ny2,
                            x3: nx3,
                            y3: ny3,
                        },
                    );
                    cx = nx3;
                    cy = ny3;
                    last_cubic_ctrl = Some((nx2, ny2));
                    last_quad_ctrl = None;
                    prev_cmd = ucmd;
                }
            }
            b'S' => {
                let (x1, y1) = if matches!(prev_cmd, b'C' | b'S') {
                    if let Some((px, py)) = last_cubic_ctrl {
                        (2.0 * cx - px, 2.0 * cy - py)
                    } else {
                        (cx, cy)
                    }
                } else {
                    (cx, cy)
                };

                let mut x2 = parse_number(d, bytes, &mut i)?;
                let mut y2 = parse_number(d, bytes, &mut i)?;
                let mut x3 = parse_number(d, bytes, &mut i)?;
                let mut y3 = parse_number(d, bytes, &mut i)?;
                if is_rel {
                    x2 += cx;
                    y2 += cy;
                    x3 += cx;
                    y3 += cy;
                }
                let cur = ensure_bounds(&mut b, cx, cy);
                svg_path_bounds_include_cubic(
                    cur,
                    CubicBezier {
                        x0: cx,
                        y0: cy,
                        x1,
                        y1,
                        x2,
                        y2,
                        x3,
                        y3,
                    },
                );
                cx = x3;
                cy = y3;
                last_cubic_ctrl = Some((x2, y2));
                last_quad_ctrl = None;
                prev_cmd = ucmd;
            }
            b'Q' => {
                let mut x1 = parse_number(d, bytes, &mut i)?;
                let mut y1 = parse_number(d, bytes, &mut i)?;
                let mut x2 = parse_number(d, bytes, &mut i)?;
                let mut y2 = parse_number(d, bytes, &mut i)?;
                if is_rel {
                    x1 += cx;
                    y1 += cy;
                    x2 += cx;
                    y2 += cy;
                }
                let cur = ensure_bounds(&mut b, cx, cy);
                svg_path_bounds_include_quadratic(cur, cx, cy, x1, y1, x2, y2);
                cx = x2;
                cy = y2;
                last_quad_ctrl = Some((x1, y1));
                last_cubic_ctrl = None;
                prev_cmd = ucmd;
            }
            b'T' => {
                let (x1, y1) = if matches!(prev_cmd, b'Q' | b'T') {
                    if let Some((qx, qy)) = last_quad_ctrl {
                        (2.0 * cx - qx, 2.0 * cy - qy)
                    } else {
                        (cx, cy)
                    }
                } else {
                    (cx, cy)
                };
                let (mut x2, mut y2) = parse_pair(d, bytes, &mut i)?;
                if is_rel {
                    x2 += cx;
                    y2 += cy;
                }
                let cur = ensure_bounds(&mut b, cx, cy);
                svg_path_bounds_include_quadratic(cur, cx, cy, x1, y1, x2, y2);
                cx = x2;
                cy = y2;
                last_quad_ctrl = Some((x1, y1));
                last_cubic_ctrl = None;
                prev_cmd = ucmd;
            }
            b'A' => {
                let rx = parse_number(d, bytes, &mut i)?;
                let ry = parse_number(d, bytes, &mut i)?;
                let rot = parse_number(d, bytes, &mut i)?;
                let laf = parse_number(d, bytes, &mut i)?;
                let sf = parse_number(d, bytes, &mut i)?;
                let (mut x1, mut y1) = parse_pair(d, bytes, &mut i)?;
                if is_rel {
                    x1 += cx;
                    y1 += cy;
                }
                let large_arc = laf.abs() > 0.5;
                let sweep = sf.abs() > 0.5;
                if let Some(cur) = b.as_mut() {
                    arc_include_bounds(
                        cur,
                        SvgEndpointArc {
                            start: [cx, cy],
                            end: [x1, y1],
                            radii: [rx, ry],
                            x_axis_rotation_deg: rot,
                            large_arc,
                            sweep,
                        },
                    );
                } else {
                    let mut cur = SvgPathBounds {
                        min_x: cx,
                        min_y: cy,
                        max_x: cx,
                        max_y: cy,
                    };
                    arc_include_bounds(
                        &mut cur,
                        SvgEndpointArc {
                            start: [cx, cy],
                            end: [x1, y1],
                            radii: [rx, ry],
                            x_axis_rotation_deg: rot,
                            large_arc,
                            sweep,
                        },
                    );
                    b = Some(cur);
                }
                cx = x1;
                cy = y1;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                prev_cmd = ucmd;
            }
            _ => return None,
        }
        if !(cx.is_finite() && cy.is_finite()) {
            return None;
        }
    }

    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_radii_are_corrected_before_forming_the_chord_ratio() {
        let arc = SvgEndpointArc {
            start: [0.0, 0.0],
            end: [4.0, 0.0],
            radii: [1e-310; 2],
            x_axis_rotation_deg: 0.0,
            large_arc: false,
            sweep: true,
        }
        .to_center()
        .unwrap();
        assert_eq!(arc.radii, [2.0, 2.0]);
        assert_eq!(arc.center, [2.0, 0.0]);
    }

    #[test]
    fn close_path_requires_an_explicit_following_command() {
        for malformed in [
            "Z0",
            "M0 0 Z 1",
            "Z\u{00ff}",
            "z,.",
            "M0 0 Z L",
            "M0 0 L1 2 -",
            "M0 0 C1 2 3 4 5 6 7",
            "M0 0 A1 2 0 0 1 0 1 ?",
        ] {
            assert!(svg_path_bounds_from_d(malformed).is_none(), "{malformed:?}");
        }

        let bounds = svg_path_bounds_from_d("M0 0 L1 2 z m3 4 Z").unwrap();
        assert_eq!(
            (bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
            (0.0, 0.0, 3.0, 4.0)
        );
    }

    #[test]
    fn path_bounds_reject_nonfinite_numbers_and_relative_overflow() {
        for malformed in [
            "M 1e309 0",
            "M0 0 L1 2 1e309 0",
            "M1e308 0 h1e308",
            "M0 0 v -1e308 -1e308",
            "M1e308 0 a1 1 0 0 1 1e308 0",
        ] {
            assert!(svg_path_bounds_from_d(malformed).is_none(), "{malformed:?}");
        }
    }
}
