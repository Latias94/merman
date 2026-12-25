use super::clearance::{self, BATCH_LEGS, EdgeClearance, MAX_CANDIDATE_BOXES, MAX_SECTION_BOXES};
use super::operation::DetourBudget;
use super::pen::{Pen, RouteOutput, circular_arc, svg_cubic, svg_point, svg_quarter};
use super::spline::{SplineSegment, emit_spline};
#[cfg(feature = "layout-shoal")]
use super::step::centered_crossbar;
use super::step::{
    ALIGN_EPS, RightAngle, StepCrossbar, Terminal, aligned, at, caption_crossbar, has_offset_leg,
    move_step, position, prepare_body, push_knot, shrink_smoothing_scale, steep_crossbar, steps,
    suppresses_crossbar, sweep_curve, sweep_shortcut, teardrop_self_loop, unmarked,
};
use super::{
    RouteCommandError, RoutePaintError, RoutePaintMode, RoutePaintRequest, RoutePaintScratch,
    RoutePaintWork, RouteStyle, SplineCurve,
};
use crate::Bounds;
use crate::route_types::{KnotKind, RoutePoint};
use kurbo::{CubicBez, Point, Rect};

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
        let smooth = request.style == RouteStyle::Curved && request.curve_terminals.is_smooth();
        let shortcuts = mode == RoutePaintMode::Solved && cfg!(feature = "layout-shoal") && smooth;
        let mut budget = DetourBudget::new(work, shortcuts);
        budget.certified_crossbar = mode == RoutePaintMode::CertifiedCenteredCrossbar;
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
            #[cfg(all(feature = "layout-shoal", any(test, feature = "test-support")))]
            match mode {
                RoutePaintMode::CertifiedSweep => {
                    super::ClearanceStats::update(|counts| counts.certified_direct += 1);
                }
                RoutePaintMode::CertifiedCenteredCrossbar => {
                    super::ClearanceStats::update(|counts| counts.certified_crossbar += 1);
                }
                _ => {}
            }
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
        let alternate_guards = || {
            guard
                .with_terminal_recovery(self.sides)
                .into_iter()
                .chain(std::iter::once(guard.hard_obstacles_only()))
                .flat_map(EdgeClearance::with_relaxed_outsets)
        };
        let rounded = matches!(self.style, RouteStyle::Rounded(_)).then(|| {
            guard
                .with_relaxed_outsets()
                .skip(1)
                .chain(alternate_guards())
                .map(|guard| (self.style, guard))
        });
        for (style, guard) in rounded.into_iter().flatten().chain(
            guard
                .with_relaxed_outsets()
                .chain(alternate_guards())
                .map(|guard| (style, guard)),
        ) {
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
        if let Some(guard) = clearance {
            guard.validate()?;
        }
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
        let (start_reach, end_reach) = self.curve_terminals.min_reaches();
        let start =
            Terminal::new(points[0], sides.0, markers.0, smooth).with_min_reach(start_reach);
        let end = Terminal::new(points[last], sides.1, markers.1, smooth).with_min_reach(end_reach);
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
            budget,
        };
        let mut buffers = SectionBuffers {
            route: &mut scratch.knots,
            body: &mut scratch.body,
            spline_points: &mut scratch.spline_points,
            batches: &mut scratch.candidates,
        };
        if let Some(batch) = buffers.batches.first_mut() {
            batch.regions.count = 0;
        }
        let mut begin = 0;
        for (index, finish) in section_ends(stitches, last).enumerate() {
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
                &mut buffers,
                (style == RouteStyle::Curved && finish < last).then(|| FollowingSections {
                    points,
                    stitches: &stitches[index + 1..],
                    begin: finish,
                    end,
                }),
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

fn section_ends(
    stitches: &[crate::route_types::BorderStitch],
    last: usize,
) -> impl Iterator<Item = usize> {
    stitches
        .iter()
        .map(|stitch| stitch.point as usize)
        .chain(std::iter::once(last))
}

pub(super) struct FollowingSections<'a> {
    points: &'a [RoutePoint],
    stitches: &'a [crate::route_types::BorderStitch],
    begin: usize,
    end: Terminal,
}

#[derive(Default)]
pub(super) struct SectionCandidates {
    regions: QueryRegions,
    obstacles: Vec<Rect>,
}

#[derive(Default)]
struct QueryRegions {
    boxes: [Rect; MAX_SECTION_BOXES],
    count: usize,
}

impl QueryRegions {
    fn as_slice(&self) -> &[Rect] {
        &self.boxes[..self.count]
    }

    fn include(&mut self, bounds: Rect) {
        self.boxes[self.count] = bounds;
        self.count += 1;
    }

    fn covers(&self, bounds: Rect) -> bool {
        self.as_slice().iter().any(|&region| {
            region.x0 <= bounds.x0
                && region.y0 <= bounds.y0
                && region.x1 >= bounds.x1
                && region.y1 >= bounds.y1
        })
    }

    fn include_following(
        &mut self,
        sections: FollowingSections<'_>,
        guard: EdgeClearance<'_>,
        work: RoutePaintWork<'_>,
    ) -> Result<(), RoutePaintError> {
        let last = sections.points.len() - 1;
        let mut begin = sections.begin;
        for finish in section_ends(sections.stitches, last)
            .take(MAX_CANDIDATE_BOXES.saturating_sub(self.count))
        {
            let Some(points) = sections.points.get(begin..=finish) else {
                break;
            };
            if points.len() < 2 {
                continue;
            }
            if finish - sections.begin > MAX_CANDIDATE_BOXES {
                break;
            }
            work.debit(points.len())?;
            let first = svg_point(position(points[0]));
            let mut bounds = Rect::from_points(first, first);
            for &point in &points[1..] {
                bounds = bounds.union_pt(svg_point(position(point)));
            }
            if finish == last {
                bounds = bounds
                    .union_pt(svg_point(sections.end.lead_end()))
                    .union_pt(svg_point(sections.end.shaft_end()));
            }
            if !bounds.is_finite() {
                break;
            }
            let pad = guard.cubic_hull_padding(bounds);
            let padded = bounds.inflate(pad, pad);
            if !padded.is_finite() {
                break;
            }
            self.include(padded);
            begin = finish;
        }
        Ok(())
    }
}

impl SectionCandidates {
    fn blocks_line(
        &self,
        guard: EdgeClearance<'_>,
        from: Point,
        to: Point,
    ) -> Result<bool, RoutePaintError> {
        if self.regions.covers(line_bounds(from, to)) {
            guard.candidates_block_line(&self.obstacles, from, to)
        } else {
            guard.blocks_line(from, to)
        }
    }

    fn blocks_cubic(
        &self,
        guard: EdgeClearance<'_>,
        curve: CubicBez,
    ) -> Result<bool, RoutePaintError> {
        if self
            .regions
            .covers(clearance::control_bounds(svg_cubic(curve)))
        {
            guard.candidates_block_cubic(&self.obstacles, curve)
        } else {
            guard.blocks_cubic(curve)
        }
    }
}

fn line_bounds(from: Point, to: Point) -> Rect {
    Rect::from_points(svg_point(from), svg_point(to))
}

pub(super) struct SectionBuffers<'a> {
    pub(super) route: &'a mut Vec<RoutePoint>,
    pub(super) body: &'a mut Vec<RoutePoint>,
    pub(super) spline_points: &'a mut Vec<Point>,
    pub(super) batches: &'a mut Vec<SectionCandidates>,
}

pub(super) struct SectionPainter<'output, 'scratch, 'work, E> {
    pub(super) pen: Pen<'output, 'work, E>,
    pub(super) style: RouteStyle,
    pub(super) clearance: Option<EdgeClearance<'work>>,
    pub(super) budget: &'scratch mut DetourBudget<'work>,
}

impl<E> SectionPainter<'_, '_, '_, E> {
    pub(super) fn draw_section(
        &mut self,
        points: &[RoutePoint],
        terminals: Terminals<'_>,
        buffers: &mut SectionBuffers<'_>,
        following: Option<FollowingSections<'_>>,
    ) -> Result<(), RouteCommandError<E>> {
        let SectionBuffers {
            route,
            body,
            spline_points,
            batches,
        } = buffers;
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
        let clamp_side_reach =
            |terminal: &mut Terminal, tip_knot: RoutePoint, next_knot: RoutePoint, len: usize| {
                if !terminal.smooth || terminal.min_reach <= 0.0 {
                    return;
                }
                if tip_knot.kind == KnotKind::ContourDeparture {
                    terminal.min_reach = 0.0;
                    return;
                }
                let run = (position(next_knot) - terminal.shaft_end()).dot(terminal.normal);
                if !run.is_finite() || run <= 0.0 {
                    terminal.min_reach = 0.0;
                    return;
                }
                let extra_cap = if len > 2 && aligned(position(tip_knot), position(next_knot)) {
                    run
                } else {
                    run * 0.25
                };
                let desired_lead = (terminal.min_reach - terminal.marker.trim).max(0.0);
                terminal.min_reach = terminal.marker.trim + desired_lead.min(extra_cap);
            };
        if let Some(start) = &mut start {
            clamp_side_reach(start, route[0], route[1], route.len());
        }
        if let Some(end) = &mut end {
            clamp_side_reach(
                end,
                route[route.len() - 1],
                route[route.len() - 2],
                route.len(),
            );
        }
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
        if (style.stepped() || matches!(style, RouteStyle::Rounded(_))) && has_offset_leg(body) {
            steps(route, style, body, (None, None), clearance, work)?;
            std::mem::swap(route, body);
        }
        let end = terminals.1.map(Terminal::shaft_end);
        if let RouteStyle::Spline(spline) = style {
            return self.draw_spline(spline, body, end, spline_points);
        }
        if let Some(guard) = clearance
            && (style.stepped() || style == RouteStyle::Linear)
        {
            self.pen.start_path(body.len(), style)?;
            return self.draw_polyline(body, end, guard);
        }
        if let Some(guard) = clearance {
            self.collect_section(body, terminals, guard, batches, following)?;
            if let RouteStyle::Rounded(radius) = style
                && self.resolve_rounded_body(body, route, guard, batches, radius)?
            {
                std::mem::swap(body, route);
                self.collect_section(body, terminals, guard, batches, None)?;
            }
        }
        self.pen.start_path(body.len(), style)?;
        self.pen.line(position(body[0]))?;
        self.draw_body(body, terminals, batches)?;
        if let Some(end) = end {
            self.pen.line(end)?;
        }
        Ok(())
    }

    fn draw_spline(
        &mut self,
        spline: SplineCurve,
        body: &[RoutePoint],
        end: Option<Point>,
        spline_points: &mut Vec<Point>,
    ) -> Result<(), RouteCommandError<E>> {
        let work = self.budget.work;
        spline_points.clear();
        let needed = body.len().saturating_add(2);
        RoutePaintWork::try_reserve_route(spline_points, needed)?;
        let push_distinct = |out: &mut Vec<Point>, point: Point| {
            if out
                .last()
                .is_none_or(|&prev| (point - prev).hypot() > ALIGN_EPS)
            {
                out.push(point);
            }
        };
        push_distinct(spline_points, self.pen.at);
        for &knot in body {
            push_distinct(spline_points, position(knot));
        }
        if let Some(end) = end {
            push_distinct(spline_points, end);
        }
        self.pen.start_path(spline_points.len(), self.style)?;
        if spline_points.len() < 2 {
            if let Some(end) = end {
                self.fixed_line(end)?;
            }
            return Ok(());
        }
        let clearance = self.clearance;
        emit_spline(spline, spline_points, work, |segment| match segment {
            SplineSegment::Line(to) => {
                if !to.is_finite() {
                    return Err(RoutePaintError::InvalidGeometry.into());
                }
                if let Some(guard) = clearance
                    && guard.blocks_line(self.pen.at, to)?
                {
                    return Err(RoutePaintError::NoClearDetour.into());
                }
                self.pen.line(to)
            }
            SplineSegment::Cubic { c1, c2, end } => {
                if !c1.is_finite() || !c2.is_finite() || !end.is_finite() {
                    return Err(RoutePaintError::InvalidGeometry.into());
                }
                if is_collinear_axis_cubic(self.pen.at, c1, c2, end) {
                    if let Some(guard) = clearance
                        && guard.blocks_line(self.pen.at, end)?
                    {
                        return Err(RoutePaintError::NoClearDetour.into());
                    }
                    return self.pen.line(end);
                }
                if let Some(guard) = clearance
                    && guard.blocks_cubic(CubicBez::new(self.pen.at, c1, c2, end))?
                {
                    return Err(RoutePaintError::NoClearDetour.into());
                }
                self.pen.cubic(c1, c2, end)
            }
        })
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

    fn collect_section(
        &self,
        body: &[RoutePoint],
        terminals: Terminals<'_>,
        guard: EdgeClearance<'_>,
        batches: &mut Vec<SectionCandidates>,
        following: Option<FollowingSections<'_>>,
    ) -> Result<(), RoutePaintError> {
        let end = terminals.1.map(Terminal::shaft_end);
        let batch_count = (body.len() - 1).div_ceil(BATCH_LEGS).max(1);
        if batches.len() < batch_count {
            RoutePaintWork::try_reserve_route(batches, batch_count - batches.len())?;
            batches.resize_with(batch_count, SectionCandidates::default);
        }
        let (first, last) = (position(body[0]), position(body[body.len() - 1]));
        let mut following = following.filter(|_| batch_count == 1);
        for (index, batch) in batches[..batch_count].iter_mut().enumerate() {
            let mut regions = QueryRegions::default();
            if index == 0 {
                regions.include(line_bounds(self.pen.at, first));
                if let Some(end) = end {
                    regions.include(line_bounds(last, end));
                }
            }
            let begin = index * BATCH_LEGS + 1;
            for i in begin..(begin + BATCH_LEGS).min(body.len()) {
                let from = position(body[i - 1]);
                let to = position(body[i]);
                if self.style == RouteStyle::Curved && !aligned(from, to) {
                    let contour = body[i - 1].kind == KnotKind::ContourDeparture;
                    for bounds in guard.sweep_boxes(sweep_curve(from, body[i], contour, 1.0)) {
                        regions.include(bounds);
                    }
                    continue;
                }
                regions.include(line_bounds(from, to));
                if let Some(turn) = RightAngle::at(body, i) {
                    let bounds = if let RouteStyle::Rounded(radius) = self.style {
                        let (start, end, radius, clockwise) = rounded_turn(to, &turn, radius, 1.0);
                        let svg = svg_quarter(start, end, radius, clockwise);
                        circular_arc(&svg)?
                            .map_or(Rect::from_points(svg.from, svg.to), |(_, bounds)| bounds)
                    } else {
                        clearance::control_bounds(svg_cubic(turn.cubic(body, i, terminals)(1.0)))
                    };
                    regions.include(bounds.union_pt(svg_point(to)));
                }
            }
            // A stitched section can share the preceding walk when its prepared
            // geometry lies inside the regions that walk already covered.
            if index != 0
                || !regions
                    .as_slice()
                    .iter()
                    .all(|&bounds| batch.regions.covers(bounds))
            {
                if let Some(following) = following.take() {
                    regions.include_following(following, guard, self.budget.work)?;
                }
                guard.collect_candidates_multi(regions.as_slice(), &mut batch.obstacles)?;
                batch.regions = regions;
            }
            if index == 0
                && (guard.candidates_block_line(&batch.obstacles, self.pen.at, first)?
                    || if let Some(end) = end {
                        guard.candidates_block_line(&batch.obstacles, last, end)?
                    } else {
                        false
                    })
            {
                return Err(RoutePaintError::NoClearDetour);
            }
        }
        Ok(())
    }

    fn resolve_rounded_body(
        &mut self,
        body: &[RoutePoint],
        detoured: &mut Vec<RoutePoint>,
        guard: EdgeClearance<'_>,
        batches: &[SectionCandidates],
        radius: f64,
    ) -> Result<bool, RoutePaintError> {
        let mut rebuilt = false;
        let detour_guard = guard.for_detour();
        for (index, pair) in body.windows(2).enumerate() {
            let [from, to] = [pair[0], pair[1]].map(position);
            let batch = &batches[index / BATCH_LEGS];
            let blocked = if !aligned(from, to) {
                true
            } else if batch.blocks_line(guard, from, to)? {
                // The raw leg reaches both apices. Check the portions the painter actually uses.
                let rounded = |i, point| {
                    let Some(turn) = RightAngle::at(body, i) else {
                        return Ok(None);
                    };
                    clear_rounded_turn(
                        point,
                        &turn,
                        radius,
                        Some((guard, &batches[(i - 1) / BATCH_LEGS])),
                    )
                };
                let trimmed_from = rounded(index, from)?.map_or(from, |(_, end, _, _)| end);
                let trimmed_to = rounded(index + 1, to)?.map_or(to, |(start, _, _, _)| start);
                batch.blocks_line(guard, trimmed_from, trimmed_to)?
            } else {
                false
            };
            if blocked {
                if !rebuilt {
                    rebuilt = true;
                    detoured.clear();
                    self.budget.work.debit(index + 1)?;
                    RoutePaintWork::try_reserve_route(detoured, body.len())?;
                    detoured.extend_from_slice(&body[..=index]);
                }
                let path = guard.detour(from, to, true, self.budget)?;
                for &point in &path[..path.len() - 1] {
                    push_detour_knot(
                        detoured,
                        at(point, pair[1].axis),
                        detour_guard,
                        self.budget.work,
                    )?;
                }
            }
            if rebuilt {
                push_detour_knot(detoured, pair[1], detour_guard, self.budget.work)?;
            }
        }
        Ok(rebuilt)
    }

    fn line_or_detour(
        &mut self,
        to: Point,
        batch: Option<&SectionCandidates>,
    ) -> Result<(), RouteCommandError<E>> {
        if let Some((guard, batch)) = self.clearance.zip(batch)
            && batch.blocks_line(guard, self.pen.at, to)?
        {
            if matches!(self.style, RouteStyle::Rounded(_)) {
                return Err(RoutePaintError::NoClearDetour.into());
            }
            return self.detour_to(to, guard, false);
        }
        self.pen.line(to)
    }

    fn draw_body(
        &mut self,
        body: &[RoutePoint],
        terminals: Terminals<'_>,
        batches: &[SectionCandidates],
    ) -> Result<(), RouteCommandError<E>> {
        let style = self.style;
        if style == RouteStyle::Curved
            && let Some([c1, c2]) = teardrop_self_loop(body, terminals)
        {
            let clear = match self.clearance {
                Some(guard) => !guard.blocks_cubic(c1)? && !guard.blocks_cubic(c2)?,
                None => true,
            };
            if clear {
                self.pen.cubic(c1.p1, c1.p2, c1.p3)?;
                return self.pen.cubic(c2.p1, c2.p2, c2.p3);
            }
        }
        let shortcut = self.clearance.filter(|guard| guard.can_shortcut_sweep());
        let mut merged_through = 0;
        let mut crossbar_candidates = Vec::new();
        for i in 1..body.len() {
            if i <= merged_through {
                continue;
            }
            let p = position(body[i]);
            let batch = self.clearance.map(|_| &batches[(i - 1) / BATCH_LEGS]);
            if matches!(style, RouteStyle::Curved | RouteStyle::Rounded(_))
                && let Some(turn) = RightAngle::at(body, i)
            {
                self.draw_turn(body, i, turn, terminals, batch)?;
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
                    self.sweep(body[i - 1], body[i], batch, &mut crossbar_candidates)?;
                }
            } else {
                self.line_or_detour(p, batch)?;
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
        const LEGS: usize = MAX_CANDIDATE_BOXES;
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

    fn draw_turn(
        &mut self,
        body: &[RoutePoint],
        i: usize,
        turn: RightAngle,
        terminals: Terminals<'_>,
        batch: Option<&SectionCandidates>,
    ) -> Result<(), RouteCommandError<E>> {
        let p = position(body[i]);
        let clearance = self.clearance.zip(batch);
        let approach_blocked = |to| {
            clearance.map_or(Ok(false), |(guard, batch)| {
                batch.blocks_line(guard, self.pen.at, to)
            })
        };
        if let RouteStyle::Rounded(radius) = self.style {
            if let Some((start, end, radius, clockwise)) =
                clear_rounded_turn(p, &turn, radius, clearance)?
                && !approach_blocked(start)?
            {
                self.pen.line(start)?;
                return self.pen.quarter_arc(radius, clockwise, end);
            }
        } else {
            let curve = turn.cubic(body, i, terminals);
            let blocked = |scale| {
                clearance.map_or(Ok(false), |(guard, batch)| {
                    batch.blocks_cubic(guard, curve(scale))
                })
            };
            if let Some(scale) = smoothing_scale(blocked)?.filter(|scale| *scale > 0.0) {
                let safe = curve(scale);
                if !approach_blocked(safe.p0)? {
                    self.pen.line(safe.p0)?;
                    return self.pen.cubic(safe.p1, safe.p2, safe.p3);
                }
            }
        }
        // Smoothing could not clear the corner or its approach. Check the unsmoothed turn
        // and detour if necessary. A trapped fixed point yields a typed geometry error.
        self.line_or_detour(p, batch)
    }

    fn sweep(
        &mut self,
        start: RoutePoint,
        end: RoutePoint,
        batch: Option<&SectionCandidates>,
        crossbar_candidates: &mut Vec<Rect>,
    ) -> Result<(), RouteCommandError<E>> {
        let contour_departure = start.kind == KnotKind::ContourDeparture;
        let no_crossbar = suppresses_crossbar(start, end);
        #[cfg(feature = "layout-shoal")]
        let certified =
            if self.budget.certified_crossbar && self.clearance.is_none() && !no_crossbar {
                centered_crossbar(self.pen.at, end)
            } else {
                None
            };
        #[cfg(not(feature = "layout-shoal"))]
        let certified: Option<[CubicBez; 2]> = None;
        let turns = if certified.is_none()
            && !no_crossbar
            && let Some(guard) = self.clearance
        {
            steep_crossbar(self.pen.at, end, guard, crossbar_candidates)?
        } else {
            certified
        };
        if let Some(turns) = turns {
            for turn in turns {
                self.pen.line(turn.p0)?;
                self.pen.cubic(turn.p1, turn.p2, turn.p3)?;
            }
            return self.pen.line(position(end));
        }
        let target = position(end);
        let curve = |scale| sweep_curve(self.pen.at, end, contour_departure, scale);
        let full = curve(1.0);
        let sweep = if let Some((guard, batch)) = self.clearance.zip(batch)
            && if self.pen.at == position(start) {
                guard.candidates_block_cubic(&batch.obstacles, full)?
            } else {
                guard.blocks_cubic(full)?
            } {
            let shrink_bounds = clearance::control_bounds(svg_cubic(full))
                .union_pt(svg_point(self.pen.at))
                .union_pt(svg_point(target));
            let mut shrink_owned = Vec::new();
            let shrink_obstacles: &[Rect] =
                if self.pen.at == position(start) && batch.regions.covers(shrink_bounds) {
                    &batch.obstacles
                } else {
                    guard.collect_candidates_multi(&[shrink_bounds], &mut shrink_owned)?;
                    &shrink_owned
                };
            let Some(scale) = shrink_smoothing_scale(|scale| {
                if scale == 0.0 {
                    guard.candidates_block_line(shrink_obstacles, self.pen.at, target)
                } else {
                    guard.candidates_block_cubic(shrink_obstacles, curve(scale))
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

fn clear_rounded_turn(
    point: Point,
    turn: &RightAngle,
    radius: f64,
    clearance: Option<(EdgeClearance<'_>, &SectionCandidates)>,
) -> Result<Option<(Point, Point, f64, bool)>, RoutePaintError> {
    let blocked = |scale| {
        clearance.map_or(Ok(false), |(guard, batch)| {
            let (start, end, radius, clockwise) = rounded_turn(point, turn, radius, scale);
            guard.candidates_block_quarter(
                &batch.obstacles,
                svg_quarter(start, end, radius, clockwise),
                |bounds| batch.regions.covers(bounds),
            )
        })
    };
    Ok(smoothing_scale(blocked)?
        .map(|scale| rounded_turn(point, turn, radius, scale))
        .filter(|&(_, _, radius, _)| radius > 1e-6))
}

fn rounded_turn(
    point: Point,
    turn: &RightAngle,
    radius: f64,
    scale: f64,
) -> (Point, Point, f64, bool) {
    let radius = radius.min(turn.before).min(turn.after) * scale;
    (
        point - turn.incoming * radius,
        point + turn.outgoing * radius,
        radius,
        turn.incoming.cross(turn.outgoing) > 0.0,
    )
}

fn push_detour_knot(
    knots: &mut Vec<RoutePoint>,
    knot: RoutePoint,
    guard: EdgeClearance<'_>,
    work: RoutePaintWork<'_>,
) -> Result<(), RoutePaintError> {
    work.debit(1)?;
    let to = position(knot);
    while let [.., previous, corner] = knots.as_slice() {
        let (from, via) = (position(*previous), position(*corner));
        if corner.kind != KnotKind::Free
            || !((from.x == via.x && via.x == to.x) || (from.y == via.y && via.y == to.y))
            || (via - from).dot(to - via) >= 0.0
            || guard.blocks_line(from, to)?
        {
            break;
        }
        knots.pop();
    }
    RoutePaintWork::try_reserve_route(knots, 1)?;
    push_knot(knots, knot);
    Ok(())
}

fn smoothing_scale(
    blocked: impl Fn(f64) -> Result<bool, RoutePaintError>,
) -> Result<Option<f64>, RoutePaintError> {
    if blocked(1.0)? {
        shrink_smoothing_scale(blocked)
    } else {
        Ok(Some(1.0))
    }
}

fn is_collinear_axis_cubic(start: Point, c1: Point, c2: Point, end: Point) -> bool {
    let within = |value: f64, a: f64, b: f64| {
        let lo = a.min(b) - ALIGN_EPS;
        let hi = a.max(b) + ALIGN_EPS;
        value >= lo && value <= hi
    };
    let vertical = (c1.x - start.x).abs() <= ALIGN_EPS
        && (c2.x - start.x).abs() <= ALIGN_EPS
        && (end.x - start.x).abs() <= ALIGN_EPS
        && within(c1.y, start.y, end.y)
        && within(c2.y, start.y, end.y);
    let horizontal = (c1.y - start.y).abs() <= ALIGN_EPS
        && (c2.y - start.y).abs() <= ALIGN_EPS
        && (end.y - start.y).abs() <= ALIGN_EPS
        && within(c1.x, start.x, end.x)
        && within(c2.x, start.x, end.x);
    vertical || horizontal
}
