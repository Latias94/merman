use std::borrow::Borrow;
use std::f64::consts::PI;

use crate::work::{finite, UnlimitedWork, WorkControl, WorkError};
use svgtypes::PathSegment;

/// Convert relative SVG path commands to absolute commands.
pub(crate) fn absolutize(
    path_segments: impl Iterator<Item = impl Borrow<PathSegment>>,
) -> impl Iterator<Item = PathSegment> {
    absolutize_with_control(path_segments, &mut UnlimitedWork).expect("invalid absolute SVG path")
}

pub(crate) fn absolutize_with_control(
    path_segments: impl Iterator<Item = impl Borrow<PathSegment>>,
    control: &mut impl WorkControl,
) -> Result<std::vec::IntoIter<PathSegment>, WorkError> {
    let mut result = vec![];
    let (mut cx, mut cy, mut subx, mut suby) = (0.0, 0.0, 0.0, 0.0);

    for segment in path_segments {
        control.charge(1)?;
        finite_segment(*segment.borrow())?;
        match *segment.borrow() {
            PathSegment::MoveTo { abs: true, x, y } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
                subx = x;
                suby = y;
            }
            PathSegment::MoveTo { abs: false, x, y } => {
                cx += x;
                cy += y;
                result.push(PathSegment::MoveTo {
                    abs: true,
                    x: cx,
                    y: cy,
                });
                subx = cx;
                suby = cy;
            }
            PathSegment::LineTo { abs: true, x, y } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::LineTo { abs: false, x, y } => {
                cx += x;
                cy += y;
                result.push(PathSegment::LineTo {
                    abs: true,
                    x: cx,
                    y: cy,
                });
            }
            PathSegment::CurveTo {
                abs: true,
                x1: _,
                y1: _,
                x2: _,
                y2: _,
                x,
                y,
            } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::CurveTo {
                abs: false,
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                result.push(PathSegment::CurveTo {
                    abs: true,
                    x1: x1 + cx,
                    y1: y1 + cy,
                    x2: x2 + cx,
                    y2: y2 + cy,
                    x: x + cx,
                    y: y + cy,
                });
                cx += x;
                cy += y;
            }
            PathSegment::Quadratic {
                abs: true,
                x1: _,
                y1: _,
                x,
                y,
            } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::Quadratic {
                abs: false,
                x1,
                y1,
                x,
                y,
            } => {
                result.push(PathSegment::Quadratic {
                    abs: true,
                    x1: x1 + cx,
                    y1: y1 + cy,
                    x: x + cx,
                    y: y + cy,
                });
                cx += x;
                cy += y;
            }
            PathSegment::EllipticalArc {
                abs: true,
                rx: _,
                ry: _,
                x_axis_rotation: _,
                large_arc: _,
                sweep: _,
                x,
                y,
            } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::EllipticalArc {
                abs: false,
                rx,
                ry,
                x_axis_rotation,
                large_arc,
                sweep,
                x,
                y,
            } => {
                cx += x;
                cy += y;
                result.push(PathSegment::EllipticalArc {
                    abs: true,
                    rx,
                    ry,
                    x_axis_rotation,
                    large_arc,
                    sweep,
                    x: cx,
                    y: cy,
                });
            }
            PathSegment::HorizontalLineTo { abs: true, x } => {
                result.push(*segment.borrow());
                cx = x;
            }
            PathSegment::HorizontalLineTo { abs: false, x } => {
                cx += x;
                result.push(PathSegment::HorizontalLineTo { abs: true, x: cx });
            }
            PathSegment::VerticalLineTo { abs: true, y } => {
                result.push(*segment.borrow());
                cy = y;
            }
            PathSegment::VerticalLineTo { abs: false, y } => {
                cy += y;
                result.push(PathSegment::VerticalLineTo { abs: true, y: cy });
            }
            PathSegment::SmoothCurveTo {
                abs: true,
                x2: _,
                y2: _,
                x,
                y,
            } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::SmoothCurveTo {
                abs: false,
                x2,
                y2,
                x,
                y,
            } => {
                result.push(PathSegment::SmoothCurveTo {
                    abs: true,
                    x2: x2 + cx,
                    y2: y2 + cy,
                    x: x + cx,
                    y: y + cy,
                });
                cx += x;
                cy += y;
            }
            PathSegment::SmoothQuadratic { abs: true, x, y } => {
                result.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::SmoothQuadratic { abs: false, x, y } => {
                cx += x;
                cy += y;
                result.push(PathSegment::SmoothQuadratic {
                    abs: true,
                    x: cx,
                    y: cy,
                });
            }
            PathSegment::ClosePath { .. } => {
                result.push(PathSegment::ClosePath { abs: true });
                cx = subx;
                cy = suby;
            }
        }
    }

    Ok(result.into_iter())
}

/// Normalize absolute SVG path commands into `M/L/C/Z`.
pub(crate) fn normalize(
    path_segments: impl Iterator<Item = impl Borrow<PathSegment>>,
) -> impl Iterator<Item = PathSegment> {
    normalize_with_control(path_segments, &mut UnlimitedWork).expect("invalid normalized SVG path")
}

pub(crate) fn normalize_with_control(
    path_segments: impl Iterator<Item = impl Borrow<PathSegment>>,
    control: &mut impl WorkControl,
) -> Result<std::vec::IntoIter<PathSegment>, WorkError> {
    let mut out = vec![];

    let mut cx = 0.0;
    let mut cy = 0.0;
    let mut subx = 0.0;
    let mut suby = 0.0;
    let mut lcx = 0.0;
    let mut lcy = 0.0;
    let mut last_type: Option<PathSegment> = None;

    for segment in path_segments {
        control.charge(4)?;
        finite_segment(*segment.borrow())?;
        let output_start = out.len();
        match *segment.borrow() {
            PathSegment::MoveTo { abs: true, x, y } => {
                out.push(*segment.borrow());
                cx = x;
                cy = y;
                subx = x;
                suby = y;
            }
            PathSegment::CurveTo {
                abs: true,
                x1: _,
                y1: _,
                x2,
                y2,
                x,
                y,
            } => {
                out.push(*segment.borrow());
                cx = x;
                cy = y;
                lcx = x2;
                lcy = y2;
            }
            PathSegment::LineTo { abs: true, x, y } => {
                out.push(*segment.borrow());
                cx = x;
                cy = y;
            }
            PathSegment::HorizontalLineTo { abs: true, x } => {
                cx = x;
                out.push(PathSegment::LineTo {
                    abs: true,
                    x: cx,
                    y: cy,
                });
            }
            PathSegment::VerticalLineTo { abs: true, y } => {
                cy = y;
                out.push(PathSegment::LineTo {
                    abs: true,
                    x: cx,
                    y: cy,
                });
            }
            PathSegment::SmoothCurveTo {
                abs: true,
                x2,
                y2,
                x,
                y,
            } => {
                let (cx1, cy1) = if let Some(lt) = last_type {
                    if matches!(lt, PathSegment::CurveTo { .. })
                        || matches!(lt, PathSegment::SmoothCurveTo { .. })
                    {
                        (cx + (cx - lcx), cy + (cy - lcy))
                    } else {
                        (cx, cy)
                    }
                } else {
                    (cx, cy)
                };
                out.push(PathSegment::CurveTo {
                    abs: true,
                    x1: cx1,
                    y1: cy1,
                    x2,
                    y2,
                    x,
                    y,
                });
                lcx = x2;
                lcy = y2;
                cx = x;
                cy = y;
            }
            PathSegment::SmoothQuadratic { abs: true, x, y } => {
                let (x1, y1) = if let Some(lt) = last_type {
                    if matches!(lt, PathSegment::Quadratic { .. })
                        || matches!(lt, PathSegment::SmoothQuadratic { .. })
                    {
                        (cx + (cx - lcx), cy + (cy - lcy))
                    } else {
                        (cx, cy)
                    }
                } else {
                    (cx, cy)
                };
                let cx1 = cx + 2.0 * (x1 - cx) / 3.0;
                let cy1 = cy + 2.0 * (y1 - cy) / 3.0;
                let cx2 = x + 2.0 * (x1 - x) / 3.0;
                let cy2 = y + 2.0 * (y1 - y) / 3.0;
                out.push(PathSegment::CurveTo {
                    abs: true,
                    x1: cx1,
                    y1: cy1,
                    x2: cx2,
                    y2: cy2,
                    x,
                    y,
                });
                lcx = x1;
                lcy = y1;
                cx = x;
                cy = y;
            }
            PathSegment::Quadratic {
                abs: true,
                x1,
                y1,
                x,
                y,
            } => {
                let cx1 = cx + 2.0 * (x1 - cx) / 3.0;
                let cy1 = cy + 2.0 * (y1 - cy) / 3.0;
                let cx2 = x + 2.0 * (x1 - x) / 3.0;
                let cy2 = y + 2.0 * (y1 - y) / 3.0;
                out.push(PathSegment::CurveTo {
                    abs: true,
                    x1: cx1,
                    y1: cy1,
                    x2: cx2,
                    y2: cy2,
                    x,
                    y,
                });
                lcx = x1;
                lcy = y1;
                cx = x;
                cy = y;
            }
            PathSegment::EllipticalArc {
                abs: true,
                rx,
                ry,
                x_axis_rotation,
                large_arc,
                sweep,
                x,
                y,
            } => {
                let r1 = rx.abs();
                let r2 = ry.abs();
                let angle = x_axis_rotation;
                let large_arc_flag = large_arc;
                let sweep_flag = sweep;
                if r1 == 0.0 || r2 == 0.0 {
                    out.push(PathSegment::CurveTo {
                        abs: true,
                        x1: cx,
                        y1: cy,
                        x2: x,
                        y2: y,
                        x,
                        y,
                    });
                    cx = x;
                    cy = y;
                } else if cx != x || cy != y {
                    let curves = arc_to_cubic_curves(
                        cx,
                        cy,
                        x,
                        y,
                        r1,
                        r2,
                        angle,
                        large_arc_flag,
                        sweep_flag,
                        None,
                    );
                    for curve in curves.iter() {
                        out.push(PathSegment::CurveTo {
                            abs: true,
                            x1: curve[0],
                            y1: curve[1],
                            x2: curve[2],
                            y2: curve[3],
                            x: curve[4],
                            y: curve[5],
                        });
                    }
                    cx = x;
                    cy = y;
                }
            }
            PathSegment::ClosePath { abs: true } => {
                out.push(*segment.borrow());
                cx = subx;
                cy = suby;
            }
            _ => panic!("Not expecting none absolute path!"),
        }
        last_type = Some(*segment.borrow());
        for output in &out[output_start..] {
            finite_segment(*output)?;
        }
    }

    Ok(out.into_iter())
}

pub(crate) fn finite_segment(segment: PathSegment) -> Result<(), WorkError> {
    match segment {
        PathSegment::MoveTo { x, y, .. }
        | PathSegment::LineTo { x, y, .. }
        | PathSegment::SmoothQuadratic { x, y, .. } => finite(&[x, y]),
        PathSegment::HorizontalLineTo { x, .. } => finite(&[x]),
        PathSegment::VerticalLineTo { y, .. } => finite(&[y]),
        PathSegment::CurveTo {
            x1,
            y1,
            x2,
            y2,
            x,
            y,
            ..
        } => finite(&[x1, y1, x2, y2, x, y]),
        PathSegment::SmoothCurveTo { x2, y2, x, y, .. } => finite(&[x2, y2, x, y]),
        PathSegment::Quadratic { x1, y1, x, y, .. } => finite(&[x1, y1, x, y]),
        PathSegment::EllipticalArc {
            rx,
            ry,
            x_axis_rotation,
            x,
            y,
            ..
        } => finite(&[rx, ry, x_axis_rotation, x, y]),
        PathSegment::ClosePath { .. } => Ok(()),
    }
}

fn rotate(x: f64, y: f64, angle_rad: f64) -> (f64, f64) {
    let rotated_x = x * angle_rad.cos() - y * angle_rad.sin();
    let rotated_y = x * angle_rad.sin() + y * angle_rad.cos();
    (rotated_x, rotated_y)
}

fn normalized_arc_angle(ratio: f64) -> f64 {
    // path-data-parser normalizes each asin input with parseFloat(value.toFixed(9)).
    let mut buffer = ryu_js::Buffer::new();
    let rounded = buffer
        .format_to_fixed(ratio, 9)
        .parse::<f64>()
        .expect("ryu-js formats a valid floating-point value");
    if rounded.is_finite() {
        rounded.clamp(-1.0, 1.0).asin()
    } else {
        rounded.asin()
    }
}

#[allow(clippy::too_many_arguments)]
fn arc_to_cubic_curves(
    mut x1: f64,
    mut y1: f64,
    mut x2: f64,
    mut y2: f64,
    mut r1: f64,
    mut r2: f64,
    angle: f64,
    large_arc_flag: bool,
    sweep_flag: bool,
    recursive: Option<[f64; 4]>,
) -> Vec<Vec<f64>> {
    let angle_rad = angle.to_radians();
    let mut params: Vec<Vec<f64>> = vec![];
    let (mut f1, mut f2, cx, cy);
    let mut recovered_endpoint = None;

    if let Some(rec) = recursive {
        f1 = rec[0];
        f2 = rec[1];
        cx = rec[2];
        cy = rec[3];
    } else {
        let start = (x1, y1);
        let end = (x2, y2);
        (x1, y1) = rotate(x1, y1, -angle_rad);
        (x2, y2) = rotate(x2, y2, -angle_rad);
        let x = (x1 - x2) / 2.0;
        let y = (y1 - y2) / 2.0;
        let mut h = (x * x) / (r1 * r1) + (y * y) / (r2 * r2);
        if h > 1.0 {
            h = h.sqrt();
            r1 *= h;
            r2 *= h;
        }
        let sign = if large_arc_flag == sweep_flag {
            -1.0
        } else {
            1.0
        };
        let r1_pow = r1.powi(2);
        let r2_pow = r2.powi(2);
        let left = r1_pow * r2_pow - r1_pow * y * y - r2_pow * x * x;
        let right = r1_pow * y * y + r2_pow * x * x;

        let k = sign * (left / right).abs().sqrt();

        cx = k * r1 * y / r2 + (x1 + x2) / 2.0;
        cy = k * -r2 * x / r1 + (y1 + y2) / 2.0;

        f1 = normalized_arc_angle((y1 - cy) / r2);
        f2 = normalized_arc_angle((y2 - cy) / r2);

        if x1 < cx {
            f1 = PI - f1;
        }
        if x2 < cx {
            f2 = PI - f2;
        }

        if f1 < 0.0 {
            f1 += PI * 2.0;
        }
        if f2 < 0.0 {
            f2 += PI * 2.0;
        }

        if sweep_flag && f1 > f2 {
            f1 -= PI * 2.0;
        }
        if !sweep_flag && f2 > f1 {
            f2 -= PI * 2.0;
        }

        if large_arc_flag && f1 == f2 && start != end {
            // Near an ellipse extremum the rounded sine can hide a nearly full turn.
            // Scale the center-relative coordinates to recover the ellipse parameter.
            f1 = ((y1 - cy) / r2).atan2((x1 - cx) / r1);
            let end_angle = ((y2 - cy) / r2).atan2((x2 - cx) / r1);
            let difference = (end_angle - f1).abs();
            let sweep = difference.max(2.0 * PI - difference);
            f2 = if sweep_flag { f1 + sweep } else { f1 - sweep };
            recovered_endpoint = Some(end);
        }
    }

    let mut df = f2 - f1;
    if df.abs() > (PI * 120.0 / 180.0) {
        let f2old = f2;
        let x2old = x2;
        let y2old = y2;

        if sweep_flag && f2 > f1 {
            f2 = f1 + (PI * 120.0 / 180.0);
        } else {
            f2 = f1 - (PI * 120.0 / 180.0);
        }

        x2 = cx + r1 * f2.cos();
        y2 = cy + r2 * f2.sin();
        params = arc_to_cubic_curves(
            x2,
            y2,
            x2old,
            y2old,
            r1,
            r2,
            angle,
            false,
            sweep_flag,
            Some([f2, f2old, cx, cy]),
        );
    }

    df = f2 - f1;

    let c1 = f1.cos();
    let s1 = f1.sin();
    let c2 = f2.cos();
    let s2 = f2.sin();
    let t = (df / 4.0).tan();
    let hx = 4.0 / 3.0 * r1 * t;
    let hy = 4.0 / 3.0 * r2 * t;

    let m1 = [x1, y1];
    let mut m2 = vec![x1 + hx * s1, y1 - hy * c1];
    let m3 = vec![x2 + hx * s2, y2 - hy * c2];
    let m4 = vec![x2, y2];

    m2[0] = 2.0 * m1[0] - m2[0];
    m2[1] = 2.0 * m1[1] - m2[1];

    if recursive.is_some() {
        let mut ret_val = vec![m2, m3, m4];
        ret_val.append(&mut params);
        ret_val
    } else {
        let mut ret_val = vec![m2, m3, m4];
        ret_val.append(&mut params);
        let mut curves = vec![];
        for i in (0..ret_val.len()).step_by(3) {
            let r1 = rotate(ret_val[i][0], ret_val[i][1], angle_rad);
            let r2 = rotate(ret_val[i + 1][0], ret_val[i + 1][1], angle_rad);
            let r3 = rotate(ret_val[i + 2][0], ret_val[i + 2][1], angle_rad);
            curves.push(vec![r1.0, r1.1, r2.0, r2.1, r3.0, r3.1]);
        }
        if let Some(((x, y), last)) = recovered_endpoint.zip(curves.last_mut()) {
            last[4] = x;
            last[5] = y;
        }
        curves
    }
}

#[cfg(test)]
mod tests {
    use svgtypes::{PathParser, PathSegment};

    use super::{absolutize, normalize, normalized_arc_angle};
    use crate::points_on_path::normalized_path_with_control;
    use crate::work::UnlimitedWork;

    #[test]
    fn absolutize_handles_relative_segments() {
        let path: String = "m 0 0 c 3 -0.6667 6 -1.3333 9 -2 a 1 1 0 0 0 -8 -1 a 1 1 0 0 0 -2 0 l 0 4 v 2 h 8 q 4 -10 9 -5 t -6 8 z".into();
        let path_segments: Vec<PathSegment> = PathParser::from(path.as_ref()).flatten().collect();
        let mut absolute = absolutize(path_segments.iter());

        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::MoveTo {
                abs: true,
                x: 0.0,
                y: 0.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::CurveTo {
                abs: true,
                x1: 3.0,
                y1: -0.6667,
                x2: 6.0,
                y2: -1.3333,
                x: 9.0,
                y: -2.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::EllipticalArc {
                abs: true,
                rx: 1.0,
                ry: 1.0,
                x_axis_rotation: 0.0,
                large_arc: false,
                sweep: false,
                x: 1.0,
                y: -3.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::EllipticalArc {
                abs: true,
                rx: 1.0,
                ry: 1.0,
                x_axis_rotation: 0.0,
                large_arc: false,
                sweep: false,
                x: -1.0,
                y: -3.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::LineTo {
                abs: true,
                x: -1.0,
                y: 1.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::VerticalLineTo { abs: true, y: 3.0 }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::HorizontalLineTo { abs: true, x: 7.0 }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::Quadratic {
                abs: true,
                x1: 11.0,
                y1: -7.0,
                x: 16.0,
                y: -2.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::SmoothQuadratic {
                abs: true,
                x: 10.0,
                y: 6.0
            }
        );
        assert_eq!(
            absolute.next().unwrap(),
            PathSegment::ClosePath { abs: true }
        );
    }

    #[test]
    fn normalize_converts_to_cubic_segments() {
        let path: String = "M5.5.5A.5.5 0 016 0h4a.5.5 0 010 1H9v1.07a7.002 7.002 0 013.537 12.26l.817.816a.5.5 0 01-.708.708l-.924-.925A6.967 6.967 0 018 16a6.967 6.967 0 01-3.722-1.07l-.924.924a.5.5 0 01-.708-.708l.817-.816A7.002 7.002 0 017 2.07V1H5.999a.5.5 0 01-.5-.5z".into();
        let path_segments: Vec<PathSegment> = PathParser::from(path.as_ref()).flatten().collect();
        let absolute = absolutize(path_segments.iter());
        let mut normalized = normalize(absolute);

        assert_eq!(
            normalized.next().unwrap(),
            PathSegment::MoveTo {
                abs: true,
                x: 5.5,
                y: 0.5
            }
        );
        assert!(matches!(
            normalized.next().unwrap(),
            PathSegment::CurveTo { abs: true, .. }
        ));
    }

    #[test]
    fn arc_angles_preserve_javascript_decimal_rounding_boundaries() {
        for (ratio, normalized) in [
            (0.9999999995_f64, 0.999999999_f64),
            (1.0 / 1024.0, 0.000976563),
            (-1.0 / 1024.0, -0.000976563),
        ] {
            assert_eq!(normalized_arc_angle(ratio), normalized.asin());
        }
    }

    #[test]
    fn normalize_clamps_rounded_arc_ratios_outside_the_asin_domain() {
        let path = "M0 100000 A.01 .01 0 0 1 .01 100000.01";
        let segments = normalized_path_with_control(path, &mut UnlimitedWork).unwrap();
        assert!(matches!(
            segments.as_slice(),
            [
                PathSegment::MoveTo { .. },
                PathSegment::CurveTo {
                    x: 0.01,
                    y: 100000.01,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn normalize_keeps_near_full_arc_sweeps_and_exact_endpoints() {
        for (path, end, direction) in [
            ("M0 0 A100 100 0 1 1 .001 0", (0.001, 0.0), -1.0),
            ("M0 0 A100 100 0 1 0 .001 0", (0.001, 0.0), 1.0),
            ("M0 0 A100 70 45 1 1 .001 .001", (0.001, 0.001), -1.0),
        ] {
            let segments = normalized_path_with_control(path, &mut UnlimitedWork).unwrap();
            let [PathSegment::MoveTo { .. }, PathSegment::CurveTo { y: first_y, .. }, PathSegment::CurveTo { .. }, PathSegment::CurveTo { x, y, .. }] =
                segments.as_slice()
            else {
                panic!("expected three cubics for {path}, got {segments:?}");
            };
            assert!(first_y * direction > 100.0, "{path}");
            assert_eq!((*x, *y), end, "{path}");
        }
    }

    #[test]
    fn normalize_keeps_small_rounded_rectangle_arcs_finite() {
        let path = "M -31.4 -31.5 H 31.4 A 0.1 0.1 0 0 1 31.5 -31.4 V 31.4 A 0.1 0.1 0 0 1 31.4 31.5 H -31.4 A 0.1 0.1 0 0 1 -31.5 31.4 V -31.4 A 0.1 0.1 0 0 1 -31.4 -31.5 Z";
        let segments: Vec<_> = PathParser::from(path).map(Result::unwrap).collect();
        let curves: Vec<_> = normalize(absolutize(segments.iter()))
            .filter_map(|segment| match segment {
                PathSegment::CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                    ..
                } => Some([x1, y1, x2, y2, x, y]),
                _ => None,
            })
            .collect();

        assert_eq!(curves.len(), 4);
        for (curve, endpoint) in
            curves
                .iter()
                .zip([[31.5, -31.4], [31.4, 31.5], [-31.5, 31.4], [-31.4, -31.5]])
        {
            assert!(
                curve.iter().all(|coordinate| coordinate.is_finite()),
                "{curve:?}"
            );
            assert_eq!(curve[4..], endpoint);
        }
    }

    #[test]
    fn normalize_arc_no_nan_control_points() {
        for path in [
            "M0 0 A7 7 30 0 0 -7 0",
            "M0 0 A6 3 90 0 0 -3 -6",
            "M170 39 A34 5 180 0 0 170 155",
        ] {
            let segments: Vec<PathSegment> = PathParser::from(path).flatten().collect();
            for segment in normalize(absolutize(segments.iter())) {
                if let PathSegment::CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                    ..
                } = segment
                {
                    assert!(
                        x1.is_finite()
                            && y1.is_finite()
                            && x2.is_finite()
                            && y2.is_finite()
                            && x.is_finite()
                            && y.is_finite(),
                        "non-finite control point in {path}: {segment:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn normalize_reflects_consecutive_smooth_cubic_and_quadratic_chains() {
        let cubic_segments: Vec<PathSegment> =
            PathParser::from("M0 0 C 5 10 15 10 20 0 S 35 -10 40 0 S 55 10 60 0")
                .flatten()
                .collect();
        let cubic_out: Vec<PathSegment> = normalize(absolutize(cubic_segments.iter())).collect();
        assert_eq!(
            cubic_out,
            vec![
                PathSegment::MoveTo {
                    abs: true,
                    x: 0.0,
                    y: 0.0,
                },
                PathSegment::CurveTo {
                    abs: true,
                    x1: 5.0,
                    y1: 10.0,
                    x2: 15.0,
                    y2: 10.0,
                    x: 20.0,
                    y: 0.0,
                },
                PathSegment::CurveTo {
                    abs: true,
                    x1: 25.0,
                    y1: -10.0,
                    x2: 35.0,
                    y2: -10.0,
                    x: 40.0,
                    y: 0.0,
                },
                PathSegment::CurveTo {
                    abs: true,
                    x1: 45.0,
                    y1: 10.0,
                    x2: 55.0,
                    y2: 10.0,
                    x: 60.0,
                    y: 0.0,
                },
            ]
        );

        let quad_segments: Vec<PathSegment> = PathParser::from("M0 0 Q 10 20 20 0 T 40 0 T 60 0")
            .flatten()
            .collect();
        let quad_out: Vec<PathSegment> = normalize(absolutize(quad_segments.iter())).collect();
        // Reflected quadratic control points are (30, -20) then (50, 20);
        // converted to cubics, the second T must bulge positively in y (y1 > 0, y2 > 0).
        match quad_out.as_slice() {
            [PathSegment::MoveTo { .. }, PathSegment::CurveTo { y1: q0_y1, .. }, PathSegment::CurveTo { y1: q1_y1, .. }, PathSegment::CurveTo {
                x1: q2_x1,
                y1: q2_y1,
                x2: q2_x2,
                y2: q2_y2,
                x: q2_x,
                y: q2_y,
                ..
            }] => {
                assert!(*q0_y1 > 0.0);
                assert!(*q1_y1 < 0.0);
                assert!((*q2_x1 - (40.0 + 20.0 / 3.0)).abs() < 1e-9);
                assert!((*q2_y1 - (40.0 / 3.0)).abs() < 1e-9);
                assert!((*q2_x2 - (60.0 - 20.0 / 3.0)).abs() < 1e-9);
                assert!((*q2_y2 - (40.0 / 3.0)).abs() < 1e-9);
                assert_eq!((*q2_x, *q2_y), (60.0, 0.0));
            }
            other => panic!("expected MoveTo + 3 CurveTo segments, got {other:?}"),
        }
    }
}
