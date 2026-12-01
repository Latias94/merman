//! Swimlane margin planning, cross-lane handoff routing, and same-lane alignment orchestrator.

use super::apron::{ApronState, route_apron};
use super::scene::{
    AlignmentConflictBuilder, Handoffs, LaneScene, OuterRail, Owner, Proposal, doubles_back,
    fits_runway, inflate, marker_fp,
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
    pub(super) feedback: &'a LaneReservations,
}

pub(super) struct LaneReservations {
    rails: Vec<[Option<(Side, f64)>; 2]>,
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
        && !graph.nodes[a].group_proxy
        && !graph.nodes[b].group_proxy
        && wire.spec.start_label.is_none()
        && wire.spec.end_label.is_none())
    .then_some([a, b])
}

/// Reserve side-rail padding ONLY for same-lane feedback edges on the single side chosen.
/// Non-adjacent handoffs (`|lane - peer| > 1`) NEVER inflate bilateral lane padding here.
pub(super) fn reserve_feedback(
    placement: LanePlacement<'_>,
    graph: &Graph,
    (wires, deferred, owners): (&[Wire], &[bool], &[usize]),
    shells: &mut [Shell],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<(LaneReservations, bool)> {
    let axes = Axes::new(graph.direction);
    work.charge(wires.len() + shells.len())?;
    let mut feedback = filled(wires.len(), [None; 2])?;
    let pitch = options
        .spacing
        .port_pitch
        .max(options.spacing.edge)
        .max(1.0);
    let mut next_rail = filled(shells.len(), [pitch * 0.5; 2])?;
    let (mut alts, mut widened, mut occ) = (Vec::new(), false, 0);
    let mut reversed = placement.reversed_edges().peekable();
    for (id, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        if !wire.flat() || deferred.get(id).copied().unwrap_or(false) {
            continue;
        }
        let is_rev = reversed.next_if_eq(&occ).is_some();
        occ += 1;
        let Some(slots @ [a, b]) = items(wire, graph) else {
            continue;
        };
        let [lane, peer] = slots.map(|s| owners[s]);
        if lane != peer || !is_rev {
            continue;
        }
        let [s, e] = wire.spec.marker_runways();
        let stem = runway(s.max(e), &options.spacing)?;
        let near = usize::from(placement.nearer_after(lane, [a, b]));
        let mut sides = [near, 1 - near].into_iter().filter(|&i| {
            wire.ends
                .iter()
                .all(|end| named(end.port()).is_none_or(|h| h == axes.cross[i]))
        });
        let Some(i) = sides.next() else { continue };
        let side = axes.cross[i];
        let at = &mut next_rail[lane][i];
        feedback[id][0] = Some((side, *at));
        let req = finite(*at + stem + pitch * 0.5)?;
        widened |= shells[lane].padding[side as usize] < req;
        shells[lane].reserve(side, req);
        *at = finite(*at + pitch)?;
        if let Some(alt) = sides.next() {
            push(&mut alts, (id, lane, alt, stem))?;
        }
    }
    for (id, lane, i, stem) in alts {
        work.visit(1)?;
        let at = &mut next_rail[lane][i];
        let side = axes.cross[i];
        if finite(*at + stem + pitch * 0.5)? <= shells[lane].padding[side as usize] {
            feedback[id][1] = Some((side, *at));
            *at = finite(*at + pitch)?;
        }
    }
    Ok((LaneReservations { rails: feedback }, widened))
}

fn route_handoff(
    scene: &LaneScene<'_>,
    id: usize,
    wire: &Wire,
    slots: [usize; 2],
    (lanes, allow_outer): (&Lanes<'_>, bool),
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
        if let Some(cand) = scene.propose(
            id,
            wire,
            (slots, slots.map(|s| scene.nodes[s])),
            ([source, target], &[turn]),
            None,
            work,
        )? {
            if cand.crossings == 0 {
                return Ok(Some(cand));
            }
            if best.as_ref().is_none_or(|o| cand.crossings < o.crossings) {
                best = Some(cand);
            }
        }
    }
    if best.is_some() {
        return Ok(best);
    }
    if let Some(b) = route_bypass(scene, id, wire, slots, (lanes, false), work)? {
        return Ok(Some(b));
    }
    if allow_outer {
        return route_bypass(scene, id, wire, slots, (lanes, true), work);
    }
    Ok(None)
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
    let mut best: Option<((usize, usize), Proposal)> = None;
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
            let shared = scene.shared_contacts(id, slots, contacts, work)?;
            let score = (shared.saturating_add(cand.crossings), cand.crossings);
            if best.as_ref().is_none_or(|(os, op)| {
                score
                    .cmp(os)
                    .then_with(|| cand.length().total_cmp(&op.length()))
                    .is_lt()
            }) {
                best = Some((score, cand));
            }
        }
    }
    Ok(best.map(|(_, c)| c))
}

fn route_feedback(
    scene: &LaneScene<'_>,
    id: usize,
    wire: &Wire,
    slots: [usize; 2],
    lanes: &Lanes<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Proposal>> {
    let axes = lanes.axes;
    let shell = lanes.rects[lanes.owners[slots[0]]].0;
    for (side, inset) in lanes.feedback.rails[id].into_iter().flatten() {
        let [Some(source), Some(target)] = [
            scene.contact(wire, 0, slots[0], side),
            scene.contact(wire, 1, slots[1], side),
        ] else {
            continue;
        };
        let border = cross(axes.start, face(shell, side, 0.0));
        let track = border + if side == axes.cross[0] { inset } else { -inset };
        let corners = [source, target].map(|c| axes.physical(track, axes.along(c.at)));
        if let Some(cand) = scene.propose(
            id,
            wire,
            (slots, slots.map(|s| scene.nodes[s])),
            ([source, target], &corners),
            None,
            work,
        )? {
            return Ok(Some(cand));
        }
    }
    Ok(None)
}

/// Reroutes cross-lane edges (non-adjacent aprons first, then adjacent handoffs and reserved
/// same-lane feedback loops) against a single authoritative [`LaneScene`].
pub(super) fn improve(
    ctx: &Pass<'_>,
    graph: &Graph,
    nodes: &[Rect],
    lanes: &mut Lanes<'_>,
    frames: &[Option<Rc<Frame>>],
    (wires, deferred, current_margins, allow_outer, can_retry): (
        &mut [Wire],
        &[bool],
        &[[f64; 2]],
        bool,
        bool,
    ),
    work: &mut Work<'_>,
) -> LayoutResult<Handoffs> {
    let mut used_margins = filled(lanes.rects.len(), [0.0_f64; 2])?;
    let mut cands = Vec::new();
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if let Some(slots) = items(w, graph) {
            let [a, b] = slots.map(|s| lanes.owners[s]);
            if a != b || lanes.feedback.rails[id][0].is_some() {
                push(&mut cands, (id, slots, a == b))?;
            }
        }
    }
    if cands.is_empty() {
        return Ok(Handoffs {
            accepted: Vec::new(),
            used_margins,
            outside: [None; 2],
        });
    }
    if !deferred.is_empty() {
        work.charge_sort(cands.len())?;
        cands.sort_unstable_by_key(|&(id, _, _)| (!deferred[id], id));
    }

    let mut scene = LaneScene::build(ctx, graph, nodes, lanes, frames, (wires, deferred), work)?;

    // Phase 1: route and commit non-adjacent end-wall aprons incrementally while recording any
    // required lateral lane margins for convergence.
    let mut apron_tracks = [None; 2];
    let mut side_used = filled(lanes.rects.len(), [0usize; 2])?;
    for &(id, slots, _) in &cands {
        let [from, to] = slots.map(|s| lanes.owners[s]);
        if from.abs_diff(to) > 1
            && let Some(prop) = route_apron(
                &scene,
                (id, &wires[id]),
                slots,
                (lanes, ctx.options),
                &mut apron_tracks,
                ApronState {
                    needed: &mut used_margins,
                    current: current_margins,
                    side_used: &side_used,
                    can_retry,
                },
                work,
            )?
        {
            for (lane, side_i, req) in prop.side_margins.into_iter().flatten() {
                used_margins[lane][side_i] = used_margins[lane][side_i].max(req);
                side_used[lane][side_i] += 1;
            }
            let _ = scene.replace_wire(id, prop.footprints(), work)?;
            prop.apply(&mut wires[id]);
        }
    }

    // Phase 2: propose same-lane feedback and adjacent cross-lane handoffs against the post-apron
    // scene.
    let mut proposals = reserved(cands.len())?;
    for (id, slots, is_feedback) in cands {
        work.visit(1)?;
        if scene.is_wire_live(id) {
            continue;
        }
        let [from, to] = slots.map(|s| lanes.owners[s]);
        let prop = if is_feedback {
            route_feedback(&scene, id, &wires[id], slots, lanes, work)?
        } else if from.abs_diff(to) == 1 {
            route_handoff(&scene, id, &wires[id], slots, (lanes, allow_outer), work)?
        } else {
            None
        };
        if let Some(prop) = prop {
            proposals.push(prop);
        }
    }

    // Phase 3: greedily commit mutually clear proposals into `LaneScene` and validate any
    // shifted outer-rail lane titles against the unified scene.
    let phase_b_mark = scene.live_mark();
    let (mut outside, mut outer_titles) = ([None; 2], [None; 2]);
    'proposals: for prop in proposals {
        for fp in prop.footprints() {
            if !scene.live_clearance_since(phase_b_mark, fp, prop.id, work)? {
                continue 'proposals;
            }
        }
        let id = prop.id;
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
            for (ink, _) in prop.footprints() {
                work.visit(1)?;
                if titles.iter().flatten().any(|t| ink.overlaps(*t)) {
                    continue 'proposals;
                }
            }
        }
        let _ = scene.replace_wire(id, prop.footprints(), work)?;
        if let Some(rail) = wider {
            outside[rail.side] = Some(rail.boundary);
            outer_titles = titles;
        }
        if let Some((lane, center)) = placement {
            lanes.rects[lane].1 = Some(center);
        }
        prop.apply(&mut wires[id]);
    }

    let accepted = scene.accepted_wires(work)?;
    Ok(Handoffs {
        accepted,
        used_margins,
        outside,
    })
}

struct AlignTail {
    edge: usize,
    end: usize,
    contact: Contact,
    elbow: Option<(usize, Point)>,
    ink: [Option<Bounds>; 3],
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
    for &fp in ink.iter().flatten() {
        if !scene.strict_clear(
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
    (lanes, shells, frames): (&Lanes<'_>, &[Shell], &[Option<Rc<Frame>>]),
    wires: &mut [Wire],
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
    let scene = LaneScene::build(ctx, graph, nodes, lanes, frames, (wires, &[]), work)?;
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
                if straight
                    .footprints()
                    .any(|(b, _)| t.ink.iter().flatten().any(|&p| b.overlaps(p)))
                {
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
