//! Swimlane margin planning, cross-lane handoff routing, and same-lane alignment orchestrator.

use super::apron::{ApronState, ApronTracks, apron_padding, route_apron};
use super::scene::{
    AlignmentConflictBuilder, Footprint, Handoffs, LaneScene, OuterRail, Owner, Paint, Proposal,
    doubles_back, fits_runway, inflate, marker_fp, strict_separation,
};
use super::*;
use crate::flat::lanes::LanePlacement;
use crate::geom::Bounds;
use crate::{MIN_MARKER_LEAD, Spacing};

pub(super) fn runway(distance: f64, spacing: &Spacing) -> LayoutResult<f64> {
    finite(distance.max(MIN_MARKER_LEAD) + spacing.edge * 0.5)
}

pub(super) struct Lanes<'a> {
    pub(super) axes: Axes,
    pub(super) owners: &'a [usize],
    pub(super) rects: Vec<(Rect, Option<Point>)>,
    pub(super) feedback: &'a [Option<usize>],
}

pub(super) fn items(wire: &Wire, graph: &Graph) -> Option<[usize; 2]> {
    let [
        End::Item {
            slot: a,
            child: None,
            ..
        },
        End::Item {
            slot: b,
            child: None,
            ..
        },
    ] = wire.ends
    else {
        return None;
    };
    (a != b
        && !graph.nodes[a].solver.group_proxy
        && !graph.nodes[b].solver.group_proxy
        && wire.spec.start_label.is_none()
        && wire.spec.end_label.is_none())
    .then_some([a, b])
}

/// A crosswise segment can pass through an open cell, but a lane with a title or
/// contents owns its full shell. Inside the bank its two end walls align with
/// the other lanes, so any shortcut between lanes on either side would enter it.
pub(super) struct ClosedLanes {
    prefix: Vec<usize>,
    closed: Vec<usize>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ForeignLanes<'a> {
    closed: &'a [usize],
    endpoints: [usize; 2],
}

impl<'a> ForeignLanes<'a> {
    pub(super) fn is_empty(self) -> bool {
        self.iter().next().is_none()
    }

    pub(super) fn iter(self) -> impl DoubleEndedIterator<Item = usize> + Clone + 'a {
        self.closed
            .iter()
            .copied()
            .filter(move |lane| !self.endpoints.contains(lane))
    }
}

impl ClosedLanes {
    pub(super) fn new(graph: &Graph, owners: &[usize], work: &mut Work<'_>) -> LayoutResult<Self> {
        let ids = &graph.lane_order;
        work.charge(ids.len())?;
        let mut prefix = filled(ids.len(), 0)?;
        for &lane in owners {
            work.visit(1)?;
            prefix[lane] = 1;
        }
        let mut closed = reserved(ids.len())?;
        let mut count = 0;
        for (index, (entry, &id)) in prefix.iter_mut().zip(ids).enumerate() {
            work.visit(1)?;
            if *entry > 0 || graph.groups[id.0 as usize].title.is_some() {
                count += 1;
                closed.push(index);
            }
            *entry = count;
        }
        Ok(Self { prefix, closed })
    }

    pub(super) fn between(&self, a: usize, b: usize) -> bool {
        let (lo, hi) = (a.min(b), a.max(b));
        lo < hi && self.prefix[lo] < self.prefix[hi - 1]
    }

    fn endpoints(wire: &Wire, owners: &[usize]) -> [usize; 2] {
        wire.ends.map(|end| match end {
            End::Lane { index, .. } => index,
            End::Item { slot, .. } => owners[slot],
            End::Border { .. } => unreachable!("the lane bank is the root scope"),
        })
    }

    pub(super) fn for_wire(&self, wire: &Wire, owners: &[usize]) -> &[usize] {
        let ends = Self::endpoints(wire, owners);
        let (lo, hi) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
        if lo < hi {
            &self.closed[self.prefix[lo]..self.prefix[hi - 1]]
        } else {
            &[]
        }
    }

    pub(super) fn excluding_endpoints(&self, wire: &Wire, owners: &[usize]) -> ForeignLanes<'_> {
        ForeignLanes {
            closed: &self.closed,
            endpoints: Self::endpoints(wire, owners),
        }
    }
}

pub(super) fn clears_closed_lanes(
    points: impl IntoIterator<Item = Point>,
    foreign: ForeignLanes<'_>,
    shells: &[(Rect, Option<Point>)],
    half_stroke: f64,
    markers: [Option<crate::geom::Bounds>; 2],
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let (Some(first), Some(last)) = (foreign.iter().next(), foreign.iter().next_back()) else {
        return Ok(true);
    };
    let bank = Bounds::of(shells[first].0).union(Bounds::of(shells[last].0));
    let clears = |ink: Bounds, marker: bool, work: &mut Work<'_>| -> LayoutResult<bool> {
        work.visit(1)?;
        let overlaps = |wall| {
            if marker {
                ink.overlaps(wall)
            } else {
                ink.overlaps_strictly(wall)
            }
        };
        if overlaps(bank) {
            for lane in foreign.iter() {
                work.visit(1)?;
                let bounds = Bounds::of(shells[lane].0);
                if bounds.has_area() && overlaps(bounds) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    };
    for ink in markers.into_iter().flatten() {
        if !clears(ink, true, work)? {
            return Ok(false);
        }
    }
    let mut points = points.into_iter();
    let Some(mut from) = points.next() else {
        return Ok(true);
    };
    for to in points {
        let ink = inflate(Bounds::between(from, to), half_stroke);
        if !clears(ink, false, work)? {
            return Ok(false);
        }
        from = to;
    }
    Ok(true)
}

/// Record the nearer wall for ranked feedback before coordinates are finalized. Routing
/// decides whether to use it and how much padding to retain after testing the actual scene.
pub(super) fn feedback_preferences(
    placement: LanePlacement<'_>,
    graph: &Graph,
    wires: &[Wire],
    owners: &[usize],
    deferred: &[bool],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<usize>>> {
    work.charge(wires.len())?;
    let mut preferences = filled(wires.len(), None)?;
    let mut reversed = placement.reversed_edges().peekable();
    let mut active = 0;
    for (id, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        if !wire.flat() || deferred.get(id).copied().unwrap_or(false) {
            continue;
        }
        let is_reversed = reversed.next_if_eq(&active).is_some();
        active += 1;
        if is_reversed
            && let Some(slots @ [a, b]) = items(wire, graph)
            && owners[a] == owners[b]
        {
            preferences[id] = Some(usize::from(placement.nearer_after(owners[a], slots)));
        }
    }
    Ok(preferences)
}

fn prefer_route(best: &mut Option<Proposal>, next: Option<Proposal>) -> bool {
    if let Some(next) = next
        && best.as_ref().is_none_or(|old| {
            next.crossings
                .cmp(&old.crossings)
                .then_with(|| next.length().total_cmp(&old.length()))
                .is_lt()
        })
    {
        *best = Some(next);
        return true;
    }
    false
}

#[test]
fn exterior_route_can_replace_a_longer_interior_route_without_fewer_crossings() {
    let proposal = |length, crossings| {
        let source = Point { x: 0.0, y: 0.0 };
        let target = Point { x: length, y: 0.0 };
        Proposal {
            id: 0,
            slots: [0, 1],
            contacts: [
                Contact {
                    at: source,
                    side: Side::Right,
                },
                Contact {
                    at: target,
                    side: Side::Left,
                },
            ],
            points: [source, target]
                .map(|at| crate::RoutePoint::new(at.x, at.y, Axis::Horizontal))
                .to_vec(),
            label: None,
            ink: [None; 3],
            half_width: 0.0,
            crossings,
            outer: None,
            side_margins: [None; 2],
        }
    };
    let mut interior = Some(proposal(250.0, 0));
    assert!(prefer_route(&mut interior, Some(proposal(80.0, 0))));
    assert!(!prefer_route(&mut interior, Some(proposal(60.0, 1))));
    assert_eq!(interior.unwrap().length(), 80.0);
}

fn route_handoff(
    scene: &LaneScene<'_>,
    id: usize,
    wire: &Wire,
    slots: [usize; 2],
    lanes: &Lanes<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Proposal>> {
    let [a, b] = slots.map(|s| scene.nodes[s].center());
    let [from, to] = slots.map(|s| lanes.owners[s]);
    let across_s = lanes.axes.cross[usize::from(from < to)];
    let flow = match (
        lanes.axes.along(a) < lanes.axes.along(b),
        lanes.axes.start.axis(),
    ) {
        (true, Axis::Vertical) => Side::Bottom,
        (true, Axis::Horizontal) => Side::Right,
        (false, Axis::Vertical) => Side::Top,
        (false, Axis::Horizontal) => Side::Left,
    };
    let mut best: Option<Proposal> = None;
    for (leave, enter) in [
        (across_s, routes::opposite(flow)),
        (flow, routes::opposite(across_s)),
    ] {
        let [Some(source), Some(target)] = [
            scene.contact(wire, 0, slots[0], leave),
            scene.contact(wire, 1, slots[1], enter),
        ] else {
            continue;
        };
        let turn = if leave.axis() == Axis::Horizontal {
            Point {
                x: target.at.x,
                y: source.at.y,
            }
        } else {
            Point {
                x: source.at.x,
                y: target.at.y,
            }
        };
        let cand = scene.propose(
            id,
            wire,
            (slots, slots.map(|s| scene.nodes[s])),
            ([source, target], &[turn]),
            None,
            work,
        )?;
        if cand.as_ref().is_some_and(|p| p.crossings == 0) {
            return Ok(cand);
        }
        prefer_route(&mut best, cand);
    }
    Ok(best)
}

fn route_bypass(
    scene: &LaneScene<'_>,
    id: usize,
    wire: &Wire,
    slots: [usize; 2],
    (lanes, outside): (&Lanes<'_>, bool),
    work: &mut Work<'_>,
) -> LayoutResult<Option<Proposal>> {
    let axes = lanes.axes;
    let rects = slots.map(|s| scene.nodes[s]);
    let owners = slots.map(|s| lanes.owners[s]);
    let end_spans = rects.map(|r| axes.cross.map(|s| cross(axes.start, face(r, s, 0.0))));
    let inset = scene.spacing.edge.max(1.0) * 0.5;
    let runways = wire.spec.marker_runways();
    let mut best: Option<Proposal> = None;
    for lane in owners {
        for (i, (side, inward)) in [(axes.cross[0], 1.0), (axes.cross[1], -1.0)]
            .into_iter()
            .enumerate()
        {
            work.visit(1)?;
            let boundary = cross(axes.start, face(lanes.rects[lane].0, side, 0.0));
            let (rail, outer) = if outside {
                if lane != if i == 0 { 0 } else { lanes.rects.len() - 1 } {
                    continue;
                }
                let mut reach = inward * boundary;
                for (end, span) in end_spans.iter().enumerate() {
                    reach = reach.min(inward * span[i] - runway(runways[end], scene.spacing)?);
                }
                let rail = inward * (reach - inset);
                let b = rail - inward * inset;
                if !b.is_finite() {
                    continue;
                }
                (
                    rail,
                    Some(OuterRail {
                        side: i,
                        boundary: b,
                    }),
                )
            } else {
                (boundary + inward * inset, None)
            };
            let [Some(s_side), Some(t_side)] = end_spans.map(|[lo, hi]| {
                if rail < lo {
                    Some(axes.cross[0])
                } else if rail > hi {
                    Some(axes.cross[1])
                } else {
                    None
                }
            }) else {
                continue;
            };
            let [Some(source), Some(target)] = [
                scene.contact(wire, 0, slots[0], s_side),
                scene.contact(wire, 1, slots[1], t_side),
            ] else {
                continue;
            };
            let contacts = [source, target];
            let corners = contacts.map(|c| axes.physical(rail, axes.along(c.at)));
            let Some(mut cand) =
                scene.propose(id, wire, (slots, rects), (contacts, &corners), None, work)?
            else {
                continue;
            };
            cand.outer = outer;
            prefer_route(&mut best, Some(cand));
        }
    }
    Ok(best)
}

fn route_feedback(
    scene: &LaneScene<'_>,
    (id, wire): (usize, &Wire),
    slots: [usize; 2],
    lanes: &Lanes<'_>,
    (side_used, pending_used, needed, can_retry): (
        [usize; 2],
        &mut [usize; 2],
        &mut [f64; 2],
        bool,
    ),
    work: &mut Work<'_>,
) -> LayoutResult<Option<Proposal>> {
    let axes = lanes.axes;
    let lane = lanes.owners[slots[0]];
    let shell = lanes.rects[lane].0;
    let spacing = scene.spacing;
    let pitch = spacing.port_pitch.max(spacing.edge).max(1.0);
    let runways = wire.spec.marker_runways();
    let guards = [runway(runways[0], spacing)?, runway(runways[1], spacing)?];
    let rects = slots.map(|s| scene.nodes[s]);
    let near = lanes.feedback[id].unwrap_or_else(|| {
        let coords = rects.map(|r| cross(axes.start, r.center()));
        usize::from(coords[0].midpoint(coords[1]) > cross(axes.start, shell.center()))
    });
    let mut best = None;
    let mut pending: Option<(usize, usize, f64, Proposal)> = None;
    for i in [near, 1 - near] {
        work.visit(1)?;
        let side = axes.cross[i];
        let [Some(source), Some(target)] = [
            scene.contact(wire, 0, slots[0], side),
            scene.contact(wire, 1, slots[1], side),
        ] else {
            continue;
        };
        let contacts = [source, target];
        let inward = if i == 0 { 1.0 } else { -1.0 };
        let border = cross(axes.start, face(shell, side, 0.0));
        let inset = finite(spacing.edge * 0.5 + side_used[i] as f64 * pitch)?;
        let reach = contacts
            .into_iter()
            .zip(guards)
            .map(|(c, guard)| inward * (cross(axes.start, c.at) - border) - guard)
            .fold(f64::INFINITY, f64::min);
        if reach <= inset && !can_retry {
            continue;
        }
        let offset = inset.min(reach - 0.5);
        let track = finite(border + inward * offset)?;
        let corners = contacts.map(|c| axes.physical(track, axes.along(c.at)));
        let Some(mut candidate) =
            scene.propose(id, wire, (slots, rects), (contacts, &corners), None, work)?
        else {
            continue;
        };
        let padding = apron_padding(runways[0].max(runways[1]), inset, spacing)?;
        candidate.side_margins[0] = Some((lane, i, padding));
        if offset < inset {
            let slot_index = side_used[i] + pending_used[i];
            let req_inset = finite(spacing.edge * 0.5 + slot_index as f64 * pitch)?;
            let req_padding = apron_padding(runways[0].max(runways[1]), req_inset, spacing)?;
            let replace = pending.as_ref().is_none_or(|(prev_slots, _, _, prev)| {
                (candidate.crossings, slot_index) < (prev.crossings, *prev_slots)
                    || ((candidate.crossings, slot_index) == (prev.crossings, *prev_slots)
                        && candidate.length() < prev.length())
            });
            if replace {
                pending = Some((slot_index, i, req_padding, candidate));
            }
        } else {
            prefer_route(&mut best, Some(candidate));
        }
    }
    if best.is_none()
        && let Some((_, side, req_padding, _)) = pending
    {
        needed[side] = needed[side].max(req_padding);
        pending_used[side] += 1;
    }
    Ok(best)
}

pub(super) struct RouteAttempt<'a> {
    pub(super) wires: &'a mut [Wire],
    pub(super) topology: &'a super::scene::WireTopology,
    pub(super) deferred: &'a [bool],
    pub(super) required_exits: bool,
    pub(super) current_margins: &'a [[f64; 2]],
    pub(super) closed: &'a ClosedLanes,
    pub(super) allow_outer: bool,
    pub(super) can_retry: bool,
}

/// Evaluate each edge against the ranked routes still present and every accepted replacement.
/// A zero-crossing interior route needs no apron search.
pub(super) fn improve(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &mut Lanes<'_>,
    frames: FrameView<'_>,
    attempt: RouteAttempt<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Handoffs> {
    let RouteAttempt {
        wires,
        topology,
        deferred,
        required_exits,
        current_margins,
        closed,
        allow_outer,
        can_retry,
    } = attempt;
    work.charge(lanes.rects.len())?;
    let mut used_margins = filled(lanes.rects.len(), [0.0_f64; 2])?;
    let mut next_margins = filled(lanes.rects.len(), [0.0_f64; 2])?;
    if required_exits {
        work.charge(current_margins.len())?;
        next_margins.copy_from_slice(current_margins);
    }
    let (mut blocked_exits, mut long_exits) = (0, 0);
    let mut cands = Vec::new();
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if let Some(slots) = items(w, graph) {
            let [a, b] = slots.map(|s| lanes.owners[s]);
            if a != b
                || w.route
                    .as_ref()
                    .is_some_and(|edge| edge.reversed_for_ranking)
            {
                let length = (lanes.axes.along(nodes[slots[0]].center())
                    - lanes.axes.along(nodes[slots[1]].center()))
                .abs();
                push(
                    &mut cands,
                    (id, slots, a == b, closed.between(a, b), length),
                )?;
            }
        }
    }
    if cands.is_empty() {
        return Ok(Handoffs {
            accepted: Vec::new(),
            used_margins,
            next_margins,
            blocked_exits,
            long_exits,
            outside: [None; 2],
        });
    }
    work.charge_sort(cands.len())?;
    cands.sort_unstable_by(|&(a, _, fa, ca, da), &(b, _, fb, cb, db)| {
        // Reserve the few legal exits for edges separated by a closed lane before
        // routes that have open interior cells or a choice of side rails.
        (!ca, !deferred.get(a).copied().unwrap_or(false), !fa)
            .cmp(&(!cb, !deferred.get(b).copied().unwrap_or(false), !fb))
            .then_with(|| {
                if fa && fb {
                    db.total_cmp(&da)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then(a.cmp(&b))
    });

    let mut scene = LaneScene::build(
        ctx,
        graph,
        nodes,
        lanes,
        frames,
        (wires, deferred, topology),
        work,
    )?;
    let mut apron_tracks = ApronTracks::default();
    work.charge(lanes.rects.len().saturating_mul(2))?;
    let mut side_used = filled(lanes.rects.len(), [0usize; 2])?;
    let mut pending_used = filled(lanes.rects.len(), [0usize; 2])?;
    let (mut outside, mut outer_titles) = ([None; 2], [None; 2]);
    'candidates: for (id, slots, is_feedback, needs_exit, _) in cands {
        work.visit(1)?;
        let wire = &wires[id];
        let mut selected_tracks = apron_tracks;
        let prop = if is_feedback {
            let lane = lanes.owners[slots[0]];
            route_feedback(
                &scene,
                (id, wire),
                slots,
                lanes,
                (
                    side_used[lane],
                    &mut pending_used[lane],
                    &mut next_margins[lane],
                    can_retry && !required_exits,
                ),
                work,
            )?
        } else {
            let [from, to] = slots.map(|s| lanes.owners[s]);
            let mut interior = None;
            if !needs_exit {
                prefer_route(
                    &mut interior,
                    route_handoff(&scene, id, wire, slots, lanes, work)?,
                );
                if interior.as_ref().is_none_or(|p| p.crossings > 0) {
                    prefer_route(
                        &mut interior,
                        route_bypass(&scene, id, wire, slots, (lanes, false), work)?,
                    );
                }
                if interior.is_none() && allow_outer {
                    interior = route_bypass(&scene, id, wire, slots, (lanes, true), work)?;
                }
            }
            if (needs_exit || deferred.get(id) == Some(&true) || from.abs_diff(to) > 1)
                && interior
                    .as_ref()
                    .is_none_or(|p| p.crossings > 1 || p.excessive_detour())
            {
                let mut trial_tracks = apron_tracks;
                let apron = route_apron(
                    &scene,
                    (id, wire),
                    slots,
                    (lanes, ctx.options),
                    &mut trial_tracks,
                    ApronState {
                        needed: &mut next_margins,
                        current: current_margins,
                        side_used: &side_used,
                        can_retry: can_retry && interior.is_none(),
                        foreign: if required_exits && needs_exit {
                            closed.excluding_endpoints(wire, lanes.owners)
                        } else {
                            ForeignLanes::default()
                        },
                    },
                    work,
                )?;
                if prefer_route(&mut interior, apron) {
                    selected_tracks = trial_tracks;
                }
            }
            interior
        };
        let Some(prop) = prop else {
            blocked_exits += usize::from(needs_exit);
            continue;
        };
        let wider = prop.outer.filter(|r| {
            outside[r.side].is_none_or(|b| {
                if r.side == 0 {
                    r.boundary < b
                } else {
                    r.boundary > b
                }
            })
        });
        let (mut titles, mut placement) = (outer_titles, None);
        if let Some(rail) = wider {
            let lane = rail.lane(lanes.rects.len());
            let group = ctx.graph.lane_order[lane];
            if let Some(sz) = ctx.graph.groups[group.0 as usize].title
                && let (_, Some(center)) = rail.place(lanes.axes, lanes.rects[lane])?
            {
                let title = Bounds::centered(center, sz);
                if !scene.title_clear(title, lane, id, titles[1 - rail.side], work)? {
                    continue;
                }
                titles[rail.side] = Some(title);
                placement = Some((lane, center));
            }
        }
        if titles.iter().any(Option::is_some) {
            for (bounds, paint) in prop.footprints() {
                work.visit(1)?;
                let ink = paint.footprint(bounds);
                if titles.iter().flatten().any(|t| ink.overlaps(*t)) {
                    continue 'candidates;
                }
            }
        }
        let _ = scene.replace_wire(id, prop.footprints(), work)?;
        long_exits += usize::from(needs_exit && prop.excessive_detour());
        apron_tracks = selected_tracks;
        for (lane, side, req) in prop.side_margins.into_iter().flatten() {
            used_margins[lane][side] = used_margins[lane][side].max(req);
            side_used[lane][side] += 1;
        }
        if let Some(rail) = wider {
            outside[rail.side] = Some(rail.boundary);
            outer_titles = titles;
        }
        if let Some((lane, center)) = placement {
            lanes.rects[lane].1 = Some(center);
        }
        prop.apply(&mut wires[id]);
    }

    for (next, used) in next_margins.iter_mut().zip(&used_margins) {
        work.visit(1)?;
        for side in 0..2 {
            next[side] = next[side].max(used[side]);
        }
    }
    let accepted = scene.accepted_wires(work)?;
    Ok(Handoffs {
        accepted,
        used_margins,
        next_margins,
        blocked_exits,
        long_exits,
        outside,
    })
}

struct AlignTail {
    edge: usize,
    end: usize,
    contact: Contact,
    elbow: Option<(usize, Point)>,
    ink: [Option<Footprint>; 3],
}

struct Alignment {
    slots: [usize; 2],
    moved: usize,
    rect: Rect,
    straight: Proposal,
    tail: Option<AlignTail>,
}

fn move_tail(
    scene: &LaneScene<'_>,
    (edge, end): (usize, usize),
    wire: &Wire,
    (slot, rect, delta): (usize, Rect, Point),
    work: &mut Work<'_>,
) -> LayoutResult<Option<AlignTail>> {
    let route = wire.route.as_ref().expect("resolved companion lane route");
    if route.points.len() < 3
        || route.shared_bus
        || named(wire.ends[end].port()).is_some()
        || wire.spec.start_label.is_some()
        || wire.spec.end_label.is_some()
    {
        return Ok(None);
    }
    let old = travel(wire, end);
    let at = cross(old.side, translated(old.at, delta));
    let contact = Contact {
        at: face(rect, old.side, at),
        ..old
    };
    let index = if end == 0 { 0 } else { route.points.len() - 1 };
    let next = if end == 0 { 1 } else { index - 1 };
    let far = if end == 0 { 2 } else { index - 2 };
    let near = point(route.points[next]);
    if !fits_runway(old, near, 0.0) {
        return Ok(None);
    }
    let elbow_pt = point(route.points[far]);
    let (mut swept, mut added, mut new_near, mut moved_elbow) = (None, None, near, None);
    if cross(old.side, old.at) != at {
        if route.points[next].kind != crate::KnotKind::Free {
            return Ok(None);
        }
        let (from, to) = match old.side.axis() {
            Axis::Horizontal if near.x == elbow_pt.x => {
                new_near.y = at;
                (near.y, elbow_pt.y)
            }
            Axis::Vertical if near.y == elbow_pt.y => {
                new_near.x = at;
                (near.x, elbow_pt.x)
            }
            _ => return Ok(None),
        };
        if !((from < to && at < to) || (from > to && at > to)) {
            return Ok(None);
        }
        swept = Some(Bounds::between(near, new_near));
        if (at < from && from < to) || (at > from && from > to) {
            added = swept;
        }
        moved_elbow = Some((next, new_near));
    }
    let runways = wire.spec.marker_runways();
    let peer = 1 - end;
    if !fits_runway(contact, new_near, runway(runways[end], scene.spacing)?)
        || (route.points.len() == 3
            && !fits_runway(
                travel(wire, peer),
                new_near,
                runway(runways[peer], scene.spacing)?,
            ))
        || doubles_back(contact.at, new_near, elbow_pt)
    {
        return Ok(None);
    }
    let first = Bounds::between(contact.at, new_near);
    let second = Bounds::between(new_near, elbow_pt);
    let body = Bounds::of(rect);
    let body_guard = inflate(body, scene.spacing.edge);
    let near_marker = marker_fp(
        contact,
        [wire.spec.start_marker, wire.spec.end_marker][end],
        Some((&scene.graph.nodes[slot], rect)),
    );
    let ink = [Some(first), added, near_marker];
    let peer_slot = wire.ends[peer].node().map(|n| n.0 as usize);
    let peer_marker = marker_fp(
        travel(wire, peer),
        [wire.spec.start_marker, wire.spec.end_marker][peer],
        peer_slot.map(|s| (&scene.graph.nodes[s], scene.nodes[s])),
    );
    if second.overlaps_strictly(body)
        || near_marker.is_some_and(|fp| fp.overlaps(second))
        || peer_marker.is_some_and(|fp| {
            body_guard.overlaps_strictly(fp) || ink.iter().flatten().any(|p| fp.overlaps(*p))
        })
    {
        return Ok(None);
    }
    if let Some((label_at, size)) = route.label_center.zip(wire.spec.label) {
        let label = Bounds::centered(label_at, size);
        if label.overlaps(Bounds::between(old.at, near))
            || swept.is_some_and(|arm| label.overlaps(arm))
            || body_guard.overlaps_strictly(label)
            || ink.iter().flatten().any(|p| label.overlaps(*p))
        {
            return Ok(None);
        }
    }
    let retained = if end == 0 {
        &route.points[far..]
    } else {
        &route.points[..=far]
    };
    for (i, pair) in retained.windows(2).enumerate() {
        work.visit(1)?;
        let [a, b] = [point(pair[0]), point(pair[1])];
        let leg = Bounds::between(a, b);
        let adjacent = if end == 0 {
            i == 0
        } else {
            i + 2 == retained.len()
        };
        let crosses_second = if adjacent {
            doubles_back(new_near, elbow_pt, if end == 0 { b } else { a })
        } else {
            second.overlaps(leg)
        };
        if first.overlaps(leg)
            || crosses_second
            || near_marker.is_some_and(|fp| fp.overlaps(leg))
            || body_guard.overlaps_strictly(leg)
        {
            return Ok(None);
        }
    }
    let half_width = wire.spec.shaft_width * 0.5;
    let ink = [
        Some((
            first,
            Paint::segment(contact.at, new_near, [None; 2], half_width),
        )),
        added.map(|arm| (arm, Paint::segment(near, new_near, [None; 2], half_width))),
        near_marker.map(|fp| (fp, Paint::Box)),
    ];
    for &fp in ink.iter().flatten() {
        if !scene.strict_footprint_clear(
            fp,
            peer_slot.as_slice(),
            |o| o == Owner::Wire(edge) || o == Owner::Body(slot),
            work,
        )? {
            return Ok(None);
        }
    }
    Ok(Some(AlignTail {
        edge,
        end,
        contact,
        elbow: moved_elbow,
        ink,
    }))
}

/// Align simple same-lane forward links when cross-lane handoff relocation leaves a node
/// offset from its direct successor's centerline.
pub(super) fn align(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &mut [Rect],
    (lanes, shells, frames): (&Lanes<'_>, &[Shell], FrameView<'_>),
    (wires, topology): (&mut [Wire], &super::scene::WireTopology),
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let axes = lanes.axes;
    let mut cands = Vec::new();
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if w.spec.weight <= 1.0 {
            continue;
        }
        let Some(slots) = items(w, graph) else {
            continue;
        };
        let route = w.route.as_ref().expect("resolved lane route");
        let [a, b] = slots.map(|s| cross(axes.start, nodes[s].center()));
        if lanes.owners[slots[0]] == lanes.owners[slots[1]]
            && !route.shared_bus
            && !route.reversed_for_ranking
            && route.ports == (axes.finish, axes.start)
            && (a - b).abs() > 1e-6
        {
            push(&mut cands, (id, slots))?;
        }
    }
    if cands.is_empty() {
        return Ok(());
    }
    work.charge(nodes.len())?;
    let mut incident = filled::<[Option<(usize, usize)>; 3]>(nodes.len(), [None; 3])?;
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        for (end, node) in w.ends.map(End::node).into_iter().enumerate() {
            if let Some(n) = node
                && let Some(entry) = incident[n.0 as usize].iter_mut().find(|e| e.is_none())
            {
                *entry = Some((id, end));
            }
        }
    }
    cands.retain(|&(id, slots)| {
        let wire = &wires[id];
        [0, 1].into_iter().any(|moved| {
            let slot = slots[moved];
            incident[slot][2].is_none()
                && graph.nodes[slot].position_hint.is_none()
                && named(wire.ends[moved].port()).is_none()
        })
    });
    if cands.is_empty() {
        return Ok(());
    }
    let scene = LaneScene::build(
        ctx,
        graph,
        nodes,
        lanes,
        frames,
        (wires, &[], topology),
        work,
    )?;
    let mut plans = reserved::<Alignment>(cands.len())?;
    let mut conflicts = AlignmentConflictBuilder::default();
    for (id, slots) in cands {
        work.visit(1)?;
        let wire = &wires[id];
        let contacts = [travel(wire, 0), travel(wire, 1)];
        let positions = slots.map(|s| cross(axes.start, nodes[s].center()));
        let lane = lanes.owners[slots[0]];
        let shell_rect = lanes.rects[lane].0;
        let sh_pad = shells[lane].padding;
        let lane_bounds = Bounds {
            x: [
                shell_rect.x + sh_pad[Side::Left as usize],
                shell_rect.x + shell_rect.width - sh_pad[Side::Right as usize],
            ],
            y: [
                shell_rect.y + sh_pad[Side::Top as usize],
                shell_rect.y + shell_rect.height - sh_pad[Side::Bottom as usize],
            ],
        };
        let mut chosen = None;
        for moved in [0, 1] {
            let slot = slots[moved];
            let peer = 1 - moved;
            let node = &graph.nodes[slot];
            if incident[slot][2].is_some()
                || node.position_hint.is_some()
                || named(wire.ends[moved].port()).is_some()
            {
                continue;
            }
            let delta = axes.physical(positions[peer] - positions[moved], 0.0);
            let mut rects = slots.map(|s| nodes[s]);
            rects[moved].x += delta.x;
            rects[moved].y += delta.y;
            let rect = rects[moved];
            let body = Bounds::of(rect);
            let cross_ok = if axes.start.axis() == Axis::Vertical {
                body.x[0] >= lane_bounds.x[0] - 1e-6 && body.x[1] <= lane_bounds.x[1] + 1e-6
            } else {
                body.y[0] >= lane_bounds.y[0] - 1e-6 && body.y[1] <= lane_bounds.y[1] + 1e-6
            };
            if !body.finite() || !cross_ok {
                continue;
            }
            let side = contacts[moved].side;
            let dock = cross(axes.start, contacts[peer].at);
            let ([lo, hi], anchor) = if side.axis() == Axis::Horizontal {
                (
                    body.y,
                    node.anchor_y.map_or(rect.center().y, |y| rect.y + y),
                )
            } else {
                (body.x, rect.center().x)
            };
            let span = across(side, node.size);
            let corner = if node.port_span.is_none() {
                scene.spacing.corner_clearance.min(span / 2.0)
            } else {
                0.0
            };
            let half = node.port_span.unwrap_or(span - 2.0 * corner).min(span) / 2.0;
            let other = incident[slot].iter().flatten().find(|&&(eid, _)| eid != id);
            if !((lo + corner).max(anchor - half)..=(hi - corner).min(anchor + half))
                .contains(&dock)
                || !scene.body_clear(body, slot, id, other.map(|&(cid, _)| cid), work)?
            {
                continue;
            }
            let mut adjusted = contacts;
            adjusted[moved].at = face(rect, side, dock);
            let Some(straight) =
                scene.propose(id, wire, (slots, rects), (adjusted, &[]), None, work)?
            else {
                continue;
            };
            if straight.crossings != 0 {
                continue;
            }
            let tail = if let Some(&(cid, cend)) = other {
                let Some(t) =
                    move_tail(&scene, (cid, cend), &wires[cid], (slot, rect, delta), work)?
                else {
                    continue;
                };
                if straight.footprints().any(|b| {
                    t.ink
                        .iter()
                        .flatten()
                        .any(|&p| !strict_separation(b, p, scene.spacing.edge))
                }) {
                    continue;
                }
                Some(t)
            } else {
                None
            };
            chosen = Some(Alignment {
                slots,
                moved,
                rect,
                straight,
                tail,
            });
            break;
        }
        if let Some(plan) = chosen {
            let tail_boxes = plan.tail.as_ref().map_or(&[][..], |t| &t.ink[..]);
            conflicts.record_plan(plans.len(), plan.rect, &plan.straight, tail_boxes)?;
            plans.push(plan);
        }
    }
    if plans.is_empty() {
        return Ok(());
    }
    let conflict_index = conflicts.build(work)?;
    work.charge(plans.len() + nodes.len() + wires.len())?;
    let mut accepted = filled(plans.len(), false)?;
    let mut claimed_nodes = filled(nodes.len(), false)?;
    let mut claimed_edges = filled(wires.len(), false)?;
    let mut applied = Vec::new();
    for (idx, plan) in plans.into_iter().enumerate() {
        work.visit(1)?;
        let tail_edge = plan.tail.as_ref().map(|t| t.edge);
        if plan.slots.iter().any(|&s| claimed_nodes[s])
            || claimed_edges[plan.straight.id]
            || tail_edge.is_some_and(|e| claimed_edges[e])
        {
            continue;
        }
        let tail_boxes = plan.tail.as_ref().map_or(&[][..], |t| &t.ink[..]);
        if conflict_index.plan_clear(
            plan.rect,
            &plan.straight,
            tail_boxes,
            scene.spacing,
            &accepted,
            work,
        )? {
            accepted[idx] = true;
            for s in plan.slots {
                claimed_nodes[s] = true;
            }
            claimed_edges[plan.straight.id] = true;
            if let Some(e) = tail_edge {
                claimed_edges[e] = true;
            }
            push(&mut applied, plan)?;
        }
    }
    for plan in applied {
        work.visit(1)?;
        nodes[plan.slots[plan.moved]] = plan.rect;
        let sid = plan.straight.id;
        plan.straight.apply(&mut wires[sid]);
        if let Some(tail) = plan.tail {
            let wire = &mut wires[tail.edge];
            wire.contacts[tail.end] = Some(tail.contact);
            let route = wire.route.as_mut().expect("resolved lane route");
            if let Some((idx, pt)) = tail.elbow {
                route.points[idx].x = pt.x;
                route.points[idx].y = pt.y;
            }
            routes::snap(route, tail.end, tail.contact);
            route.corridor_clearance = 0.0;
        }
    }
    Ok(())
}
