//! Own the port reservations, accepted tracks, and search history of a grid scope.

#[cfg(test)]
mod tests;

use super::*;
use crate::MIN_MARKER_LEAD;
use crate::geom::{BoundsIndex, Bvh, BvhEntry};
use std::collections::HashMap;
use std::ops::ControlFlow::{Break, Continue};

pub(super) const PARALLEL_RUN: f64 = 12.0;

pub(super) struct ScopeOccupancy {
    tracks: BoundsIndex,
    loop_leads: LoopLeads,
    ports: PortReservations,
    spacing: f64,
    roundoff: f64,
    routes: Vec<Vec<RoutePoint>>,
    searches: [Option<TrailSearch>; 2],
}

#[derive(Default)]
struct LoopLeads {
    bounds: BoundsIndex,
    contacts: HashMap<[u64; 4], Option<LoopContact>>,
}

impl LoopLeads {
    fn key(bounds: Bounds) -> [u64; 4] {
        [bounds.x[0], bounds.x[1], bounds.y[0], bounds.y[1]].map(f64::to_bits)
    }
}

struct ReservedLead {
    edge: usize,
    bounds: Bounds,
}

struct Runway {
    edge: usize,
    bounds: Bounds,
    loop_contact: Option<LoopContact>,
}

#[derive(Default)]
struct PortReservations {
    leads: Option<Bvh<ReservedLead>>,
    runways: Option<Bvh<Runway>>,
    native: bool,
}

#[derive(Clone, Copy)]
pub(super) struct LoopGuard {
    pub(super) contact: LoopContact,
    pub(super) markers: [Option<Bounds>; 2],
}

#[derive(Clone, Copy)]
pub(super) struct RunwayCheck<'a> {
    pub(super) contacts: [Point; 2],
    pub(super) path: &'a [RoutePoint],
    pub(super) shared_loop: Option<LoopGuard>,
}

#[derive(Clone, Copy)]
pub(super) enum TrackCheck<'a> {
    None,
    Segment(OrthoSegment),
    Segments { path: &'a [RoutePoint], score: bool },
    Full(&'a [RoutePoint]),
    SharedLeads(&'a [RoutePoint]),
    Loop(&'a [RoutePoint], LoopContact),
}

impl<'a> TrackCheck<'a> {
    pub(super) fn segments(path: &'a [RoutePoint]) -> Self {
        Self::Segments { path, score: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Clearance {
    Clear(usize),
    FixedLead(usize),
    Track(OrthoSegment),
    Runway(Bounds),
}

impl Clearance {
    pub(super) fn crossings(self) -> Option<usize> {
        match self {
            Self::Clear(count) | Self::FixedLead(count) => Some(count),
            Self::Track(_) | Self::Runway(_) => None,
        }
    }

    pub(super) fn is_clear(self) -> bool {
        self.crossings().is_some()
    }
}

#[derive(Clone, Copy)]
pub(super) enum SearchMode {
    PreferClear,
    RequireClear,
    RequireUnshared,
}

struct TrailSearch {
    router: OrthoRouter,
    recorded: usize,
}

impl TrailSearch {
    fn synchronized<'a>(
        &'a mut self,
        committed: &[Vec<RoutePoint>],
        work: &mut Work<'_>,
    ) -> LayoutResult<&'a mut OrthoRouter> {
        for points in &committed[self.recorded..] {
            work.visit(1)?;
            self.router.record_route(points, work)?;
            self.recorded += 1;
        }
        Ok(&mut self.router)
    }
}

impl ScopeOccupancy {
    pub(super) fn new(spacing: f64, roundoff: bool) -> Self {
        Self {
            tracks: BoundsIndex::default(),
            loop_leads: LoopLeads::default(),
            ports: PortReservations::default(),
            spacing,
            roundoff: if roundoff { SNAP_EPS } else { 0.0 },
            routes: Vec::new(),
            searches: [None, None],
        }
    }

    pub(super) fn with_search(
        mut self,
        router: OrthoRouter,
        rounded: Option<OrthoRouter>,
        capacity: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        self.searches = [Some(router), rounded].map(|router| {
            router.map(|router| TrailSearch {
                router,
                recorded: 0,
            })
        });
        self.routes = reserve_batch(capacity, work)?;
        Ok(self)
    }

    pub(super) fn router(&self, rounded: bool) -> &OrthoRouter {
        &self.searches[usize::from(rounded)]
            .as_ref()
            .expect("scope search")
            .router
    }

    pub(super) fn search(
        &mut self,
        rounded: bool,
        request: OrthoRequest,
        mode: SearchMode,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Vec<RoutePoint>>> {
        let router = self.searches[usize::from(rounded)]
            .as_mut()
            .expect("scope search")
            .synchronized(&self.routes, work)?;
        match mode {
            SearchMode::PreferClear => router.route(request, work),
            SearchMode::RequireClear => router.route_clear_of_trails(request, work),
            SearchMode::RequireUnshared => {
                router.set_trail_spacing(0.0);
                let result = router.route_clear_of_trails(request, work);
                router.set_trail_spacing(self.spacing);
                result
            }
        }
    }

    pub(super) fn has_rounded_search(&self) -> bool {
        self.searches[1].is_some()
    }

    pub(super) fn len(&self) -> usize {
        self.routes.len()
    }

    pub(super) fn into_routes(self) -> Vec<Vec<RoutePoint>> {
        self.routes
    }

    pub(super) fn spacing(&self) -> f64 {
        self.spacing
    }

    pub(super) fn transaction(&mut self) -> OccupancyTransaction<'_> {
        OccupancyTransaction {
            scope: self,
            ports: None,
            claim: None,
        }
    }

    pub(super) fn probe(
        &self,
        edge: Option<usize>,
        tracks: TrackCheck<'_>,
        runway: Option<RunwayCheck<'_>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Clearance> {
        let mut crossings = 0;
        let conflict = match tracks {
            TrackCheck::None => None,
            TrackCheck::Segment(segment) => {
                self.conflicting_span(segment, edge, None, false, None, work)?
            }
            TrackCheck::Segments { path, score } => {
                for leg in path.windows(2) {
                    work.visit(1)?;
                    if let Some(segment) = OrthoSegment::between(leg[0], leg[1])
                        && let Some(conflict) = self.conflicting_span(
                            segment,
                            edge,
                            None,
                            false,
                            score.then_some(&mut crossings),
                            work,
                        )?
                    {
                        return Ok(Clearance::Track(conflict));
                    }
                }
                None
            }
            TrackCheck::Full(path) => self.path_conflict(path, edge, false, work)?,
            TrackCheck::SharedLeads(path) => {
                if self.loop_leads.contacts.is_empty() {
                    None
                } else {
                    self.path_conflict(path, edge, true, work)?
                }
            }
            TrackCheck::Loop(path, contact) => {
                let (lead, body) = loop_lead(path, contact, work)?;
                if let Some(lead) = lead
                    && let Some(conflict) =
                        self.conflicting_span(lead, edge, Some(contact), false, None, work)?
                {
                    return Ok(Clearance::Track(conflict));
                }
                self.path_conflict(body, edge, false, work)?
            }
        };
        if let Some(conflict) = conflict {
            return Ok(Clearance::Track(conflict));
        }
        if let Some(check) = runway {
            return self.ports.check(edge, check, crossings, work);
        }
        Ok(Clearance::Clear(crossings))
    }

    fn path_conflict(
        &self,
        path: &[RoutePoint],
        edge: Option<usize>,
        leads_only: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<OrthoSegment>> {
        let mut conflict = None;
        OrthoSegment::visit_merged(path, work, |leg, work| {
            if conflict.is_none() {
                conflict = self.conflicting_span(leg, edge, None, leads_only, None, work)?;
            }
            Ok(())
        })?;
        Ok(conflict)
    }

    fn conflicting_span(
        &self,
        leg: OrthoSegment,
        edge: Option<usize>,
        shared: Option<LoopContact>,
        leads_only: bool,
        mut crossings: Option<&mut usize>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<OrthoSegment>> {
        let mut query = lane_bounds(leg);
        let parallel = match leg.axis {
            Axis::Horizontal => &mut query.y,
            Axis::Vertical => &mut query.x,
        };
        *parallel = [leg.fixed - self.spacing, leg.fixed + self.spacing];
        let mut conflict = None;
        let mut inspect = |occupied: Bounds| {
            let (along, across) = track_axes(leg.axis, occupied);
            if across[0] == across[1] {
                conflict = self.parallel_conflict(leg, along, across[0], false);
                return conflict.is_some();
            }
            if let Some(count) = crossings.as_deref_mut()
                && leg.min < along[0]
                && along[0] < leg.max
                && across[0] < leg.fixed
                && leg.fixed < across[1]
            {
                *count += 1;
            }
            false
        };
        if !leads_only
            && self
                .tracks
                .visit_overlaps_with_work(query, work, |bounds, _| Ok(inspect(bounds)))?
        {
            return Ok(conflict);
        }
        self.loop_leads
            .bounds
            .visit_overlaps_with_work(query, work, |bounds, work| {
                if let Some(contact) = shared {
                    work.visit(1)?;
                    if self.loop_leads.contacts.get(&LoopLeads::key(bounds)) == Some(&Some(contact))
                    {
                        return Ok(false);
                    }
                }
                Ok(inspect(bounds))
            })?;
        if conflict.is_none()
            && !leads_only
            && let Some(leads) = &self.ports.leads
        {
            let _ = leads.visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                match entry {
                    BvhEntry::Node(bounds) => Ok(Continue(bounds.overlaps(query))),
                    BvhEntry::Item(lead) if edge != Some(lead.edge) => {
                        let (along, across) = track_axes(leg.axis, lead.bounds);
                        if across[0] == across[1] {
                            conflict = self.parallel_conflict(leg, along, across[0], true);
                            if conflict.is_some() {
                                return Ok(Break(()));
                            }
                        }
                        Ok(Continue(true))
                    }
                    BvhEntry::Item(_) => Ok(Continue(true)),
                }
            })?;
        }
        Ok(conflict)
    }

    fn parallel_conflict(
        &self,
        leg: OrthoSegment,
        along: [f64; 2],
        fixed: f64,
        reserved_port: bool,
    ) -> Option<OrthoSegment> {
        let (min, max) = (leg.min.max(along[0]), leg.max.min(along[1]));
        let overlap = max - min;
        if overlap <= self.roundoff {
            return None;
        }
        let gap = (fixed - leg.fixed).abs();
        let run = if reserved_port {
            leg.max - leg.min
        } else {
            overlap
        };
        (gap == 0.0 || (gap + self.roundoff < self.spacing && run >= PARALLEL_RUN))
            .then_some(OrthoSegment { min, max, ..leg })
    }
}

fn track_axes(axis: Axis, bounds: Bounds) -> ([f64; 2], [f64; 2]) {
    match axis {
        Axis::Horizontal => (bounds.x, bounds.y),
        Axis::Vertical => (bounds.y, bounds.x),
    }
}

#[derive(Clone, Copy)]
pub(super) enum TrackClaim {
    Full,
    LoopBody,
    SharedLoop(LoopContact),
}

pub(super) enum RouteClaim<'a> {
    Local(Vec<RoutePoint>),
    Stitched(&'a [RoutePoint]),
}

impl RouteClaim<'_> {
    fn points(&self) -> &[RoutePoint] {
        match self {
            Self::Local(points) => points,
            Self::Stitched(points) => points,
        }
    }
}

/// Seat claims and route geometry stay private until every index write has been admitted.
pub(super) struct OccupancyTransaction<'a> {
    scope: &'a mut ScopeOccupancy,
    ports: Option<PortReservations>,
    claim: Option<(RouteClaim<'a>, TrackClaim)>,
}

impl<'a> OccupancyTransaction<'a> {
    pub(super) fn stage_route(&mut self, route: RouteClaim<'a>, tracks: TrackClaim) {
        self.claim = Some((route, tracks));
    }

    pub(super) fn reserve_ports(
        &mut self,
        ctx: &Routing<'_>,
        parts: &[Part],
        sites: &[Site],
        guard_runways: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let keep_leads = ctx.native_cards();
        if parts.len() <= 1 || (!keep_leads && !guard_runways) {
            return Ok(());
        }
        let native = ctx.card_profile != Some(CardGridGeometryProfile::Classic);
        let mut leads = Vec::new();
        let mut runways = Vec::new();
        for part in parts {
            work.visit(1)?;
            let ends = [part.from, part.to];
            let has_junction = ends
                .into_iter()
                .any(|end| sites[end.site].contact == Contact::JunctionCenter);
            let loop_contact = same_loop_contact(part, sites);
            for end in ends {
                work.visit(1)?;
                let site = sites[end.site];
                if keep_leads && loop_contact.is_none() && site.contact != Contact::JunctionCenter {
                    let (lead, side) = ctx.lead(site, end.inner)?;
                    if let Some(segment) = OrthoSegment::between(knot(site.at, side.axis()), lead) {
                        push(
                            &mut leads,
                            ReservedLead {
                                edge: part.edge,
                                bounds: lane_bounds(segment),
                            },
                        )?;
                    }
                }
                if guard_runways
                    && !has_junction
                    && (site.marker.length > 0.0 || site.runway > 0.0)
                    && site.marker.width > 0.0
                {
                    let side = if end.inner {
                        opposite(site.side)
                    } else {
                        site.side
                    };
                    let marker = MarkerMetrics {
                        length: if native && site.runway > 0.0 {
                            site.runway
                        } else {
                            site.runway.max(site.marker.length + MIN_MARKER_LEAD)
                        },
                        width: if native {
                            site.port_width.max(site.marker.width)
                        } else {
                            site.marker.width
                        },
                    };
                    push(
                        &mut runways,
                        Runway {
                            edge: part.edge,
                            bounds: Bounds::marker(site.at, side, marker),
                            loop_contact,
                        },
                    )?;
                }
            }
        }
        self.ports = Some(PortReservations {
            leads: if leads.is_empty() {
                None
            } else {
                Some(Bvh::build_with_work(leads, |lead| lead.bounds, work)?)
            },
            runways: if runways.is_empty() {
                None
            } else {
                Some(Bvh::build_with_work(runways, |runway| runway.bounds, work)?)
            },
            native,
        });
        Ok(())
    }

    pub(super) fn commit(self, work: &mut Work<'_>) -> LayoutResult<()> {
        let Self {
            scope,
            ports,
            claim,
        } = self;
        let mut tracks = scope.tracks.append();
        let mut loop_bounds = scope.loop_leads.bounds.append();
        let mut shared = None;
        if let Some((route, claim)) = &claim {
            if matches!(route, RouteClaim::Local(_))
                && scope.routes.len() == scope.routes.capacity()
            {
                work.charge(1)?;
                scope
                    .routes
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
            }
            let points = route.points();
            let body = match claim {
                TrackClaim::Full => points,
                TrackClaim::LoopBody => &points[1..points.len() - 1],
                TrackClaim::SharedLoop(contact) => {
                    let (lead, body) = loop_lead(points, *contact, work)?;
                    shared = lead.map(|lead| (lane_bounds(lead), *contact));
                    body
                }
            };
            OrthoSegment::visit_merged(body, work, |leg, work| {
                tracks.insert(lane_bounds(leg), work)
            })?;
        }
        if let Some((bounds, _)) = shared {
            work.visit(1)?;
            if !scope
                .loop_leads
                .contacts
                .contains_key(&LoopLeads::key(bounds))
            {
                work.charge(1)?;
                scope
                    .loop_leads
                    .contacts
                    .try_reserve(1)
                    .map_err(|_| LayoutError::AllocationLimit)?;
                loop_bounds.insert(bounds, work)?;
            }
        }
        work.finish()?;
        if let Some((bounds, contact)) = shared {
            scope
                .loop_leads
                .contacts
                .entry(LoopLeads::key(bounds))
                .and_modify(|existing| {
                    if *existing != Some(contact) {
                        *existing = None;
                    }
                })
                .or_insert(Some(contact));
        }
        if let Some(ports) = ports {
            scope.ports = ports;
        }
        if let Some((RouteClaim::Local(points), _)) = claim {
            scope.routes.push(points);
        }
        tracks.commit();
        loop_bounds.commit();
        Ok(())
    }
}

impl PortReservations {
    fn check(
        &self,
        edge: Option<usize>,
        RunwayCheck {
            contacts,
            path,
            shared_loop,
        }: RunwayCheck<'_>,
        crossings: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Clearance> {
        let Some(index) = self.runways.as_ref().filter(|_| !path.is_empty()) else {
            return Ok(Clearance::Clear(crossings));
        };
        work.visit(path.len())?;
        let (start, end) = (position(path[0]), position(path[path.len() - 1]));
        let leads = [[contacts[0], start], [end, contacts[1]]];
        let lead_bounds = leads.map(|[from, to]| Bounds::between(from, to));
        let envelope = path[1..]
            .iter()
            .fold(Bounds::between(start, start), |mut e, &p| {
                e.include(position(p));
                e
            });
        let envelope = shared_loop
            .into_iter()
            .flat_map(|guard| guard.markers.into_iter().flatten())
            .fold(envelope, Bounds::union);
        let lead_hit = |b: Bounds| lead_bounds.iter().any(|&lead| b.overlaps(lead));
        let mut blockage = Clearance::Clear(crossings);
        let _ = index.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            let runway = match entry {
                BvhEntry::Node(b) => return Ok(Continue(b.overlaps(envelope) || lead_hit(b))),
                BvhEntry::Item(r) if Some(r.edge) == edge => return Ok(Continue(true)),
                BvhEntry::Item(r) => r,
            };
            let bounds = runway.bounds;
            let hits = if self.native {
                leads.map(|[from, to]| bounds.intersects_segment(from, to, false))
            } else {
                lead_bounds.map(|lead| bounds.overlaps(lead))
            };
            let touches_lead = hits.into_iter().any(|hit| hit);
            if let Some(guard) = shared_loop
                && runway.loop_contact != Some(guard.contact)
                && (touches_lead
                    || guard
                        .markers
                        .into_iter()
                        .flatten()
                        .any(|marker| bounds.overlaps_strictly(marker)))
            {
                blockage = Clearance::Runway(bounds);
                return Ok(Break(()));
            }
            let inside = |p| bounds.intersects_segment(p, p, false);
            if touches_lead {
                blockage = Clearance::FixedLead(crossings);
                if !self.native && (inside(start) || inside(end)) {
                    return Ok(Continue(true));
                }
            }
            if bounds.overlaps(envelope) {
                let first = if hits[0] && inside(start) {
                    escape(path.iter(), inside, work)?.unwrap_or(0)
                } else {
                    0
                };
                let last = if hits[1] && inside(end) {
                    path.len() - escape(path.iter().rev(), inside, work)?.unwrap_or(0)
                } else {
                    path.len()
                };
                let middle = &path[first.min(last)..last];
                work.visit(middle.len().saturating_sub(1))?;
                if middle
                    .windows(2)
                    .any(|l| bounds.intersects_segment(position(l[0]), position(l[1]), false))
                {
                    blockage = Clearance::Runway(bounds);
                    return Ok(Break(()));
                }
            }
            Ok(Continue(true))
        })?;
        Ok(blockage)
    }
}

fn escape<'a>(
    points: impl Iterator<Item = &'a RoutePoint>,
    inside: impl Fn(Point) -> bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<usize>> {
    for (index, &point) in points.enumerate() {
        work.visit(1)?;
        if !inside(position(point)) {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn loop_lead<'a>(
    path: &'a [RoutePoint],
    contact: LoopContact,
    work: &mut Work<'_>,
) -> LayoutResult<(Option<OrthoSegment>, &'a [RoutePoint])> {
    let Some(&anchor) = path.first() else {
        return Ok((None, path));
    };
    let on_lead = |p| {
        cross(contact.side, position(p)) == cross(contact.side, contact.at)
            && leaves(contact.side, anchor, p)
    };
    let mut first = 0;
    let mut last = path.len() - 1;
    while first < last {
        work.visit(1)?;
        if !on_lead(path[first + 1]) {
            break;
        }
        first += 1;
    }
    while last > first {
        work.visit(1)?;
        if !on_lead(path[last - 1]) {
            break;
        }
        last -= 1;
    }
    let lead = [path[first], path[last]]
        .into_iter()
        .filter_map(|end| OrthoSegment::between(anchor, end))
        .max_by(|a, b| (a.max - a.min).total_cmp(&(b.max - b.min)));
    Ok((lead, &path[first..=last]))
}

pub(super) fn lane_bounds(seg: OrthoSegment) -> Bounds {
    let (along, cross) = ([seg.min, seg.max], [seg.fixed; 2]);
    match seg.axis {
        Axis::Horizontal => Bounds { x: along, y: cross },
        Axis::Vertical => Bounds { x: cross, y: along },
    }
}
