use super::clearance::{self, EdgeClearance};
use super::operation::DetourBudget;
use super::pen::{Pen, RouteOutput, circular_arc, svg_cubic, svg_point, svg_quarter};
use super::step::{
    ALIGN_EPS, RightAngle, StepCrossbar, Terminal, aligned, caption_crossbar, has_offset_leg,
    move_step, position, prepare_body, push_knot, shrink_smoothing_scale, steep_crossbar, steps,
    sweep_curve, sweep_shortcut, unmarked,
};
use super::{
    CurveTerminals, RouteCommandError, RoutePaintError, RoutePaintMode, RoutePaintRequest,
    RoutePaintScratch, RoutePaintWork, RouteStyle,
};
use crate::Bounds;
use crate::route_types::{KnotKind, RoutePoint};
use kurbo::{Point, Rect};

type Terminals<'a> = (Option<&'a Terminal>, Option<&'a Terminal>);

impl<'a> RoutePaintRequest<'a> {
    pub(super) fn paint_route<'work, E>(
        self,
        scratch: &mut RoutePaintScratch,
        mode: RoutePaintMode,
        work: RoutePaintWork<'work>,
        mut paint: impl FnMut(
            RoutePaintRequest<'work>,
            &mut RoutePaintScratch,
            bool,
            &mut DetourBudget<'work>,
        ) -> Result<Bounds, RouteCommandError<E>>,
    ) -> Result<Bounds, RouteCommandError<E>>
    where
        'a: 'work,
    {
        let request = RoutePaintRequest {
            clearance: self.clearance.map(|guard| guard.with_work(work)),
            ..self
        };
        let measure_length = scratch.measure_length;
        let record_segments = scratch.record_segments;
        let smooth = request.style == RouteStyle::Curved
            && matches!(request.curve_terminals, CurveTerminals::Smooth);
        let shortcuts = mode == RoutePaintMode::Solved && cfg!(feature = "layout-shoal") && smooth;
        let mut budget = DetourBudget::new(work, shortcuts);
        let mut attempt = |route| {
            scratch.measure_length = measure_length;
            scratch.record_segments = record_segments;
            paint(route, scratch, smooth, &mut budget)
        };
        let result = match attempt(request) {
            Err(RouteCommandError::Geometry(RoutePaintError::NoClearDetour))
                if mode == RoutePaintMode::Solved =>
            {
                request.recover(attempt)
            }
            result => result,
        };
        let result = result.and_then(|bounds| {
            work.debit(0)?;
            Ok(bounds)
        });
        if result.is_err() {
            scratch.measured_length = None;
            scratch.segments.clear();
        }
        result
    }

    fn recover<E>(
        self,
        mut attempt: impl FnMut(Self) -> Result<Bounds, RouteCommandError<E>>,
    ) -> Result<Bounds, RouteCommandError<E>> {
        let Some(guard) = self.clearance else {
            return Err(RoutePaintError::NoClearDetour.into());
        };
        let style = if self.style.stepped() || matches!(self.style, RouteStyle::Rounded(_)) {
            RouteStyle::Step
        } else {
            RouteStyle::Linear
        };
        // Keep all obstacles while reducing hard outsets. Restore the full outset when
        // retrying with same-face sibling markers exempted, then with only hard obstacles.
        for guard in std::iter::once(guard)
            .chain(guard.with_terminal_recovery(self.sides))
            .chain(std::iter::once(guard.hard_obstacles_only()))
            .flat_map(EdgeClearance::with_relaxed_outsets)
        {
            match attempt(Self {
                style,
                clearance: Some(guard),
                ..self
            }) {
                Err(RouteCommandError::Geometry(RoutePaintError::NoClearDetour)) => {}
                result => return result,
            }
        }
        Err(RoutePaintError::NoClearDetour.into())
    }

    pub(super) fn paint_sectioned<'output, E>(
        self,
        scratch: &'output mut RoutePaintScratch,
        output: RouteOutput<'output, E>,
        smooth: bool,
        budget: &mut DetourBudget<'a>,
    ) -> Result<Bounds, RouteCommandError<E>> {
        let Self {
            points,
            sides,
            style,
            markers,
            stitches,
            clearance,
            ..
        } = self;
        let measure_length = std::mem::take(&mut scratch.measure_length);
        scratch.measured_length = None;
        scratch.segments.clear();
        let record_segments = std::mem::take(&mut scratch.record_segments);
        budget.work.debit(0)?;
        if points.len() < 2
            || [markers.0, markers.1].iter().any(|marker| {
                [marker.trim, marker.depth, marker.width]
                    .iter()
                    .any(|n| !n.is_finite() || *n < 0.0)
            })
            || matches!(style, RouteStyle::Rounded(radius) if !radius.is_finite() || radius < 0.0)
        {
            return Err(RoutePaintError::InvalidGeometry.into());
        }
        let last = points.len() - 1;
        let start = Terminal::new(points[0], sides.0, markers.0, smooth);
        let end = Terminal::new(points[last], sides.1, markers.1, smooth);
        let mut painter = SectionPainter {
            pen: Pen::new(
                start.shaft_end(),
                smooth && style == RouteStyle::Curved,
                measure_length && !matches!(style, RouteStyle::Rounded(_)),
                output,
                record_segments.then_some(&mut scratch.segments),
                budget.work,
            ),
            style,
            clearance,
            candidates: &mut scratch.candidates,
            budget,
        };
        let (knots, body) = (&mut scratch.knots, &mut scratch.body);
        let mut begin = 0;
        for finish in stitches
            .iter()
            .map(|stitch| stitch.point as usize)
            .chain(std::iter::once(last))
        {
            // A shared stitch can appear twice in the same route.
            if finish == begin {
                continue;
            }
            painter.draw_section(
                points
                    .get(begin..=finish)
                    .ok_or(RoutePaintError::InvalidGeometry)?,
                (
                    (begin == 0).then_some(&start),
                    (finish == last).then_some(&end),
                ),
                knots,
                body,
            )?;
            painter.pen.flush_line()?;
            begin = finish;
        }
        let length = painter.pen.length.filter(|length| length.is_finite());
        let bounds = painter.pen.finish()?;
        scratch.measured_length = length;
        Ok(bounds)
    }
}

pub(super) struct SectionPainter<'output, 'scratch, 'work, E> {
    pub(super) pen: Pen<'output, 'work, E>,
    pub(super) style: RouteStyle,
    pub(super) clearance: Option<EdgeClearance<'work>>,
    pub(super) candidates: &'scratch mut Vec<Rect>,
    pub(super) budget: &'scratch mut DetourBudget<'work>,
}

impl<E> SectionPainter<'_, '_, '_, E> {
    pub(super) fn draw_section(
        &mut self,
        points: &[RoutePoint],
        terminals: Terminals<'_>,
        route: &mut Vec<RoutePoint>,
        body: &mut Vec<RoutePoint>,
    ) -> Result<(), RouteCommandError<E>> {
        let work = self.budget.work;
        let style = self.style;
        let clearance = self.clearance;
        route.clear();
        work.debit(points.len())?;
        RoutePaintWork::try_reserve_route(route, points.len())?;
        for &point in points {
            if !position(point).is_finite() {
                return Err(RoutePaintError::InvalidGeometry.into());
            }
            push_knot(route, point);
        }
        if route.len() <= 2
            && let (Some(start), Some(end)) = terminals
            && unmarked(start.marker)
            && unmarked(end.marker)
            && (route.len() == 1 || svg_point(start.tip) == svg_point(end.tip))
        {
            return self.direct_shaft(end.tip);
        }
        if route.len() < 2 {
            return (terminals.0.is_none() && terminals.1.is_none())
                .then_some(())
                .ok_or(RoutePaintError::InvalidGeometry.into());
        }
        let mut start = terminals.0.copied();
        let mut end = terminals.1.copied();
        let crossbar = if style != RouteStyle::Curved || start.is_some_and(|start| !start.smooth) {
            StepCrossbar::from_knots(route)
        } else {
            None
        };
        if let (Some(start), Some(end)) = (&mut start, &mut end)
            && start.normal == -end.normal
            && (route.len() == 2 || crossbar.is_some_and(|step| step.follows(start.normal)))
        {
            let from = start.shaft_end();
            let to = end.shaft_end();
            let gap = (to - from).dot(start.normal);
            let on_axis = (end.tip - start.tip).cross(start.normal).abs() <= ALIGN_EPS;
            let unmarked = unmarked(start.marker) && unmarked(end.marker);
            // Subtracting two large shaft coordinates can lose a few ulps of marker runway.
            let scale = from
                .to_vec2()
                .dot(start.normal)
                .abs()
                .max(to.to_vec2().dot(start.normal).abs());
            let tolerance = 16.0 * f64::EPSILON * scale.max(1.0);
            if !gap.is_finite() || gap < 0.0 || gap == 0.0 && on_axis && !unmarked {
                return Err(RoutePaintError::InvalidGeometry.into());
            }
            let required = start.marker.depth + end.marker.depth;
            if on_axis {
                if start.marker.depth.max(end.marker.depth) - gap > tolerance {
                    return Err(RoutePaintError::InvalidGeometry.into());
                }
                if !self.blocked_line(to)? {
                    self.pen.start_path(2, RouteStyle::Linear)?;
                    return self.pen.contact_line(to);
                }
                // A blocked straight runway needs room to keep both marker approaches intact.
                if gap <= required {
                    return Err(RoutePaintError::NoClearDetour.into());
                }
            }
            if start.lead() + end.lead() >= gap {
                let free_run = gap - required;
                if free_run < 0.0 {
                    return Err(RoutePaintError::InvalidGeometry.into());
                }
                start.lead_limit = start.marker.depth + free_run / 4.0;
                end.lead_limit = end.marker.depth + free_run / 4.0;
            }
        }
        let terminals = (start.as_ref(), end.as_ref());
        if let (Some(step), (Some(start), Some(end))) = (crossbar, terminals) {
            move_step(style, route, step, (start, end), clearance)?;
        }
        if style.stepped() {
            if style != RouteStyle::Step
                && terminals.0.is_none()
                && terminals.1.is_none()
                && let Some(guard) = clearance
                && let Some(path) = caption_crossbar(route, style, guard)?
            {
                route.clear();
                work.reserve_route(route, path.len())?;
                route.extend(path);
            }
            if has_offset_leg(route) {
                steps(body, style, route, terminals, clearance, work)?;
                std::mem::swap(route, body);
            }
        }
        prepare_body(route, body, terminals, work)?;
        // Inserting a normal shaft can create an offset leg even on an orthogonal route.
        if style.stepped() && has_offset_leg(body) {
            steps(route, style, body, (None, None), clearance, work)?;
            std::mem::swap(route, body);
        }
        self.pen.start_path(body.len(), style)?;
        let end = terminals.1.map(Terminal::shaft_end);
        if let Some(guard) = clearance
            && (style.stepped() || style == RouteStyle::Linear)
        {
            return self.draw_polyline(body, end, guard);
        }
        self.fixed_line(position(body[0]))?;
        self.draw_body(body, terminals)?;
        if let Some(end) = end {
            self.fixed_line(end)?;
        }
        Ok(())
    }

    fn blocked_line(&self, to: Point) -> Result<bool, RoutePaintError> {
        self.clearance
            .map_or(Ok(false), |guard| guard.blocks_line(self.pen.at, to))
    }

    fn direct_shaft(&mut self, to: Point) -> Result<(), RouteCommandError<E>> {
        if self.blocked_line(to)? {
            return Err(RoutePaintError::NoClearDetour.into());
        }
        self.pen.start_path(2, RouteStyle::Linear)?;
        self.pen.contact_line(to)
    }

    fn fixed_line(&mut self, to: Point) -> Result<(), RouteCommandError<E>> {
        if self.blocked_line(to)? {
            return Err(RoutePaintError::NoClearDetour.into());
        }
        self.pen.line(to)
    }

    fn detour_to(
        &mut self,
        to: Point,
        guard: EdgeClearance<'_>,
        orthogonal: bool,
    ) -> Result<(), RouteCommandError<E>> {
        for point in guard.detour(self.pen.at, to, orthogonal, self.budget)? {
            self.pen.line(point)?;
        }
        Ok(())
    }

    fn line_or_detour(&mut self, to: Point) -> Result<(), RouteCommandError<E>> {
        if let Some(guard) = self.clearance
            && guard.blocks_line(self.pen.at, to)?
        {
            self.detour_to(to, guard, matches!(self.style, RouteStyle::Rounded(_)))
        } else {
            self.pen.line(to)
        }
    }

    fn draw_body(
        &mut self,
        body: &[RoutePoint],
        terminals: Terminals<'_>,
    ) -> Result<(), RouteCommandError<E>> {
        let style = self.style;
        let shortcut = self.clearance.filter(|guard| guard.can_shortcut_sweep());
        let mut merged_through = 0;
        let mut turn_candidates_until = 0;
        for i in 1..body.len() {
            if i <= merged_through {
                continue;
            }
            let p = position(body[i]);
            if matches!(style, RouteStyle::Curved | RouteStyle::Rounded(_))
                && let Some(turn) = RightAngle::at(body, i)
            {
                let mut charge_full = true;
                if let Some(guard) = self.clearance
                    && i >= turn_candidates_until
                {
                    turn_candidates_until = self.collect_turns(body, i, terminals, guard)?;
                    charge_full = false;
                }
                self.draw_turn(body, i, turn, terminals, charge_full)?;
            } else if style == RouteStyle::Curved && !aligned(position(body[i - 1]), p) {
                if let Some(guard) = shortcut
                    && self.budget.can_try_shortcut()
                    && let Some((curve, through)) = sweep_shortcut(self.pen.at, body, i, terminals)
                    && guard.allows_sweep_shortcut(curve, self.budget)?
                {
                    if aligned(curve.p0, curve.p3) {
                        self.pen.line(curve.p3)?;
                    } else {
                        self.pen.cubic(curve.p1, curve.p2, curve.p3)?;
                    }
                    merged_through = through;
                } else {
                    self.sweep(body[i], body[i - 1].kind == KnotKind::ContourDeparture)?;
                }
            } else {
                self.line_or_detour(p)?;
            }
        }
        Ok(())
    }

    fn draw_polyline(
        &mut self,
        body: &[RoutePoint],
        end: Option<Point>,
        guard: EdgeClearance<'_>,
    ) -> Result<(), RouteCommandError<E>> {
        const LEGS: usize = 4;
        let orthogonal = self.style.stepped();
        let mut targets = body.iter().copied().map(position).chain(end);
        let count = body.len() + usize::from(end.is_some());
        // Include the fixed terminal stubs in the batch so they share the index traversal.
        for begin in (0..count).step_by(LEGS) {
            let mut points = [self.pen.at; LEGS + 1];
            let trace = &mut points[..=(count - begin).min(LEGS)];
            for (point, target) in trace[1..].iter_mut().zip(targets.by_ref()) {
                *point = target;
            }
            if trace.len() > 2
                && (!orthogonal || trace.windows(2).all(|pair| aligned(pair[0], pair[1])))
                && !guard.blocks_path(trace)?
            {
                for &point in &trace[1..] {
                    self.pen.line(point)?;
                }
                continue;
            }
            for (offset, &point) in trace[1..].iter().enumerate() {
                let index = begin + offset;
                if index == 0 || index == body.len() {
                    self.fixed_line(point)?;
                } else if (orthogonal && !aligned(self.pen.at, point))
                    || guard.blocks_line(self.pen.at, point)?
                {
                    // Obstructed interior knots can be dropped. Terminals and stitches stay fixed.
                    if index + 1 < body.len() && guard.blocks_line(point, point)? {
                        continue;
                    }
                    self.detour_to(point, guard, orthogonal)?;
                } else {
                    self.pen.line(point)?;
                }
            }
        }
        Ok(())
    }

    fn collect_turns(
        &mut self,
        body: &[RoutePoint],
        i: usize,
        terminals: Terminals<'_>,
        guard: EdgeClearance<'_>,
    ) -> Result<usize, RoutePaintError> {
        const TURN_BATCH: usize = 8;
        let mut boxes = [Rect::ZERO; TURN_BATCH];
        let mut count = 0;
        let mut scan = i;
        while scan < body.len() && count < TURN_BATCH {
            if scan > i && !aligned(position(body[scan - 1]), position(body[scan])) {
                break;
            }
            if let Some(turn) = RightAngle::at(body, scan) {
                boxes[count] = match self.style {
                    RouteStyle::Rounded(radius) => {
                        let r = radius.min(turn.before).min(turn.after);
                        let p = position(body[scan]);
                        let svg = svg_quarter(
                            p - turn.incoming * r,
                            p + turn.outgoing * r,
                            r,
                            turn.incoming.cross(turn.outgoing) > 0.0,
                        );
                        circular_arc(&svg)?
                            .map_or(Rect::from_points(svg.from, svg.to), |(_, bounds)| bounds)
                    }
                    _ => {
                        clearance::control_bounds(svg_cubic(turn.cubic(body, scan, terminals)(1.0)))
                    }
                };
                count += 1;
            }
            scan += 1;
        }
        guard.collect_candidates_multi(&boxes[..count], self.candidates)?;
        Ok(scan)
    }

    fn draw_turn(
        &mut self,
        body: &[RoutePoint],
        i: usize,
        turn: RightAngle,
        terminals: Terminals<'_>,
        charge_full: bool,
    ) -> Result<(), RouteCommandError<E>> {
        let p = position(body[i]);
        let guard = self.clearance;
        if let RouteStyle::Rounded(radius) = self.style {
            let r = radius.min(turn.before).min(turn.after);
            let (u, v) = (turn.incoming, turn.outgoing);
            let clockwise = u.cross(v) > 0.0;
            let blocked = |scale, charge| {
                guard.map_or(Ok(false), |guard| {
                    let r = r * scale;
                    guard.candidates_block_quarter(
                        self.candidates,
                        svg_quarter(p - u * r, p + v * r, r, clockwise),
                        charge,
                    )
                })
            };
            let scale = smoothing_scale(blocked, charge_full)?;
            if let Some(r) = scale.map(|scale| r * scale).filter(|r| *r > 1e-6) {
                let start = p - u * r;
                if !self.blocked_line(start)? {
                    self.pen.line(start)?;
                    return self.pen.quarter_arc(r, clockwise, p + v * r);
                }
            }
        } else {
            let curve = turn.cubic(body, i, terminals);
            let blocked = |scale, charge| {
                guard.map_or(Ok(false), |guard| {
                    guard.candidates_block_cubic(self.candidates, curve(scale), charge)
                })
            };
            if let Some(scale) = smoothing_scale(blocked, charge_full)?.filter(|scale| *scale > 0.0)
            {
                let safe = curve(scale);
                if !self.blocked_line(safe.p0)? {
                    self.pen.line(safe.p0)?;
                    return self.pen.cubic(safe.p1, safe.p2, safe.p3);
                }
            }
        }
        // Smoothing could not clear the corner or its approach. Check the unsmoothed turn
        // and detour if necessary. A trapped fixed point yields a typed geometry error.
        self.line_or_detour(p)
    }

    fn sweep(
        &mut self,
        end: RoutePoint,
        contour_departure: bool,
    ) -> Result<(), RouteCommandError<E>> {
        if !contour_departure
            && let Some(guard) = self.clearance
            && let Some(turns) = steep_crossbar(self.pen.at, end, guard, self.candidates)?
        {
            for turn in turns {
                self.pen.line(turn.p0)?;
                self.pen.cubic(turn.p1, turn.p2, turn.p3)?;
            }
            return self.pen.line(position(end));
        }
        let target = position(end);
        let curve = |scale| sweep_curve(self.pen.at, end, contour_departure, scale);
        let full = curve(1.0);
        let sweep = if let Some(guard) = self.clearance
            && guard.blocks_cubic(full)?
        {
            guard
                .collect_candidates(clearance::control_bounds(svg_cubic(full)), self.candidates)?;
            let Some(scale) = shrink_smoothing_scale(|scale| {
                if scale == 0.0 {
                    guard.candidates_block_line(self.candidates, self.pen.at, target)
                } else {
                    guard.candidates_block_cubic(self.candidates, curve(scale), true)
                }
            })?
            else {
                return self.detour_to(target, guard, false);
            };
            if scale == 0.0 {
                return self.pen.line(target);
            }
            curve(scale)
        } else {
            full
        };
        self.pen.cubic(sweep.p1, sweep.p2, sweep.p3)
    }
}

fn smoothing_scale(
    blocked: impl Fn(f64, bool) -> Result<bool, RoutePaintError>,
    charge_full: bool,
) -> Result<Option<f64>, RoutePaintError> {
    if blocked(1.0, charge_full)? {
        shrink_smoothing_scale(|scale| blocked(scale, true))
    } else {
        Ok(Some(1.0))
    }
}
