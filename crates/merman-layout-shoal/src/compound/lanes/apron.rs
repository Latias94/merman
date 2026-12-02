//! Declarative end-wall apron routing and lateral margin planning for cross-lane edges.

use super::route::{Lanes, clears_closed_lanes, runway};
use super::scene::{LaneScene, Proposal, build_knots, fits_runway};
use super::*;
use crate::Spacing;
use crate::geom::Bounds;

/// Which end wall of the swimlane bank (`axes.start` or `axes.finish`) hosts the cross-lane rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ApronWall {
    Start,
    Finish,
}

impl ApronWall {
    pub(super) const ALL: [Self; 2] = [Self::Start, Self::Finish];

    pub(super) const fn index(self) -> usize {
        match self {
            Self::Start => 0,
            Self::Finish => 1,
        }
    }

    pub(super) const fn opposite(self) -> Self {
        match self {
            Self::Start => Self::Finish,
            Self::Finish => Self::Start,
        }
    }

    pub(super) const fn side(self, axes: Axes) -> Side {
        match self {
            Self::Start => axes.start,
            Self::Finish => axes.finish,
        }
    }
}

/// Which face of a terminal node an apron gate exits through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GateSide {
    /// Exits directly from the face aligned with the chosen end-wall apron.
    EndWall,
    /// Exits laterally toward the lane's `axes.cross[0]` wall.
    LaneBefore,
    /// Exits laterally toward the lane's `axes.cross[1]` wall.
    LaneAfter,
}

impl GateSide {
    pub(super) const fn resolve_side(self, axes: Axes, apron_side: Side) -> Side {
        match self {
            Self::EndWall => apron_side,
            Self::LaneBefore => axes.cross[0],
            Self::LaneAfter => axes.cross[1],
        }
    }

    pub(super) const fn cross_index(self) -> Option<usize> {
        match self {
            Self::EndWall => None,
            Self::LaneBefore => Some(0),
            Self::LaneAfter => Some(1),
        }
    }

    pub(super) const fn is_lateral(self) -> bool {
        self.cross_index().is_some()
    }
}

/// How an apron gate leaves its terminal face and which lateral side-rail track it occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GateKind {
    /// Unshifted center exit from the end-wall face (gated by static `direct_clear`).
    DirectEndCenter,
    /// Shifted exit along the end-wall face by up to `spacing.port_pitch`.
    EndWallShifted,
    /// Maximum-offset exit along the end-wall face (`span * 0.5`, only when wider than `port_pitch`).
    EndWallMaxShift,
    /// Center lateral exit onto the outer side-rail track (`0.5 * spacing` inset).
    LateralOuterCenter,
    /// Flow-shifted lateral exit onto the outer side-rail track (`0.5 * spacing` inset).
    LateralOuterShifted,
    /// Center lateral exit onto the inner side-rail track (`1.02 * spacing` inset).
    LateralInnerCenter,
    /// Flow-shifted lateral exit onto the inner side-rail track (`1.02 * spacing` inset).
    LateralInnerShifted,
}

/// Search pass in which a gate descriptor becomes active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GatePass {
    /// Cheap initial pass: center-anchored direct and outer-track exits.
    Base,
    /// Expanded retry pass: shifted ports and inner side-rail tracks.
    Retry,
}

/// Declarative descriptor for a single apron exit gate.
///
/// [`APRON_GATES`] is stored directly in pair-evaluation priority order so routing never relies
/// on raw gate indices or ad-hoc remapping tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ApronGate {
    pub(super) side: GateSide,
    pub(super) kind: GateKind,
    pub(super) pass: GatePass,
}

impl ApronGate {
    pub(super) const fn is_base(self) -> bool {
        matches!(self.pass, GatePass::Base)
    }

    pub(super) const fn is_direct_center(self) -> bool {
        matches!(self.kind, GateKind::DirectEndCenter)
    }

    pub(super) const fn is_lateral(self) -> bool {
        self.side.is_lateral()
    }

    pub(super) const fn uses_inner_track(self) -> bool {
        matches!(
            self.kind,
            GateKind::LateralInnerCenter | GateKind::LateralInnerShifted
        )
    }

    pub(super) const fn is_shifted(self) -> bool {
        matches!(
            self.kind,
            GateKind::EndWallShifted
                | GateKind::EndWallMaxShift
                | GateKind::LateralOuterShifted
                | GateKind::LateralInnerShifted
        )
    }

    pub(super) const fn is_max_end_shift(self) -> bool {
        matches!(self.kind, GateKind::EndWallMaxShift)
    }

    pub(super) const fn lateral_inset_factor(self) -> Option<f64> {
        match self.kind {
            GateKind::LateralOuterCenter | GateKind::LateralOuterShifted => Some(0.5),
            GateKind::LateralInnerCenter | GateKind::LateralInnerShifted => Some(1.02),
            GateKind::DirectEndCenter | GateKind::EndWallShifted | GateKind::EndWallMaxShift => {
                None
            }
        }
    }
}

/// All 11 apron gate descriptors ordered directly by pair-evaluation priority:
/// end-wall exits first (0 lateral margin), then outer side-rail tracks, then inner tracks.
pub(super) const APRON_GATES: [ApronGate; 11] = [
    ApronGate {
        side: GateSide::EndWall,
        kind: GateKind::DirectEndCenter,
        pass: GatePass::Base,
    },
    ApronGate {
        side: GateSide::EndWall,
        kind: GateKind::EndWallShifted,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::EndWall,
        kind: GateKind::EndWallMaxShift,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::LaneBefore,
        kind: GateKind::LateralOuterCenter,
        pass: GatePass::Base,
    },
    ApronGate {
        side: GateSide::LaneAfter,
        kind: GateKind::LateralOuterCenter,
        pass: GatePass::Base,
    },
    ApronGate {
        side: GateSide::LaneBefore,
        kind: GateKind::LateralOuterShifted,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::LaneAfter,
        kind: GateKind::LateralOuterShifted,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::LaneBefore,
        kind: GateKind::LateralInnerCenter,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::LaneAfter,
        kind: GateKind::LateralInnerCenter,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::LaneBefore,
        kind: GateKind::LateralInnerShifted,
        pass: GatePass::Retry,
    },
    ApronGate {
        side: GateSide::LaneAfter,
        kind: GateKind::LateralInnerShifted,
        pass: GatePass::Retry,
    },
];

/// Lexicographic preference key for apron route candidates (smaller is better).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ApronScore {
    excessive_detour: bool,
    lateral_sides: usize,
    inner_tracks: usize,
    crossings: usize,
}

impl ApronScore {
    const fn is_ideal_direct(self) -> bool {
        !self.excessive_detour && self.lateral_sides == 0
    }

    const fn blocks_gate(self, gate: ApronGate) -> bool {
        gate.is_lateral()
            && !self.excessive_detour
            && (self.lateral_sides == 0
                || (gate.uses_inner_track() && self.lateral_sides <= 1 && self.inner_tracks == 0))
    }
}

/// Lateral apron margin planning state passed into [`route_apron`].
pub(super) struct ApronState<'a> {
    pub(super) needed: &'a mut [[f64; 2]],
    pub(super) current: &'a [[f64; 2]],
    pub(super) side_used: &'a [[usize; 2]],
    pub(super) can_retry: bool,
    pub(super) foreign: &'a [usize],
}

#[derive(Clone, Copy)]
struct GateGeometry {
    gate: ApronGate,
    contact: Contact,
    rail_pt: Point,
    elbow: Option<Point>,
    side_req: Option<(usize, usize, f64)>,
}

#[derive(Clone, Copy)]
struct ValidatedGate {
    gate: ApronGate,
    contact: Contact,
    rail_pt: Point,
    elbow: Option<Point>,
    side_req: Option<(usize, usize, f64)>,
    marker_fp: Option<Bounds>,
    crossings: usize,
    length: f64,
}

struct BestApron {
    score: ApronScore,
    proposal: Proposal,
    tracks: ApronTracks,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ApronTracks {
    ends: [Option<f64>; 2],
    sides: [Option<f64>; 2],
}

#[derive(Clone, Copy)]
enum Connection {
    SameWall(ApronWall),
    Perimeter {
        exit: ApronWall,
        side: usize,
        across: f64,
    },
}

pub(super) fn apron_padding(lead: f64, inset: f64, spacing: &Spacing) -> LayoutResult<f64> {
    // Rail sits `inset` from the lane wall and must clear both the terminal marker runway
    // and non-terminal sibling bodies' `spacing.edge` guard zone; `flat::lanes` already
    // reserves `spacing.node * 0.5`.
    let clear = runway(lead, spacing)?.max(spacing.edge);
    let needed = finite(clear + inset + 0.5)?;
    Ok((needed - spacing.node * 0.5).max(0.0))
}

fn wall_sign(side: Side) -> f64 {
    if matches!(side, Side::Top | Side::Left) {
        -1.0
    } else {
        1.0
    }
}

fn build_gate_geometry(
    scene: &LaneScene<'_>,
    gate: ApronGate,
    wire: &Wire,
    end: usize,
    slots: [usize; 2],
    (lanes, options): (&Lanes<'_>, &Options),
    (apron_side, rail, spacing, runway_len): (Side, f64, f64, f64),
) -> Option<GateGeometry> {
    let axes = lanes.axes;
    let slot = slots[end];
    let owner = lanes.owners[slot];
    let peer_owner = lanes.owners[slots[1 - end]];
    let face_side = gate.side.resolve_side(axes, apron_side);
    let mut contact = scene.contact(wire, end, slot, face_side)?;
    if gate.is_shifted() {
        let marker = [wire.spec.start_marker, wire.spec.end_marker][end];
        let (rect, span) = movable_span(
            wire.ends[end],
            face_side,
            marker,
            scene.nodes,
            &lanes.rects,
            scene.graph,
            options,
        )?;
        if span <= 0.0 {
            return None;
        }
        let dir = if !gate.is_lateral() {
            if owner < peer_owner { 1.0 } else { -1.0 }
        } else {
            wall_sign(apron_side)
        };
        if gate.is_max_end_shift() && span * 0.5 <= scene.spacing.port_pitch {
            return None;
        }
        let step = if gate.is_max_end_shift() {
            span * 0.5
        } else {
            (span * 0.5).min(scene.spacing.port_pitch)
        };
        let at = cross(face_side, rect.center()) + dir * step;
        contact.at = face(rect, face_side, at);
    }
    let (across_at, elbow, side_req) = match gate.side.cross_index() {
        None => (cross(axes.start, contact.at), None, None),
        Some(side_idx) => {
            let shell = lanes.rects[owner].0;
            let wall_across = cross(axes.start, face(shell, face_side, 0.0));
            let inset_factor = gate
                .lateral_inset_factor()
                .expect("lateral gate carries an inset factor");
            let inset = spacing * inset_factor;
            let at = wall_across + if side_idx == 0 { inset } else { -inset };
            let req = apron_padding(runway_len, inset, scene.spacing).ok()?;
            (
                at,
                Some(axes.physical(at, axes.along(contact.at))),
                Some((owner, side_idx, req)),
            )
        }
    };
    let rail_pt = axes.physical(across_at, rail);
    Some(GateGeometry {
        gate,
        contact,
        rail_pt,
        elbow,
        side_req,
    })
}

fn validate_gate(
    scene: &LaneScene<'_>,
    id: usize,
    end: usize,
    wire: &Wire,
    (slots, rects): ([usize; 2], [Rect; 2]),
    geom: GateGeometry,
    work: &mut Work<'_>,
) -> LayoutResult<Option<ValidatedGate>> {
    let GateGeometry {
        gate,
        contact,
        rail_pt,
        elbow,
        side_req,
    } = geom;
    let slot = slots[end];
    let req = runway(wire.spec.marker_runways()[end], scene.spacing)?;
    let next = elbow.unwrap_or(rail_pt);
    if !fits_runway(contact, next, req) {
        return Ok(None);
    }
    let metric = [wire.spec.start_marker, wire.spec.end_marker][end];
    let Some(marker_fp) =
        scene.marker_clearance((id, end), contact, metric, slots, rects[end], work)?
    else {
        return Ok(None);
    };
    let mut crossings = 0usize;
    let mut length = 0.0;
    let mut check_leg = |a: Point, b: Point, ends: [Option<usize>; 2]| -> LayoutResult<bool> {
        let Some(c) = scene.segment_clearance(a, b, id, slots, ends, work)? else {
            return Ok(false);
        };
        crossings = crossings.saturating_add(c);
        length += (b.x - a.x).abs() + (b.y - a.y).abs();
        Ok(true)
    };
    if end == 0 {
        if let Some(f) = elbow {
            if !check_leg(contact.at, f, [Some(slot), None])?
                || !check_leg(f, rail_pt, [None, None])?
            {
                return Ok(None);
            }
        } else if !check_leg(contact.at, rail_pt, [Some(slot), None])? {
            return Ok(None);
        }
    } else if let Some(l) = elbow {
        if !check_leg(rail_pt, l, [None, None])? || !check_leg(l, contact.at, [None, Some(slot)])? {
            return Ok(None);
        }
    } else if !check_leg(rail_pt, contact.at, [None, Some(slot)])? {
        return Ok(None);
    }
    Ok(Some(ValidatedGate {
        gate,
        contact,
        rail_pt,
        elbow,
        side_req,
        marker_fp,
        crossings,
        length,
    }))
}

fn preferred_lateral_side(
    wire: &Wire,
    end: usize,
    owner: usize,
    peer: usize,
    lane_count: usize,
    axes: Axes,
    side_used: &[[usize; 2]],
) -> Option<usize> {
    if let Some(hint) = named(wire.ends[end].port()) {
        return if hint == axes.cross[0] {
            Some(0)
        } else if hint == axes.cross[1] {
            Some(1)
        } else {
            None
        };
    }
    let base = if owner == 0 {
        0
    } else if owner + 1 == lane_count {
        1
    } else {
        usize::from(owner < peer)
    };
    let alt = 1 - base;
    Some(
        if side_used[owner][base] > 0 && side_used[owner][alt] == 0 {
            alt
        } else {
            base
        },
    )
}

/// Evaluates margin requests for a chosen apron end-wall when direct exits are blocked.
struct MarginPlanner<'a> {
    wire: &'a Wire,
    owners: [usize; 2],
    runways: [f64; 2],
    lane_count: usize,
    axes: Axes,
    spacing: &'a Spacing,
    edge_step: f64,
    direct_clear: [[bool; 2]; 2],
    current: &'a [[f64; 2]],
    side_used: &'a [[usize; 2]],
}

impl MarginPlanner<'_> {
    fn assess_wall(&self, wall: ApronWall, needed: &[[f64; 2]]) -> (bool, usize) {
        let (mut cost, mut maxed) = (0usize, true);
        for end in 0..2 {
            if self.direct_clear[wall.index()][end] {
                continue;
            }
            let (owner, peer) = (self.owners[end], self.owners[1 - end]);
            let Some(pref) = preferred_lateral_side(
                self.wire,
                end,
                owner,
                peer,
                self.lane_count,
                self.axes,
                self.side_used,
            ) else {
                return (true, usize::MAX);
            };
            let used = self.side_used[owner][pref];
            cost += 1 + used;
            let inset = self.edge_step * if used > 0 { 1.02 } else { 0.5 };
            let have = self
                .current
                .get(owner)
                .map_or(0.0, |m| m[pref])
                .max(needed[owner][pref]);
            if apron_padding(self.runways[end], inset, self.spacing).is_ok_and(|req| req > have) {
                maxed = false;
            }
        }
        (maxed, cost)
    }

    fn request_wall(&self, wall: ApronWall, needed: &mut [[f64; 2]]) -> LayoutResult<()> {
        for end in 0..2 {
            if self.direct_clear[wall.index()][end] {
                continue;
            }
            let (owner, peer) = (self.owners[end], self.owners[1 - end]);
            let Some(pref) = preferred_lateral_side(
                self.wire,
                end,
                owner,
                peer,
                self.lane_count,
                self.axes,
                self.side_used,
            ) else {
                continue;
            };
            let inset = self.edge_step
                * if self.side_used[owner][pref] > 0 {
                    1.02
                } else {
                    0.5
                };
            let req = apron_padding(self.runways[end], inset, self.spacing)?;
            needed[owner][pref] = needed[owner][pref].max(req);
        }
        Ok(())
    }
}

struct Search<'a, 'scene> {
    scene: &'a LaneScene<'scene>,
    wire: &'a Wire,
    id: usize,
    slots: [usize; 2],
    axes: Axes,
    guards: [f64; 2],
    half_rail_ink: f64,
    lateral_step: f64,
    foreign: &'a [usize],
    lanes: &'a Lanes<'a>,
}

fn try_pair(
    search: &Search<'_, '_>,
    connection: Connection,
    (sg, tg): (ValidatedGate, ValidatedGate),
    best: &mut Option<(f64, BestApron)>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let &Search {
        scene,
        wire,
        id,
        slots,
        axes,
        guards,
        half_rail_ink,
        foreign,
        lanes,
        ..
    } = search;
    let (a, b) = (sg.rail_pt, tg.rail_pt);
    let (end_walls, corners) = match connection {
        Connection::SameWall(wall) => ([wall, wall], None),
        Connection::Perimeter { exit, across, .. } => (
            [exit, exit.opposite()],
            Some([a, b].map(|p| axes.physical(across, axes.along(p)))),
        ),
    };
    let perimeter = [
        a,
        corners.map_or(b, |pts| pts[0]),
        corners.map_or(b, |pts| pts[1]),
        b,
    ];
    let rail_points = &perimeter[..if corners.is_some() { 4 } else { 2 }];
    if a == b {
        return Ok(());
    }
    work.visit(1)?;
    let lateral_sides = usize::from(sg.gate.is_lateral()) + usize::from(tg.gate.is_lateral());
    let inner_tracks =
        usize::from(sg.gate.uses_inner_track()) + usize::from(tg.gate.uses_inner_track());
    let rail_len: f64 = rail_points
        .windows(2)
        .map(|leg| (leg[1].x - leg[0].x).abs() + (leg[1].y - leg[0].y).abs())
        .sum();
    let total_len = sg.length + tg.length + rail_len;
    let manhattan =
        (sg.contact.at.x - tg.contact.at.x).abs() + (sg.contact.at.y - tg.contact.at.y).abs();
    let excessive_detour = total_len > manhattan * 3.0 && total_len - manhattan > 140.0;
    let min_score = ApronScore {
        excessive_detour,
        lateral_sides,
        inner_tracks,
        crossings: sg.crossings.saturating_add(tg.crossings),
    };
    if best.as_ref().is_some_and(|(prev_len, prev)| {
        min_score
            .cmp(&prev.score)
            .then_with(|| total_len.total_cmp(prev_len))
            .is_ge()
    }) {
        return Ok(());
    }
    let mut crossings = min_score.crossings;
    for leg in rail_points.windows(2) {
        let Some(c) = scene.segment_clearance(leg[0], leg[1], id, slots, [None, None], work)?
        else {
            return Ok(());
        };
        crossings = crossings.saturating_add(c);
    }
    let score = ApronScore {
        excessive_detour,
        lateral_sides,
        inner_tracks,
        crossings,
    };
    if best.as_ref().is_some_and(|(prev_len, prev)| {
        score
            .cmp(&prev.score)
            .then_with(|| total_len.total_cmp(prev_len))
            .is_ge()
    }) {
        return Ok(());
    }
    let mut raw = [tg.contact.at; 8];
    raw[0] = sg.contact.at;
    let mut count = 1;
    if let Some(f) = sg.elbow {
        raw[count] = f;
        count += 1;
    }
    raw[count..count + rail_points.len()].copy_from_slice(rail_points);
    count += rail_points.len();
    if let Some(l) = tg.elbow {
        raw[count] = l;
        count += 1;
    }
    raw[count] = tg.contact.at;
    let points = &raw[..count + 1];
    if !clears_closed_lanes(
        points.iter().copied(),
        foreign,
        &lanes.rects,
        wire.spec.shaft_width * 0.5,
        work,
    )? {
        return Ok(());
    }
    let mut ink = [sg.marker_fp, tg.marker_fp, None];
    let mut label = None;
    if let Some(sz) = wire.spec.label {
        let Some(at) =
            scene.place_label(id, sz, points, guards, Some(axes.cross[0].axis()), work)?
        else {
            return Ok(());
        };
        let lb = Bounds::centered(at, sz);
        if ink.iter().flatten().any(|&m| lb.overlaps(m)) {
            return Ok(());
        }
        ink[2] = Some(lb);
        label = Some(at);
    }
    let knots = build_knots(points, sg.contact.side.axis(), work)?;
    let proposal = Proposal {
        id,
        slots,
        contacts: [sg.contact, tg.contact],
        points: knots,
        label,
        ink,
        half_width: wire.spec.shaft_width * 0.5,
        crossings,
        outer: None,
        side_margins: [sg.side_req, tg.side_req],
    };
    let mut tracks = ApronTracks::default();
    for (end, (wall, at)) in end_walls.into_iter().zip([a, b]).enumerate() {
        if end == 1 && corners.is_none() {
            break;
        }
        let sign = wall_sign(wall.side(axes));
        let mut extent = sign * axes.along(at) + half_rail_ink;
        if !foreign.is_empty() {
            for bounds in ink.into_iter().flatten() {
                let along = if axes.start.axis() == Axis::Vertical {
                    bounds.y
                } else {
                    bounds.x
                };
                extent = extent.max(sign * along[usize::from(sign > 0.0)]);
            }
        }
        tracks.ends[wall.index()] = Some(finite(sign * extent)?);
    }
    if let Connection::Perimeter { side, across, .. } = connection {
        tracks.sides[side] = Some(across);
    }
    *best = Some((
        total_len,
        BestApron {
            score,
            proposal,
            tracks,
        },
    ));
    Ok(())
}

fn flexible_gates(
    search: &Search<'_, '_>,
    (lanes, options): (&Lanes<'_>, &Options),
    (end, apron_side, rail): (usize, Side, f64),
    work: &mut Work<'_>,
) -> LayoutResult<Vec<ValidatedGate>> {
    let &Search {
        scene,
        wire,
        id,
        slots,
        axes,
        guards,
        lateral_step: edge,
        ..
    } = search;
    let slot = slots[end];
    let rects = slots.map(|s| scene.nodes[s]);
    let lane = lanes.owners[slot];
    let shell = lanes.rects[lane].0;
    let marker = [wire.spec.start_marker, wire.spec.end_marker][end];
    let pitch = scene.spacing.port_pitch.max(edge);
    let mut result = Vec::new();
    for (side, kind) in [
        (GateSide::EndWall, GateKind::EndWallShifted),
        (GateSide::LaneBefore, GateKind::LateralOuterCenter),
        (GateSide::LaneAfter, GateKind::LateralOuterCenter),
    ] {
        work.visit(1)?;
        let gate = ApronGate {
            side,
            kind,
            pass: GatePass::Retry,
        };
        let face_side = side.resolve_side(axes, apron_side);
        let Some(base) = scene.contact(wire, end, slot, face_side) else {
            continue;
        };
        let at = cross(face_side, base.at);
        let rect = rects[end];
        let range = movable_span(
            wire.ends[end],
            face_side,
            marker,
            scene.nodes,
            &lanes.rects,
            scene.graph,
            options,
        )
        .map_or([at, at], |(_, span)| {
            let center = cross(face_side, rect.center());
            [center - span * 0.5, center + span * 0.5]
        });
        let mut accept =
            |contact, across, elbow, side_req, work: &mut Work<'_>| -> LayoutResult<()> {
                let geom = GateGeometry {
                    gate,
                    contact,
                    rail_pt: axes.physical(across, rail),
                    elbow,
                    side_req,
                };
                if let Some(valid) =
                    validate_gate(scene, id, end, wire, (slots, rects), geom, work)?
                {
                    push(&mut result, valid)?;
                }
                Ok(())
            };
        if let Some(index) = side.cross_index() {
            let sign = if index == 0 { 1.0 } else { -1.0 };
            let wall = cross(axes.start, face(shell, face_side, 0.0));
            let first = wall + sign * edge * 0.5;
            let last = cross(axes.start, base.at) - sign * guards[end];
            if sign * (last - first) <= 0.0 {
                continue;
            }
            for contact_at in [at.clamp(range[0], range[1]), range[0], range[1]]
                .into_iter()
                .enumerate()
                .filter_map(|(i, v)| (i == 0 || (range[0] != range[1] && v != at)).then_some(v))
            {
                work.visit(1)?;
                let contact = Contact {
                    at: face(rect, face_side, contact_at),
                    side: face_side,
                };
                let tracks = scene.free_shaft_tracks(
                    axes,
                    (
                        [first.min(last), first.max(last)],
                        [rail.min(contact_at), rail.max(contact_at)],
                    ),
                    id,
                    slots,
                    work,
                )?;
                for [lo, hi] in tracks {
                    // Stay near the sidewall when there is room and leave half an edge gap
                    // inside narrow slots, including clearance from the terminal bend.
                    let inset = ((hi - lo) * 0.5).min(pitch * 0.5);
                    let across = if sign > 0.0 { lo + inset } else { hi - inset };
                    let need = apron_padding(
                        wire.spec.marker_runways()[end],
                        (across - wall).abs(),
                        scene.spacing,
                    )?;
                    accept(
                        contact,
                        across,
                        Some(axes.physical(across, contact_at)),
                        Some((lane, index, need)),
                        work,
                    )?;
                }
            }
        } else {
            let depth = axes.along(base.at);
            let tracks = scene.free_shaft_tracks(
                axes,
                (range, [rail.min(depth), rail.max(depth)]),
                id,
                slots,
                work,
            )?;
            for [lo, hi] in tracks {
                // Midpoints clear both shoulders of the slot. Try the original dock if it
                // remains within the slot so aligned lanes can share their terminal contact.
                let mid = lo.midpoint(hi);
                for across in [
                    Some(mid),
                    (at != mid && (lo..=hi).contains(&at)).then_some(at),
                ]
                .into_iter()
                .flatten()
                {
                    let contact = Contact {
                        at: face(rect, face_side, across),
                        side: face_side,
                    };
                    accept(contact, across, None, None, work)?;
                }
            }
        }
    }
    Ok(result)
}

fn search_outer_tracks(
    search: &Search<'_, '_>,
    lanes: &Lanes<'_>,
    options: &Options,
    rails: [f64; 2],
    best: &mut Option<(f64, BestApron)>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    for wall in ApronWall::ALL {
        let side = wall.side(lanes.axes);
        let pitch = search.scene.spacing.port_pitch.max(search.lateral_step);
        for extra in [0.0, pitch] {
            let rail = finite(rails[wall.index()] + wall_sign(side) * extra)?;
            let source = flexible_gates(search, (lanes, options), (0, side, rail), work)?;
            if source.is_empty() {
                break;
            }
            let target = flexible_gates(search, (lanes, options), (1, side, rail), work)?;
            if target.is_empty() {
                break;
            }
            for &a in &source {
                for &b in &target {
                    try_pair(search, Connection::SameWall(wall), (a, b), best, work)?;
                }
            }
            // Extending a reachable rail by one full pitch clears ink on the first span.
            if best.is_some() {
                break;
            }
        }
    }
    Ok(())
}

fn search_perimeter(
    search: &Search<'_, '_>,
    lanes: &Lanes<'_>,
    options: &Options,
    rails: [f64; 2],
    tracks: ApronTracks,
    best: &mut Option<(f64, BestApron)>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let axes = lanes.axes;
    let spacing = search.scene.spacing;
    let pitch = spacing.port_pitch.max(search.lateral_step);
    let bank_sides = [lanes.rects[0].0, lanes.rects[lanes.rects.len() - 1].0];
    let sides = axes.cross.map(wall_sign);
    let outer_track = |side: usize| {
        let face = face(bank_sides[side], axes.cross[side], 0.0);
        let wall = cross(axes.start, face);
        let sign = sides[side];
        finite(
            sign * (sign * wall).max(tracks.sides[side].map_or(f64::NEG_INFINITY, |at| sign * at))
                + sign * pitch,
        )
    };
    let across = [outer_track(0)?, outer_track(1)?];
    for extra in [0.0, pitch] {
        for exit in ApronWall::ALL {
            let entry = exit.opposite();
            let [source_side, target_side] = [exit, entry].map(|wall| wall.side(axes));
            let source_rail = finite(rails[exit.index()] + wall_sign(source_side) * extra)?;
            let source = flexible_gates(
                search,
                (lanes, options),
                (0, source_side, source_rail),
                work,
            )?;
            if source.is_empty() {
                continue;
            }
            let target_rail = finite(rails[entry.index()] + wall_sign(target_side) * extra)?;
            let target = flexible_gates(
                search,
                (lanes, options),
                (1, target_side, target_rail),
                work,
            )?;
            for (side, &across) in across.iter().enumerate() {
                for &a in &source {
                    for &b in &target {
                        try_pair(
                            search,
                            Connection::Perimeter { exit, side, across },
                            (a, b),
                            best,
                            work,
                        )?;
                    }
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    Ok(())
}

/// Connects lanes via end-wall aprons (`axes.start`/`axes.finish`).
/// Prefers direct end-face exits (0 extra cross-axis width, 0 foreign-lane crossings).
pub(super) fn route_apron(
    scene: &LaneScene<'_>,
    (id, wire): (usize, &Wire),
    slots: [usize; 2],
    (lanes, options): (&Lanes<'_>, &Options),
    tracks: &mut ApronTracks,
    state: ApronState<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Proposal>> {
    let ApronState {
        needed: needed_margins,
        current: current_margins,
        side_used,
        can_retry,
        foreign,
    } = state;
    let required = !foreign.is_empty();
    let axes = lanes.axes;
    let rects = slots.map(|s| scene.nodes[s]);
    let shells = slots.map(|s| lanes.rects[lanes.owners[s]].0);
    let edge_gap = scene.spacing.edge.max(1.0);
    // Standard shafts already fit within the lane edge gap. A wider shaft needs
    // the additional half-width at each exterior rail and more inset on side tracks.
    let edge_step = if required {
        edge_gap.max(wire.spec.shaft_width)
    } else {
        edge_gap
    };
    let half_rail_ink = wire
        .spec
        .label
        .map_or(0.0, |sz| depth(axes.start, sz) * 0.5)
        .max((edge_step - edge_gap) * 0.5);
    let runways = wire.spec.marker_runways();
    let guards = [
        runway(runways[0], scene.spacing)?,
        runway(runways[1], scene.spacing)?,
    ];
    let lead = runway(runways[0].max(runways[1]), scene.spacing)?;
    let mut best: Option<(f64, BestApron)> = None;
    let mut direct_clear = [[false; 2]; 2];
    let mut rail_coords = [0.0; 2];
    let search = Search {
        scene,
        wire,
        id,
        slots,
        axes,
        guards,
        half_rail_ink,
        lateral_step: edge_step,
        foreign,
        lanes,
    };
    let mut cached_gates: [[[Option<ValidatedGate>; APRON_GATES.len()]; 2]; 2] =
        [[[None; APRON_GATES.len()]; 2]; 2];

    for (pass, wall) in [GatePass::Base, GatePass::Retry]
        .into_iter()
        .flat_map(|p| ApronWall::ALL.into_iter().map(move |w| (p, w)))
    {
        if pass == GatePass::Retry
            && wall == ApronWall::Start
            && best
                .as_ref()
                .is_some_and(|(_, b)| b.score.is_ideal_direct())
        {
            break;
        }
        let wall_idx = wall.index();
        let apron_side = wall.side(axes);
        let sign = wall_sign(apron_side);
        let wall_coord = axes.along(face(shells[0], apron_side, 0.0));
        let rail_pitch = edge_gap + half_rail_ink;
        let base = finite(wall_coord + sign * rail_pitch.max(lead + 1.0))?;
        let rail = match tracks.ends[wall_idx] {
            Some(prev) => {
                let shifted = finite(prev + sign * rail_pitch)?;
                if sign < 0.0 {
                    shifted.min(base)
                } else {
                    shifted.max(base)
                }
            }
            None => base,
        };
        rail_coords[wall_idx] = rail;

        if pass == GatePass::Base {
            for end in 0..2 {
                if let Some(c) = scene.contact(wire, end, slots[end], apron_side) {
                    let rail_pt = axes.physical(cross(axes.start, c.at), rail);
                    if scene.direct_clear(c.at, rail_pt, slots, work)? {
                        direct_clear[wall_idx][end] = true;
                    }
                }
            }
        }

        for end in 0..2 {
            for (gate_idx, &gate) in APRON_GATES.iter().enumerate() {
                if gate.pass != pass {
                    continue;
                }
                if gate.is_direct_center() && !direct_clear[wall_idx][end] {
                    continue;
                }
                if best
                    .as_ref()
                    .is_some_and(|(_, b)| b.score.blocks_gate(gate))
                {
                    continue;
                }
                let Some(geom) = build_gate_geometry(
                    scene,
                    gate,
                    wire,
                    end,
                    slots,
                    (lanes, options),
                    (apron_side, rail, edge_step, runways[end]),
                ) else {
                    continue;
                };
                cached_gates[wall_idx][end][gate_idx] =
                    validate_gate(scene, id, end, wire, (slots, rects), geom, work)?;
            }
        }

        for (si, &s_desc) in APRON_GATES.iter().enumerate() {
            if pass == GatePass::Base && !s_desc.is_base() {
                continue;
            }
            let Some(sg) = cached_gates[wall_idx][0][si] else {
                continue;
            };
            let sg_side = usize::from(sg.gate.is_lateral());
            let sg_inner = usize::from(sg.gate.uses_inner_track());
            let source_lb = ApronScore {
                excessive_detour: false,
                lateral_sides: sg_side,
                inner_tracks: sg_inner,
                crossings: sg.crossings,
            };
            if best
                .as_ref()
                .is_some_and(|(_, prev)| source_lb > prev.score)
            {
                continue;
            }
            for (ti, &t_desc) in APRON_GATES.iter().enumerate() {
                if pass == GatePass::Base && !t_desc.is_base() {
                    continue;
                }
                if pass == GatePass::Retry && s_desc.is_base() && t_desc.is_base() {
                    continue;
                }
                let Some(tg) = cached_gates[wall_idx][1][ti] else {
                    continue;
                };
                try_pair(
                    &search,
                    Connection::SameWall(wall),
                    (sg, tg),
                    &mut best,
                    work,
                )?;
            }
        }
    }

    if required && best.is_none() {
        search_outer_tracks(&search, lanes, options, rail_coords, &mut best, work)?;
        if best.is_none() {
            let fixed_walls = wire
                .ends
                .map(|end| named(end.port()).filter(|side| side.axis() == axes.start.axis()));
            let opposite_walls = matches!(fixed_walls, [Some(a), Some(b)] if a != b);
            if can_retry && !opposite_walls {
                // Try to keep both approaches inside the bank. A statically clear end
                // face can still need a side rail when routed ink blocks its approach.
                let pitch = scene.spacing.port_pitch.max(edge_step);
                let mut grow = false;
                for end in 0..2 {
                    let lane = lanes.owners[slots[end]];
                    for (index, side) in axes.cross.into_iter().enumerate() {
                        work.visit(1)?;
                        if named(wire.ends[end].port()).is_some_and(|hint| hint != side) {
                            continue;
                        }
                        let inset =
                            finite(edge_step * 0.5 + side_used[lane][index] as f64 * pitch)?;
                        let pad = apron_padding(runways[end], inset, scene.spacing)?;
                        let inner = apron_padding(runways[end], inset + pitch, scene.spacing)?;
                        let existing = current_margins[lane][index];
                        let need = if pad > existing { pad } else { inner };
                        grow |= need > existing;
                        needed_margins[lane][index] = needed_margins[lane][index].max(need);
                    }
                }
                if grow {
                    return Ok(None);
                }
            }
            search_perimeter(
                &search,
                lanes,
                options,
                rail_coords,
                *tracks,
                &mut best,
                work,
            )?;
        }
    }

    let planner = MarginPlanner {
        wire,
        owners: slots.map(|s| lanes.owners[s]),
        runways,
        lane_count: lanes.rects.len(),
        axes,
        spacing: scene.spacing,
        edge_step,
        direct_clear,
        current: current_margins,
        side_used,
    };

    if let Some((_, best)) = best {
        let wall = if best.tracks.ends[0].is_some() {
            ApronWall::Start
        } else {
            ApronWall::Finish
        };
        let other = wall.opposite();
        let best_wall = axes.along(face(shells[0], wall.side(axes), 0.0));
        let other_wall = axes.along(face(shells[0], other.side(axes), 0.0));
        let along_sum = |wall: f64| {
            (axes.along(rects[0].center()) - wall).abs()
                + (axes.along(rects[1].center()) - wall).abs()
        };
        if can_retry
            && !required
            && best.score.excessive_detour
            && along_sum(other_wall) < along_sum(best_wall)
            && !planner.assess_wall(other, needed_margins).0
        {
            planner.request_wall(other, needed_margins)?;
            return Ok(None);
        }
        for i in 0..2 {
            tracks.ends[i] = best.tracks.ends[i].or(tracks.ends[i]);
            tracks.sides[i] = best.tracks.sides[i].or(tracks.sides[i]);
        }
        return Ok(Some(best.proposal));
    }

    if can_retry && !required {
        let chosen_wall = if planner.assess_wall(ApronWall::Finish, needed_margins)
            < planner.assess_wall(ApronWall::Start, needed_margins)
        {
            ApronWall::Finish
        } else {
            ApronWall::Start
        };
        planner.request_wall(chosen_wall, needed_margins)?;
    }
    Ok(None)
}
