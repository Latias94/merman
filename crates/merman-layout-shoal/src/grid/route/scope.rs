//! Route local legs and boundary connections against a single scope's walls.

use super::*;
use crate::card_grid::CURVED_CORNER_RADIUS;

const ROUNDED_TITLE_INSET: f64 = CURVED_CORNER_RADIUS * (1.0 - std::f64::consts::FRAC_1_SQRT_2);

impl Routing<'_> {
    pub(super) fn walls(
        &self,
        scope: usize,
        title_inset: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Rect>> {
        let items = &self.hierarchy.scopes[scope].items;
        work.charge(items.len() + 1)?;
        let mut walls = reserved(items.len() + 1)?;
        for &item in items {
            work.visit(1)?;
            walls.push(rect(self.drawing, item));
        }
        if let Some(title) = self.title(scope) {
            walls.push(Rect {
                x: title.x - title_inset,
                y: title.y - title_inset,
                width: title.width + 2.0 * title_inset,
                height: title.height + 2.0 * title_inset,
            });
        }
        Ok(walls)
    }

    fn router(
        &self,
        scope: usize,
        title_inset: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<OrthoRouter> {
        let sep = self.metrics.separation;
        let clearance = self
            .card_profile
            .map_or(sep / 2.0, |profile| profile.node_clearance(sep));
        let mut router = OrthoRouter::with_node_clearance(
            &self.walls(scope, title_inset, work)?,
            clearance,
            self.options.caps.max_ortho_grid_nodes,
            work,
        )?;
        if self.native_cards() {
            router.set_trail_spacing(crate::card_grid::track_spacing(self.options));
        }
        Ok(router)
    }

    pub(super) fn scope_router<'a>(
        &self,
        routers: &'a mut Vec<Option<OrthoRouter>>,
        scope: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<&'a OrthoRouter> {
        if routers.is_empty() {
            work.charge(self.hierarchy.scopes.len())?;
            *routers = reserved(self.hierarchy.scopes.len())?;
            routers.resize_with(self.hierarchy.scopes.len(), || None);
        }
        if routers[scope].is_none() {
            routers[scope] = Some(self.router(scope, 0.0, work)?);
        }
        Ok(routers[scope].as_ref().unwrap())
    }
}

pub(super) fn leaves(side: Side, from: RoutePoint, toward: RoutePoint) -> bool {
    let (axis, sign) = normal(side);
    [toward.x - from.x, toward.y - from.y][axis] * sign as f64 >= 0.0
}

pub(super) fn clear(
    router: &OrthoRouter,
    path: &[RoutePoint],
    bounds: Rect,
    sides: [Side; 2],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(path.len())?;
    if path.len() < 2 {
        return Ok(false);
    }
    let last = path.len() - 1;
    for (start, side) in [(0, sides[0]), (last, sides[1])] {
        let next = if start == 0 {
            path.iter().find(|&&p| position(p) != position(path[start]))
        } else {
            path.iter()
                .rev()
                .find(|&&p| position(p) != position(path[start]))
        };
        if next.is_none_or(|&n| !leaves(side, path[start], n)) {
            return Ok(false);
        }
    }
    for leg in path.windows(2) {
        if position(leg[0]) != position(leg[1]) {
            let Some(seg) = OrthoSegment::between(leg[0], leg[1]) else {
                return Ok(false);
            };
            if router.channel(seg, Some(bounds), work)?.is_none() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(super) fn dogleg(a: RoutePoint, b: RoutePoint, axis: Axis, value: f64) -> [RoutePoint; 4] {
    let (p, q) = match axis {
        Axis::Horizontal => (
            RoutePoint::new(value, a.y, axis),
            RoutePoint::new(value, b.y, Axis::Vertical),
        ),
        Axis::Vertical => (
            RoutePoint::new(a.x, value, axis),
            RoutePoint::new(b.x, value, Axis::Horizontal),
        ),
    };
    [a, p, q, b]
}

fn fan_channel(
    router: &OrthoRouter,
    [start, end]: [(RoutePoint, Side); 2],
    lanes: [FaceLane; 2],
    bounds: Rect,
    work: &mut Work<'_>,
) -> LayoutResult<Option<[RoutePoint; 4]>> {
    let hub = usize::from(lanes[1].degree > lanes[0].degree);
    let lane = lanes[hub];
    if lane.degree < crate::ortho::comb::MIN_DEGREE || start.1 != opposite(end.1) {
        return Ok(None);
    }
    let [(from, side), (to, _)] = if hub == 0 { [start, end] } else { [end, start] };
    if !leaves(side, from, to) || cross(side, position(from)) == cross(side, position(to)) {
        return Ok(None);
    }
    let (a, b) = if side.axis() == Axis::Horizontal {
        (from.x, to.x)
    } else {
        (from.y, to.y)
    };
    if a == b {
        return Ok(None);
    }
    let ord = if cross(side, position(to)) < cross(side, position(from)) {
        lane.ordinal + 1
    } else {
        lane.degree - lane.ordinal
    };
    let track = (b - a).mul_add(ord as f64 / (lane.degree as f64 + 1.0), a);
    let path = dogleg(start.0, end.0, side.axis(), track);
    Ok(clear(router, &path, bounds, [start.1, end.1], work)?.then_some(path))
}

fn beside_fan_caption(
    router: &OrthoRouter,
    span: GutterSpan,
    sites: [Site; 2],
    corridors: &[[Option<f64>; 4]],
    occupancy: &ScopeOccupancy,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [a, b] = sites;
    if a.side != opposite(b.side) || cross(a.side, a.at) == cross(a.side, b.at) {
        return Ok(None);
    }
    let hub = usize::from(b.lane.degree > a.lane.degree);
    let Some(res) = corridors
        .get(sites[hub].owner)
        .and_then(|s| s[sites[hub].side as usize])
    else {
        return Ok(None);
    };
    let (first, last) = (span.leads[0].0, span.leads[1].0);
    let leaf = sites[1 - hub];
    let (axis, sign) = normal(leaf.side);
    let along = |p: RoutePoint| [p.x, p.y][axis] * sign as f64;
    let [lo, hi] = if hub == 1 {
        [along(first), along(last)]
    } else {
        [along(last), along(first)]
    };
    let base = lo.max(res);
    for track in [
        base,
        base + occupancy.spacing(),
        base + 2.0 * occupancy.spacing(),
    ] {
        if track > hi {
            break;
        }
        let path = dogleg(first, last, leaf.side.axis(), track * sign as f64);
        if span.is_clear(router, occupancy, &path, TrackCheck::segments(&path), work)? {
            return Ok(Some(copy_points(&path, work)?));
        }
    }
    Ok(None)
}

fn search_middle(
    occupancy: &mut ScopeOccupancy,
    rounded: bool,
    span: GutterSpan,
    separation: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    let [start, end] = span.leads;
    let ([a, b], sides) = ([start.0, end.0], span.sides());
    if (position(a) != position(b) || start.1 == opposite(end.1))
        && let Some(path) =
            occupancy.search(rounded, span.request(), SearchMode::PreferClear, work)?
    {
        return Ok(Some(path));
    }
    if position(a) == position(b) {
        if start.1 == opposite(end.1) {
            return Ok(None);
        }
        return turn_at_shared_lead(occupancy.router(rounded), occupancy, span, separation, work);
    }
    let Bounds { x, y } = Bounds::of(span.bounds);
    for (axis, values) in [
        (Axis::Horizontal, [a.x.midpoint(b.x), a.x, b.x, x[0], x[1]]),
        (Axis::Vertical, [a.y.midpoint(b.y), a.y, b.y, y[0], y[1]]),
    ] {
        for value in values {
            let path = dogleg(a, b, axis, value);
            if clear(occupancy.router(rounded), &path, span.bounds, sides, work)?
                && simple_candidate(&path, span.contacts, work)?
            {
                return Ok(Some(copy_points(&path, work)?));
            }
        }
    }
    Ok(None)
}

fn turn_at_shared_lead(
    router: &OrthoRouter,
    occupancy: &ScopeOccupancy,
    span: GutterSpan,
    size: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<RoutePoint>>> {
    for bend in [size, -size] {
        let path = square_turn(span.leads[0], bend, size);
        if clear(router, &path, span.bounds, span.sides(), work)?
            && span
                .clearance(occupancy, &path, TrackCheck::None, work)?
                .is_clear()
        {
            return Ok(Some(copy_points(&path, work)?));
        }
    }
    Ok(None)
}

fn square_turn((start, face): (RoutePoint, Side), bend: f64, size: f64) -> [RoutePoint; 5] {
    let (axis, sign) = normal(face);
    let origin = [start.x, start.y];
    let mut side = origin;
    side[1 - axis] += bend;
    let mut corner = side;
    corner[axis] += sign as f64 * size;
    let mut outer = corner;
    outer[1 - axis] = origin[1 - axis];
    [
        start,
        knot(point(side), Axis::Horizontal),
        knot(point(corner), Axis::Horizontal),
        knot(point(outer), Axis::Horizontal),
        start,
    ]
}

struct ScopeRouter<'a> {
    ctx: &'a Routing<'a>,
    is_group: bool,
    bounds: Rect,
    tracks: [&'a [f64]; 2],
    card_grid: bool,
    architecture_channels: bool,
    caption_corridors: &'a [[Option<f64>; 4]],
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LoopContact {
    pub(super) owner: usize,
    pub(super) side: Side,
    pub(super) at: Point,
}

pub(super) fn same_loop_contact(part: &Part, sites: &[Site]) -> Option<LoopContact> {
    let [a, b] = [sites[part.from.site], sites[part.to.site]];
    (a.owner == b.owner && a.side == b.side && a.at == b.at && !part.from.inner && !part.to.inner)
        .then_some(LoopContact {
            owner: a.owner,
            side: a.side,
            at: a.at,
        })
}

fn inset_bounds(frame: Rect, inset: f64, leads: [RoutePoint; 2]) -> Rect {
    if inset <= 0.0 {
        return frame;
    }
    let right = frame.x + frame.width;
    let bottom = frame.y + frame.height;
    let x0 = (frame.x + inset)
        .min(leads[0].x)
        .min(leads[1].x)
        .max(frame.x);
    let y0 = (frame.y + inset)
        .min(leads[0].y)
        .min(leads[1].y)
        .max(frame.y);
    let x1 = (right - inset).max(leads[0].x).max(leads[1].x).min(right);
    let y1 = (bottom - inset).max(leads[0].y).max(leads[1].y).min(bottom);
    Rect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

impl ScopeRouter<'_> {
    fn route_part_with_title_clearance(
        &self,
        occupancy: &mut ScopeOccupancy,
        part: &Part,
        sites: &[Site],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<RoutePoint>> {
        if occupancy.has_rounded_search() {
            let preferred = self.route_part(occupancy, true, part, sites, work);
            if !matches!(preferred, Err(LayoutError::Unroutable(_))) {
                return preferred;
            }
        }
        self.route_part(occupancy, false, part, sites, work)
    }

    /// Three-stage part router: (1) fast/channel shortcuts, (2) visibility search & gutter
    /// fallback, (3) runway clearance & parallel lane separation.
    fn route_part(
        &self,
        occupancy: &mut ScopeOccupancy,
        rounded: bool,
        part: &Part,
        sites: &[Site],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<RoutePoint>> {
        let (mut from, mut to) = (sites[part.from.site], sites[part.to.site]);
        let junction_wire =
            from.contact == Contact::JunctionCenter || to.contact == Contact::JunctionCenter;
        if junction_wire {
            for s in [&mut from, &mut to] {
                s.marker = MarkerMetrics::default();
                s.runway = 0.0;
                s.reach = 0.0;
            }
        }
        let fixed_loop = same_loop_contact(part, sites);
        if fixed_loop.is_some() || part.loop_runway > 0.0 {
            let base = part
                .loop_runway
                .max(self.ctx.metrics.terminal_lead(from.reach, from.runway))
                .max(self.ctx.metrics.terminal_lead(to.reach, to.runway));
            from.runway = base;
            to.runway = base;
        }
        let (mut start, mut end) = (
            self.ctx.lead(from, part.from.inner)?,
            self.ctx.lead(to, part.to.inner)?,
        );
        if part.loop_tier > 0 {
            let tier = self.ctx.metrics.loop_step * part.loop_tier as f64;
            let depth = |(lead, side): &mut (RoutePoint, Side)| {
                let (axis, sign) = normal(*side);
                let coord = if axis == 0 { &mut lead.x } else { &mut lead.y };
                let d = sign as f64;
                *coord = checked_gap(*coord * d, *coord * d + tier, tier)? * d;
                Ok::<_, LayoutError>(())
            };
            depth(&mut start)?;
            depth(&mut end)?;
        }
        if self.architecture_channels
            && start.1 == opposite(end.1)
            && cross(start.1, position(start.0)) == cross(end.1, position(end.0))
            && (start.0.x - end.0.x).abs() <= SNAP_EPS
            && (start.0.y - end.0.y).abs() <= SNAP_EPS
        {
            // Leads meeting in a measured aisle are one knot. Roundoff must not turn
            // that meeting into an almost zero-width return path around a group title.
            if part.from.inner {
                end.0 = start.0;
            } else {
                start.0 = end.0;
            }
        }
        let (pitch, sep) = (
            self.ctx.options.spacing.port_pitch,
            self.ctx.metrics.separation,
        );
        let channel_bounds = if self.is_group {
            inset_bounds(self.bounds, self.ctx.metrics.loop_inset(), [start.0, end.0])
        } else {
            self.bounds
        };
        let search_bounds = if self.is_group {
            inset_bounds(self.bounds, sep, [start.0, end.0])
        } else {
            self.bounds
        };
        let gspan = GutterSpan {
            leads: [start, end],
            contacts: [from.at, to.at],
            bounds: channel_bounds,
            prefer_outward_gutter: from.cross_band || to.cross_band,
            edge: Some(part.edge),
            guard_runways: false,
            min_return_width: if self.card_grid
                && self.ctx.card_profile != Some(CardGridGeometryProfile::Classic)
            {
                sep / 2.0
            } else {
                0.0
            },
        };
        let search_span = GutterSpan {
            bounds: search_bounds,
            ..gspan
        };
        let guarded = GutterSpan {
            guard_runways: self.card_grid,
            ..gspan
        };
        let contacts = [knot(from.at, start.1.axis()), knot(to.at, end.1.axis())];
        if let Some(contact) = fixed_loop {
            if self.ctx.card_profile == Some(CardGridGeometryProfile::Classic) {
                let middle =
                    turn_at_shared_lead(occupancy.router(rounded), occupancy, guarded, sep, work)?
                        .ok_or(NO_GRID_CHANNEL)?;
                return with_contacts(&middle, contacts, work);
            }
            let markers =
                [from, to].map(|site| Bounds::marker_footprint(site.at, site.side, site.marker));
            let terminal = Some(rect(self.ctx.drawing, contact.owner));
            let frame = Bounds::of(self.bounds);
            let lead = Bounds::between(contact.at, position(start.0));
            for area in std::iter::once(lead).chain(markers.into_iter().flatten()) {
                if !occupancy
                    .router(rounded)
                    .area_is_clear(area, frame, terminal, work)?
                {
                    return Err(NO_GRID_CHANNEL);
                }
            }
            for bend in [sep, -sep] {
                let middle = square_turn(start, bend, sep);
                if !clear(
                    occupancy.router(rounded),
                    &middle,
                    channel_bounds,
                    guarded.sides(),
                    work,
                )? {
                    continue;
                }
                let points = with_contacts(&middle, contacts, work)?;
                if occupancy
                    .probe(
                        Some(part.edge),
                        TrackCheck::Loop(&points, contact),
                        Some(RunwayCheck {
                            contacts: [contact.at; 2],
                            path: &middle,
                            shared_loop: Some(LoopGuard { contact, markers }),
                        }),
                        work,
                    )?
                    .is_clear()
                {
                    return Ok(points);
                }
            }
            return Err(NO_GRID_CHANNEL);
        }
        let early_gutters = self.card_grid && position(start.0) != position(end.0);
        let labelled = part.labels.iter().any(Option::is_some);

        // Stage 1: fast/channel shortcuts.
        let skip = if early_gutters && let Some(s) = part.card_skip {
            s.route(occupancy.router(rounded), guarded, occupancy, pitch, work)?
        } else {
            None
        };
        let runways_checked = skip.is_some();
        let ready = if skip.is_some() {
            skip
        } else if !self.caption_corridors.is_empty() {
            beside_fan_caption(
                occupancy.router(rounded),
                gspan,
                [from, to],
                self.caption_corridors,
                occupancy,
                work,
            )?
        } else {
            None
        };
        let mut lane_checked = ready.is_some();
        let mut candidate = if ready.is_some() {
            ready
        } else if (self.architecture_channels
            || self.ctx.card_profile == Some(CardGridGeometryProfile::Classic))
            && !labelled
            && let Some(fan) = fan_channel(
                occupancy.router(rounded),
                [start, end],
                [from.lane, to.lane],
                self.bounds,
                work,
            )?
        {
            lane_checked |= self.architecture_channels;
            Some(copy_points(&fan, work)?)
        } else if !junction_wire
            && self.ctx.options.routing == crate::RoutingStyle::Polyline
            && {
                let e = &self.ctx.graph.edges[part.edge];
                [e.label, e.start_label, e.end_label]
                    .iter()
                    .all(Option::is_none)
            }
            && let Some(path) = occupancy.router(rounded).direct_polyline(
                crate::ortho::OrthogonalSpan { start, end },
                Some(self.bounds),
                work,
            )?
        {
            Some(path)
        } else {
            None
        };
        if early_gutters
            && !lane_checked
            && let Some(path) = candidate.as_deref()
        {
            lane_checked = occupancy
                .probe(Some(part.edge), TrackCheck::segments(path), None, work)?
                .is_clear();
        }
        let shorten_border_leads = [
            !junction_wire && part.from.inner && from.marker == MarkerMetrics::default(),
            !junction_wire && part.to.inner && to.marker == MarkerMetrics::default(),
        ];
        let channel_pitch = if self.ctx.native_cards() {
            pitch.max(occupancy.spacing())
        } else {
            pitch
        };
        if early_gutters
            && !lane_checked
            && let Some(path) = card_channel(
                occupancy.router(rounded),
                if self.ctx.native_cards() {
                    guarded
                } else {
                    gspan
                },
                self.tracks,
                occupancy,
                channel_pitch,
                shorten_border_leads,
                work,
            )?
        {
            candidate = Some(path);
            lane_checked = true;
        }

        if early_gutters && !lane_checked && self.ctx.native_cards() && occupancy.len() >= 4 {
            if let Some(full) = gutters::spaced_dogleg(
                occupancy.router(rounded),
                guarded,
                occupancy,
                occupancy.len(),
                work,
            )? {
                return Ok(full);
            }
            if let Some(full) = gutters::spaced_gutter(
                occupancy.router(rounded),
                guarded,
                self.tracks,
                occupancy,
                occupancy.len(),
                work,
            )? {
                return Ok(full);
            }
        }

        // Stage 2: visibility search & gutter fallback.
        let mut middle = if let Some(path) = candidate {
            path
        } else {
            match search_middle(occupancy, rounded, search_span, sep, work)? {
                Some(path) => path,
                None => match gutter_route(
                    occupancy.router(rounded),
                    occupancy,
                    search_span,
                    self.tracks,
                    work,
                )? {
                    Some(path) => path,
                    None => match gutter_route(
                        occupancy.router(rounded),
                        occupancy,
                        gspan,
                        self.tracks,
                        work,
                    )? {
                        Some(path) => path,
                        None => gutter_route(
                            occupancy.router(rounded),
                            occupancy,
                            GutterSpan {
                                bounds: self.bounds,
                                ..gspan
                            },
                            self.tracks,
                            work,
                        )?
                        .ok_or(NO_GRID_CHANNEL)?,
                    },
                },
            }
        };

        // Stage 3: runway clearance & parallel lane separation.
        if self.card_grid
            && !runways_checked
            && let Clearance::Runway(blocker) =
                guarded.clearance(occupancy, &middle, TrackCheck::None, work)?
        {
            let slid = gutters::slide_runway(&middle, blocker, sep, work, |path, work| {
                guarded.is_clear(
                    occupancy.router(rounded),
                    occupancy,
                    path,
                    TrackCheck::segments(path),
                    work,
                )
            })?;
            let replacement = if slid.is_some() {
                slid
            } else {
                match card_channel(
                    occupancy.router(rounded),
                    guarded,
                    self.tracks,
                    occupancy,
                    channel_pitch,
                    shorten_border_leads,
                    work,
                )? {
                    Some(path) => Some(path),
                    None => match gutter_route(
                        occupancy.router(rounded),
                        occupancy,
                        GutterSpan {
                            bounds: search_bounds,
                            ..guarded
                        },
                        self.tracks,
                        work,
                    )? {
                        Some(path) => Some(path),
                        None => gutter_route(
                            occupancy.router(rounded),
                            occupancy,
                            guarded,
                            self.tracks,
                            work,
                        )?,
                    },
                }
            };
            if let Some(path) = replacement {
                middle = path;
                lane_checked = false;
            }
        }
        if (self.card_grid || self.architecture_channels)
            && !lane_checked
            && let Some(path) = gutters::separate(
                occupancy,
                &middle,
                occupancy.router(rounded),
                guarded,
                shorten_border_leads,
                work,
            )?
        {
            middle = path;
        }
        let mut points = with_contacts(&middle, contacts, work)?;
        let native_cards = self.ctx.native_cards();
        let admits = |occupancy: &ScopeOccupancy,
                      span: GutterSpan,
                      middle: &[RoutePoint],
                      points: &[RoutePoint],
                      work: &mut Work<'_>| {
            let checks = if native_cards {
                if gutters::has_tight_return(points, span.min_return_width, work)? {
                    return Ok(false);
                }
                TrackCheck::Full(points)
            } else {
                TrackCheck::SharedLeads(points)
            };
            Ok::<_, LayoutError>(span.clearance(occupancy, middle, checks, work)?.is_clear())
        };
        if admits(
            occupancy,
            if native_cards { guarded } else { gspan },
            &middle,
            &points,
            work,
        )? {
            return Ok(points);
        }
        if native_cards
            && let Some(path) = gutters::spaced_dogleg(
                occupancy.router(rounded),
                guarded,
                occupancy,
                occupancy.len(),
                work,
            )?
        {
            return Ok(path);
        }
        if native_cards
            && let Some(path) = gutters::spaced_gutter(
                occupancy.router(rounded),
                guarded,
                self.tracks,
                occupancy,
                occupancy.len(),
                work,
            )?
        {
            return Ok(path);
        }

        // Reopen the local visibility graph if the repaired path still hits a runway
        // or an occupied lane, and apply both checks again to the replacement.
        for bounds in [search_span.bounds, self.bounds] {
            work.visit(1)?;
            let retry = GutterSpan { bounds, ..guarded };
            let path =
                occupancy.search(rounded, retry.request(), SearchMode::RequireClear, work)?;
            if let Some(path) = path {
                points = with_contacts(&path, contacts, work)?;
                if admits(occupancy, retry, &path, &points, work)? {
                    return Ok(points);
                }
            } else if native_cards
                && let Some(path) =
                    occupancy.search(rounded, retry.request(), SearchMode::RequireUnshared, work)?
            {
                points = with_contacts(&path, contacts, work)?;
                if admits(occupancy, retry, &path, &points, work)? {
                    return Ok(points);
                }
            }
        }
        Err(if self.card_grid {
            NO_CARD_LANE
        } else {
            NO_GRID_CHANNEL
        })
    }
}

pub(super) fn route_scopes(
    ctx: &Routing<'_>,
    plan: &Plan,
    mut scope_routers: Vec<Option<OrthoRouter>>,
    gutters: &mut Gutters<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<Vec<Vec<RoutePoint>>>, bool)> {
    let hierarchy = ctx.hierarchy;
    let options = ctx.options;
    let card_grid = ctx.card_profile.is_some();
    let classic_cards = ctx.card_profile == Some(CardGridGeometryProfile::Classic);
    let native_cards = ctx.native_cards();
    let architecture_channels = !card_grid;
    let caption_corridors = if architecture_channels {
        caption_corridors(plan, hierarchy.node_count, ctx.metrics, work)?
    } else {
        Vec::new()
    };
    let mut routed = reserve_batch(plan.scopes.len(), work)?;
    let mut has_captions = false;
    for (scope, parts) in plan.scopes.iter().enumerate() {
        work.visit(1)?;
        let mut routes = Vec::new();
        if !parts.is_empty() {
            let check_runways = if architecture_channels {
                work.visit(parts.len())?;
                parts
                    .iter()
                    .any(|part| same_loop_contact(part, &plan.sites).is_some())
            } else {
                card_grid
            };
            let router = match scope_routers.get_mut(scope).and_then(Option::take) {
                Some(r) => r,
                None => ctx.router(scope, 0.0, work)?,
            };
            let rounded_router = (native_cards
                && options.routing == crate::RoutingStyle::Curved
                && ctx.title(scope).is_some())
            .then(|| ctx.router(scope, ROUNDED_TITLE_INSET, work))
            .transpose()?;
            let sr = ScopeRouter {
                ctx,
                is_group: scope != hierarchy.root(),
                bounds: ctx.bounds(scope),
                tracks: gutters.tracks(scope),
                card_grid,
                architecture_channels,
                caption_corridors: &caption_corridors,
            };
            let mut occupancy = ScopeOccupancy::new(plan.track_spacing, native_cards).with_search(
                router,
                rounded_router,
                parts.len(),
                work,
            )?;
            let mut transaction = occupancy.transaction();
            transaction.reserve_ports(ctx, parts, &plan.sites, check_runways, work)?;
            transaction.commit(work)?;
            let mut order = if architecture_channels {
                plan::fan_order(parts, &plan.sites, work)?
            } else {
                Vec::new()
            };
            for index in 0..parts.len() {
                work.visit(1)?;
                let part = &parts[order.get(index).copied().unwrap_or(index)];
                has_captions |= part.labels.iter().any(Option::is_some);
                let points = match sr.route_part_with_title_clearance(
                    &mut occupancy,
                    part,
                    &plan.sites,
                    work,
                ) {
                    Ok(points) => points,
                    Err(error) => {
                        if native_cards && (error == NO_CARD_LANE || error == NO_GRID_CHANNEL) {
                            gutters.congested(scope, parts.len());
                        }
                        return Err(error);
                    }
                };
                let claim = match same_loop_contact(part, &plan.sites) {
                    Some(_) if classic_cards => TrackClaim::LoopBody,
                    Some(contact) => TrackClaim::SharedLoop(contact),
                    None => TrackClaim::Full,
                };
                let mut transaction = occupancy.transaction();
                transaction.stage_route(RouteClaim::Local(points), claim);
                transaction.commit(work)?;
            }
            routes = occupancy.into_routes();
            // Slots in the stitch plan and junction wires stay in input order.
            for index in 0..order.len() {
                work.visit(1)?;
                while order[index] != index {
                    work.visit(1)?;
                    let target = order[index];
                    routes.swap(index, target);
                    order.swap(index, target);
                }
            }
        }
        routed.push(routes);
    }
    Ok((routed, has_captions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn native_card_part_rejects_an_unrepaired_middle_but_keeps_fixed_leads() {
        let graph = Graph {
            nodes: (0..2)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 10.0,
                            height: 4.0,
                        },
                        seq,
                    )
                })
                .collect(),
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let bounds = Rect {
            y: -2.0,
            width: 100.0,
            height: 4.0,
            ..Default::default()
        };
        let drawing = LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: vec![
                    Rect {
                        width: 10.0,
                        ..bounds
                    },
                    Rect {
                        x: 90.0,
                        width: 10.0,
                        ..bounds
                    },
                ],
                bounds: Size {
                    width: 100.0,
                    height: 4.0,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let ctx = Routing {
            graph: &graph,
            hierarchy: &hierarchy,
            drawing: &drawing,
            metrics: Metrics::new(&options),
            options: &options,
            card_profile: Some(CardGridGeometryProfile::Native),
        };
        let site = |owner, side, at| Site {
            at,
            ..Site::new(owner, side, 0.0, 0.0, 0)
        };
        let end = |site| End { site, inner: false };
        let parts = [
            Part::plain(0, end(0), end(1)),
            Part::plain(1, end(2), end(3)),
        ];
        let mut sites = [
            site(0, Side::Right, point([10.0, 0.0])),
            site(1, Side::Left, point([90.0, 0.0])),
            Site {
                marker: MarkerMetrics {
                    length: 4.0,
                    width: 4.0,
                },
                runway: 10.0,
                ..site(0, Side::Bottom, point([50.0, -2.0]))
            },
            site(1, Side::Top, point([90.0, -2.0])),
        ];
        let router = ScopeRouter {
            ctx: &ctx,
            is_group: false,
            bounds,
            tracks: [&[], &[]],
            card_grid: true,
            architecture_channels: false,
            caption_corridors: &[],
        };
        let search = OrthoRouter::new(&[], 0.0, 0, &mut work).unwrap();
        let mut occupancy = ScopeOccupancy::new(8.0, false)
            .with_search(search, None, parts.len(), &mut work)
            .unwrap();
        let mut transaction = occupancy.transaction();
        transaction
            .reserve_ports(&ctx, &parts, &sites, true, &mut work)
            .unwrap();
        transaction.commit(&mut work).unwrap();
        // The narrow band forces every candidate across the center runway.
        assert_eq!(
            router.route_part(&mut occupancy, false, &parts[0], &sites, &mut work),
            Err(NO_CARD_LANE)
        );
        sites[2].at.x = 15.0;
        let mut transaction = occupancy.transaction();
        transaction
            .reserve_ports(&ctx, &parts, &sites, true, &mut work)
            .unwrap();
        transaction.commit(&mut work).unwrap();
        let route = router
            .route_part(&mut occupancy, false, &parts[0], &sites, &mut work)
            .unwrap();
        assert!(route.iter().all(|point| point.y == 0.0));
        let mut transaction = occupancy.transaction();
        transaction.stage_route(RouteClaim::Local(route), TrackClaim::Full);
        transaction.commit(&mut work).unwrap();
        assert_eq!(
            router.route_part(&mut occupancy, false, &parts[0], &sites, &mut work),
            Err(NO_CARD_LANE)
        );
    }

    #[test]
    fn perimeter_dogleg_cannot_cross_its_source_contact_lead() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let bounds = Rect {
            width: 10.0,
            height: 10.0,
            ..Rect::default()
        };
        let walls = [point([2.0, 2.75]), point([0.75, 2.0])].map(|c| Rect {
            x: c.x - 0.125,
            y: c.y - 0.125,
            width: 0.25,
            height: 0.25,
        });
        let router = OrthoRouter::new(&walls, 0.0, 0, &mut work).unwrap();
        let mut occupancy = ScopeOccupancy::new(0.0, false)
            .with_search(router, None, 0, &mut work)
            .unwrap();
        let from = knot(point([2.0, 2.0]), Axis::Horizontal);
        let to = knot(point([4.0, 4.0]), Axis::Horizontal);
        let mut terminals = GutterSpan {
            leads: [(from, Side::Left), (to, Side::Left)],
            contacts: [point([3.0, 2.0]), point([5.0, 4.0])],
            bounds,
            prefer_outward_gutter: false,
            edge: None,
            guard_runways: false,
            min_return_width: 0.0,
        };
        let expected = dogleg(from, to, Axis::Vertical, 0.0);
        assert_eq!(
            search_middle(&mut occupancy, false, terminals, 1.0, &mut work)
                .unwrap()
                .as_deref(),
            Some(expected.as_slice())
        );
        terminals.contacts[0].x = 4.5;
        assert!(
            search_middle(&mut occupancy, false, terminals, 1.0, &mut work)
                .unwrap()
                .is_none()
        );
    }
}
