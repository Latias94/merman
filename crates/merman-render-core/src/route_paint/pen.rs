use super::{RouteCommand, RouteCommandError, RoutePaintError, RoutePaintWork, RouteStyle};
use crate::Bounds;
use crate::number_format::canonicalize_number;
use crate::route_types::SVG_LENGTH_ACCURACY;
use kurbo::{
    Arc, CubicBez, Line, ParamCurveArclen, PathEl, PathSeg, Point, Rect, Shape, SvgArc, Vec2,
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::fmt::Write as _;

pub(super) enum RouteOutput<'a, E> {
    Svg(&'a mut String),
    Commands(&'a mut dyn FnMut(RouteCommand) -> Result<(), E>),
}

struct RouteString<'a, 'w> {
    target: &'a mut String,
    work: RoutePaintWork<'w>,
    error: Option<RoutePaintError>,
}

impl std::fmt::Write for RouteString<'_, '_> {
    fn write_str(&mut self, value: &str) -> std::fmt::Result {
        if let Err(error) = self.work.reserve_string(self.target, value.len()) {
            self.error = Some(error);
            return Err(std::fmt::Error);
        }
        self.target.push_str(value);
        Ok(())
    }
}

impl<E> RouteOutput<'_, E> {
    fn reserve_start(
        &mut self,
        points: usize,
        style: RouteStyle,
        work: RoutePaintWork<'_>,
    ) -> Result<(), RoutePaintError> {
        let Self::Svg(d) = self else {
            return Ok(());
        };
        // Size the first allocation from the simplified section, with room for controls on
        // curves. Later sections and unusually long coordinates can grow it as they are emitted.
        const MAX_INITIAL_BYTES: usize = 384;
        let bytes_per_point = match style {
            RouteStyle::Curved | RouteStyle::Spline(_) | RouteStyle::Rounded(_) => 48,
            _ => 24,
        };
        let capacity = points
            .checked_mul(bytes_per_point)
            .unwrap_or(MAX_INITIAL_BYTES)
            .min(MAX_INITIAL_BYTES);
        work.reserve_string(d, capacity)
    }

    fn write_command(
        &mut self,
        command: RouteCommand,
        work: RoutePaintWork<'_>,
    ) -> Result<(), RouteCommandError<E>> {
        work.debit(1)?;
        match self {
            Self::Svg(target) => {
                let mut d = RouteString {
                    target,
                    work,
                    error: None,
                };
                let result = match command {
                    RouteCommand::MoveTo(p) => write!(d, "M{},{}", p.x, p.y),
                    RouteCommand::LineTo(p) => write!(d, "L{},{}", p.x, p.y),
                    RouteCommand::CubicTo {
                        control1: a,
                        control2: b,
                        end,
                    } => write!(d, "C{},{} {},{} {},{}", a.x, a.y, b.x, b.y, end.x, end.y),
                    RouteCommand::QuarterArcTo {
                        radius,
                        clockwise,
                        end,
                    } => write!(
                        d,
                        "A{radius},{radius} 0 0,{} {},{}",
                        u8::from(clockwise),
                        end.x,
                        end.y
                    ),
                };
                result.map_err(|_| d.error.unwrap_or(RoutePaintError::InvalidGeometry).into())
            }
            Self::Commands(write) => write(command).map_err(RouteCommandError::Sink),
        }
    }
}

pub(super) struct Pen<'a, 'work, E> {
    output: RouteOutput<'a, E>,
    work: RoutePaintWork<'work>,
    started: bool,
    has_segment: bool,
    bounds: Bounds,
    pub(super) at: Point,
    emitted_at: Point,
    compact_lines: bool,
    pending_line: bool,
    pub(super) length: Option<f64>,
    segments: Option<&'a mut Vec<PathSeg>>,
}

pub(super) fn svg_point(point: Point) -> Point {
    Point::new(canonicalize_number(point.x), canonicalize_number(point.y))
}

pub(super) fn svg_cubic(curve: CubicBez) -> CubicBez {
    let [p0, p1, p2, p3] = [curve.p0, curve.p1, curve.p2, curve.p3].map(svg_point);
    CubicBez::new(p0, p1, p2, p3)
}

pub(super) fn svg_quarter(from: Point, to: Point, radius: f64, clockwise: bool) -> SvgArc {
    SvgArc {
        from: svg_point(from),
        to: svg_point(to),
        radii: Vec2::splat(canonicalize_number(radius)),
        x_rotation: 0.0,
        large_arc: false,
        sweep: clockwise,
    }
}

/// The snapped endpoints and radius can shift the circle away from the layout corner.
pub(super) fn circular_arc(svg: &SvgArc) -> Result<Option<(Arc, Rect)>, RoutePaintError> {
    let Some(arc) = Arc::from_svg_arc(svg) else {
        return Ok(None);
    };
    if !arc.center.is_finite()
        || !arc.radii.is_finite()
        || !arc.start_angle.is_finite()
        || !arc.sweep_angle.is_finite()
    {
        return Err(RoutePaintError::InvalidGeometry);
    }
    let r = arc.radii.x;
    let mut bounds = Rect::from_points(svg.from, svg.to);
    for (angle, offset) in [
        (0.0, Vec2::new(r, 0.0)),
        (FRAC_PI_2, Vec2::new(0.0, r)),
        (PI, Vec2::new(-r, 0.0)),
        (-FRAC_PI_2, Vec2::new(0.0, -r)),
    ] {
        let advance = (angle - arc.start_angle) * arc.sweep_angle.signum();
        if advance.rem_euclid(TAU) < arc.sweep_angle.abs() {
            bounds = bounds.union_pt(arc.center + offset);
        }
    }
    Ok(Some((arc, bounds)))
}

impl<'a, 'work, E> Pen<'a, 'work, E> {
    pub(super) fn new(
        at: Point,
        compact_lines: bool,
        measure_length: bool,
        output: RouteOutput<'a, E>,
        segments: Option<&'a mut Vec<PathSeg>>,
        work: RoutePaintWork<'work>,
    ) -> Self {
        let emitted_at = svg_point(at);
        Self {
            output,
            work,
            started: false,
            has_segment: false,
            bounds: Bounds {
                min_x: emitted_at.x,
                min_y: emitted_at.y,
                max_x: emitted_at.x,
                max_y: emitted_at.y,
            },
            at,
            emitted_at,
            compact_lines,
            pending_line: false,
            length: measure_length.then_some(0.0),
            segments,
        }
    }

    pub(super) fn start_path(
        &mut self,
        points: usize,
        style: RouteStyle,
    ) -> Result<(), RouteCommandError<E>> {
        if !self.started {
            if !self.at.is_finite() {
                return Err(RoutePaintError::InvalidGeometry.into());
            }
            self.output.reserve_start(points, style, self.work)?;
            self.output
                .write_command(RouteCommand::MoveTo(self.emitted_at), self.work)?;
            self.started = true;
        }
        Ok(())
    }

    fn include(&mut self, rect: Rect) -> Result<(), RoutePaintError> {
        if !rect.is_finite() {
            return Err(RoutePaintError::InvalidGeometry);
        }
        self.bounds.min_x = self.bounds.min_x.min(rect.x0);
        self.bounds.min_y = self.bounds.min_y.min(rect.y0);
        self.bounds.max_x = self.bounds.max_x.max(rect.x1);
        self.bounds.max_y = self.bounds.max_y.max(rect.y1);
        Ok(())
    }

    pub(super) fn line(&mut self, p: Point) -> Result<(), RouteCommandError<E>> {
        if !p.is_finite() {
            return Err(RoutePaintError::InvalidGeometry.into());
        }
        if p == self.at {
            return Ok(());
        }
        if self.pending_line {
            let join = svg_point(self.at);
            let (previous, next) = (join - self.emitted_at, svg_point(p) - join);
            if previous.cross(next) != 0.0 || previous.dot(next) < 0.0 {
                self.flush_line()?;
            }
        }
        self.at = p;
        self.pending_line = true;
        if !self.compact_lines {
            self.flush_line()?;
        }
        Ok(())
    }

    pub(super) fn flush_line(&mut self) -> Result<(), RouteCommandError<E>> {
        if std::mem::take(&mut self.pending_line) {
            let end = svg_point(self.at);
            if self.emitted_at != end {
                self.emit_line(end)?;
            }
        }
        Ok(())
    }

    pub(super) fn contact_line(&mut self, end: Point) -> Result<(), RouteCommandError<E>> {
        if !end.is_finite() {
            return Err(RoutePaintError::InvalidGeometry.into());
        }
        self.emit_line(svg_point(end))?;
        self.at = end;
        Ok(())
    }

    fn emit_line(&mut self, end: Point) -> Result<(), RouteCommandError<E>> {
        let line = Line::new(self.emitted_at, end);
        self.output
            .write_command(RouteCommand::LineTo(end), self.work)?;
        self.record_segment(PathSeg::Line(line))?;
        if let Some(length) = &mut self.length {
            *length += (end - self.emitted_at).hypot();
        }
        self.include(Rect::from_points(self.emitted_at, end))?;
        self.emitted_at = end;
        self.has_segment = true;
        Ok(())
    }

    fn record_segment(&mut self, segment: PathSeg) -> Result<(), RoutePaintError> {
        if let Some(segments) = &mut self.segments {
            self.work.reserve_route(segments, 1)?;
            segments.push(segment);
        }
        Ok(())
    }

    pub(super) fn cubic(
        &mut self,
        a: Point,
        b: Point,
        end: Point,
    ) -> Result<(), RouteCommandError<E>> {
        if !a.is_finite() || !b.is_finite() || !end.is_finite() {
            return Err(RoutePaintError::InvalidGeometry.into());
        }
        self.flush_line()?;
        let [a, b, emitted_end] = [a, b, end].map(svg_point);
        let curve = CubicBez::new(self.emitted_at, a, b, emitted_end);
        // A sweep whose controls progress monotonically has no interior extrema.
        let ordered = |p: f64, a: f64, b: f64, q: f64| {
            (p <= a && a <= b && b <= q) || (p >= a && a >= b && b >= q)
        };
        let bounds = if ordered(curve.p0.x, a.x, b.x, emitted_end.x)
            && ordered(curve.p0.y, a.y, b.y, emitted_end.y)
        {
            Rect::from_points(curve.p0, curve.p3)
        } else {
            curve.bounding_box()
        };
        self.include(bounds)?;
        self.output.write_command(
            RouteCommand::CubicTo {
                control1: a,
                control2: b,
                end: emitted_end,
            },
            self.work,
        )?;
        self.record_segment(PathSeg::Cubic(curve))?;
        if let Some(length) = &mut self.length {
            *length += curve.arclen(SVG_LENGTH_ACCURACY);
        }
        self.at = end;
        self.emitted_at = emitted_end;
        self.has_segment = true;
        Ok(())
    }

    pub(super) fn quarter_arc(
        &mut self,
        radius: f64,
        clockwise: bool,
        end: Point,
    ) -> Result<(), RouteCommandError<E>> {
        if !end.is_finite() || !radius.is_finite() || radius < 0.0 {
            return Err(RoutePaintError::InvalidGeometry.into());
        }
        self.flush_line()?;
        let svg = svg_quarter(self.emitted_at, end, radius, clockwise);
        let Some((arc, bounds)) = circular_arc(&svg)? else {
            return self.contact_line(end);
        };
        self.include(bounds)?;
        if self.segments.is_some() {
            // Match the cubic conversion used by kurbo's SVG path reader and stop on rejection.
            let mut from = svg.from;
            for element in arc.append_iter(0.1) {
                self.work.debit(1)?;
                if let PathEl::CurveTo(a, b, to) = element {
                    self.record_segment(PathSeg::Cubic(CubicBez::new(from, a, b, to)))?;
                    from = to;
                }
            }
        }
        self.output.write_command(
            RouteCommand::QuarterArcTo {
                radius: svg.radii.x,
                clockwise,
                end: svg.to,
            },
            self.work,
        )?;
        // The SVG parser measures its cubic approximation of the rounded arc parameters.
        self.length = None;
        self.at = end;
        self.emitted_at = svg.to;
        self.has_segment = true;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Bounds, RouteCommandError<E>> {
        self.flush_line()?;
        if !self.started {
            return Err(RoutePaintError::InvalidGeometry.into());
        }
        if !self.has_segment {
            // Preserve an explicit two-point shaft when both contacts snap to the same point.
            self.emit_line(self.emitted_at)?;
        }
        Ok(self.bounds)
    }
}
