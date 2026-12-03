//! FitWidth-native swimlane layout with in-root `(plain, margins)` convergence.

mod apron;
mod bypass;
mod compact;
mod route;
mod scene;
pub(super) use scene::marker_envelope;
#[cfg(test)]
mod tests;

use super::Pass;
use super::hierarchy::LaneMembership;
use super::sides::flow_sides;
use super::solve::{
    Contact, End, Frame, FrameView, SIDES, TITLE_CLEAR, Wire, across, adj_sides, centered, cross,
    depth, face, finite, fit_title, named, point, routes, towards, translated,
};
use crate::flat::{
    self, BoundaryRoutes, Expanded,
    lanes::{Column, ColumnOrder, OrderCache, OrderSource, RetainedOrder},
};
use crate::scratch::clear_reserve;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, Graph, GroupId, GroupSpec, LayoutError, LayoutOutput, NodeId, Options, Point,
    PortSideHint, Rect, Side, Size, WidthPolicy,
};
use std::cmp::{Ordering, Reverse};

pub(super) fn interior_curve_shell(
    graph: &Graph,
    membership: &LaneMembership,
    [source, target]: [NodeId; 2],
) -> Option<GroupId> {
    let shell = graph.lane_order[membership.item(graph, source.into())];
    let [a, b] = [source, target].map(|id| &graph.nodes[id.0 as usize]);
    (source != target
        && a.parent == Some(shell)
        && b.parent == Some(shell)
        && !a.solver.group_proxy
        && !b.solver.group_proxy)
        .then_some(shell)
}

pub(super) struct PendingLanes {
    pub(super) width_floor: f64,
    options: Options,
    graph: Graph,
    trials: LaneTrials,
    owners: Vec<usize>,
    axes: Axes,
    shells: Vec<Shell>,
    columns: Vec<Column>,
    rank_order: ColumnOrder,
    rank_options: Options,
    retained: Option<RetainedOrder>,
    drawing: LayoutOutput,
    rects: Vec<(Rect, Option<Point>)>,
    feedback: Vec<Option<usize>>,
    deferred: Vec<bool>,
    required_exits: bool,
    openings: Vec<compact::Gap>,
    pub(super) editor_choice: bool,
}

/// Fallible single-element heap wrapper backed by a 1-element `Vec` so storing deferred lane
/// state never performs an infallible `Box::new` allocation.
pub(super) struct PendingBox(Vec<PendingLanes>);

impl PendingBox {
    fn try_new(value: PendingLanes, work: &mut Work<'_>) -> LayoutResult<Self> {
        work.charge(1)?;
        let mut slot = reserved(1)?;
        slot.push(value);
        Ok(Self(slot))
    }

    pub(super) fn into_inner(mut self) -> PendingLanes {
        self.0.pop().expect("single pending lane state")
    }
}

impl std::ops::Deref for PendingBox {
    type Target = PendingLanes;

    fn deref(&self) -> &Self::Target {
        &self.0[0]
    }
}

impl std::ops::DerefMut for PendingBox {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0[0]
    }
}

impl std::fmt::Debug for PendingBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&**self, f)
    }
}

// `Completed` is the common path and is immediately unpacked; avoid an extra heap allocation.
#[allow(clippy::large_enum_variant)]
pub(super) enum LaneRoot {
    Completed(Frame),
    Pending(PendingBox),
}

impl std::fmt::Debug for PendingLanes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingLanes").finish_non_exhaustive()
    }
}

const ROTATED_TITLE_MARGIN: f64 = 12.0;
const MAX_CONVERGE_ROUNDS: usize = 4;
pub(crate) const NO_LANE_EXIT: LayoutError =
    LayoutError::Unroutable("no clear exit for a swimlane edge separated by a closed lane");

#[derive(Clone, Copy)]
struct Axes {
    start: Side,
    finish: Side,
    cross: [Side; 2],
}

impl Axes {
    fn new(direction: Direction) -> Self {
        let (start, finish) = flow_sides(direction);
        Self {
            start,
            finish,
            cross: adj_sides(start),
        }
    }

    fn physical(self, cross: f64, along: f64) -> Point {
        if self.start.axis() == Axis::Vertical {
            Point { x: cross, y: along }
        } else {
            Point { x: along, y: cross }
        }
    }

    fn along(self, p: Point) -> f64 {
        cross(self.cross[0], p)
    }
}

#[derive(Clone, Copy)]
struct Shell {
    title: Option<Size>,
    header: f64,
    body_pad: f64,
    padding: [f64; 4],
    min: Size,
    boundary_only: bool,
}

impl Shell {
    fn new(spec: &GroupSpec, axes: Axes) -> Self {
        let header = spec
            .title
            .map_or(0.0, |t| depth(axes.start, t) + 2.0 * TITLE_CLEAR);
        let padding = [
            spec.padding.top,
            spec.padding.right,
            spec.padding.bottom,
            spec.padding.left,
        ];
        let body_pad = padding[axes.start as usize].max(TITLE_CLEAR);
        let mut s = Self {
            title: spec.title,
            header,
            body_pad,
            padding,
            min: spec.min_size,
            boundary_only: spec.lane_boundary_only,
        };
        if header > 0.0 {
            s.reserve(axes.start, header + body_pad);
        }
        s
    }

    fn reserve(&mut self, side: Side, pad: f64) {
        let cur = &mut self.padding[side as usize];
        *cur = cur.max(pad);
    }

    fn keep_offset(&mut self, side: Side, offset: f64) -> LayoutResult<()> {
        let req = finite(2.0 * offset.abs())?;
        let len = if side.axis() == Axis::Vertical {
            &mut self.min.width
        } else {
            &mut self.min.height
        };
        *len = len.max(req);
        Ok(())
    }

    fn column(&self, axes: Axes) -> Column {
        if self.boundary_only {
            return Column {
                min_width: 0.0,
                padding: [0.0; 2],
            };
        }
        let padding = axes.cross.map(|s| self.padding[s as usize]);
        let title_width = self.title.map_or(0.0, |t| {
            let mut m = padding[0].max(padding[1]);
            if axes.start.axis() == Axis::Horizontal {
                m = m.max(ROTATED_TITLE_MARGIN);
            }
            across(axes.start, t) + 2.0 * m
        });
        Column {
            min_width: across(axes.start, self.min).max(title_width).max(1.0),
            padding,
        }
    }
}

fn choose_sides(
    wires: &mut [Wire],
    shells: &mut [Shell],
    (owners, closed): (&[usize], &route::ClosedLanes),
    order: &ColumnOrder,
    axes: Axes,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let gap = options.spacing.edge.max(1.0);
    let mut faces = None;
    for wire in wires {
        work.visit(1)?;
        let runways = wire.spec.marker_runways();
        let ends = wire.ends;
        let needs_apron = options.strict_lane_routing
            && ends.iter().any(|end| matches!(end, End::Lane { .. }))
            && !closed.for_wire(wire, owners).is_empty();
        for end in 0..2 {
            let End::Lane { index, hint, .. } = ends[end] else {
                continue;
            };
            let (side, inward) = match ends[1 - end] {
                End::Item { slot, .. } if owners[slot] == index => {
                    (if end == 0 { axes.start } else { axes.finish }, true)
                }
                End::Item { slot, .. } => (axes.cross[usize::from(owners[slot] > index)], false),
                End::Lane { .. } => (axes.finish, false),
                End::Border { .. } => unreachable!("root has no compound boundary ports"),
            };
            // A lateral face may directly abut the intervening lane. Free shell
            // contacts can leave the bank directly from its untitled end wall.
            let side = named(hint).unwrap_or(if needs_apron { axes.finish } else { side });
            let faces = match &mut faces {
                Some(faces) => faces,
                empty => {
                    work.charge(shells.len())?;
                    empty.insert(filled(shells.len(), [(0usize, 0.0_f64); 4])?)
                }
            };
            let (count, width) = &mut faces[index][side as usize];
            *count += 1;
            *width = width.max(wire.spec.port_widths()[end]);
            if let PortSideHint::FixedOffset { offset, .. } = hint {
                shells[index].keep_offset(side, offset)?;
            }
            let (room, peer) = (finite(runways[end] + gap)?, finite(runways[1 - end] + gap)?);
            if inward {
                if side == axes.start
                    && let Some(title) = shells[index].title
                {
                    let header =
                        finite(depth(side, title) + 2.0 * peer.max(room).max(TITLE_CLEAR))?;
                    shells[index].header = shells[index].header.max(header);
                    shells[index].reserve(side, finite(header + shells[index].body_pad)?);
                } else {
                    shells[index].reserve(side, finite(room + peer)?);
                }
            } else if side.axis() != axes.start.axis()
                && let Some(adj) = order.neighbor(index, side == axes.cross[1])
            {
                shells[adj].reserve(routes::opposite(side), finite(room + peer)?);
            }
            wire.ends[end] = End::Lane {
                index,
                hint,
                side,
                inward,
            };
        }
    }
    if let Some(faces) = faces {
        for (shell, faces) in shells.iter_mut().zip(faces) {
            for (side, (count, width)) in SIDES.into_iter().zip(faces) {
                work.visit(1)?;
                if count > 1 {
                    let inset = options.spacing.corner_clearance.max(width * 0.5);
                    let pitch = BoundaryRoutes::port_pitch(width, &options.spacing);
                    shell.keep_offset(side, finite(inset + (count - 1) as f64 * pitch * 0.5)?)?;
                }
            }
        }
    }
    Ok(())
}

fn shell_rects(
    shells: &[Shell],
    columns: &[[f64; 2]],
    content: Size,
    axes: Axes,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<(Rect, Option<Point>)>> {
    let (mut before, mut after, mut min_depth, mut shared_header) =
        (0.0_f64, 0.0_f64, 1.0_f64, 0.0_f64);
    for s in shells {
        work.visit(1)?;
        before = before.max(s.padding[axes.start as usize]);
        after = after.max(s.padding[axes.finish as usize]);
        min_depth = min_depth.max(depth(axes.start, s.min));
        shared_header = shared_header.max(s.header);
    }
    let span = depth(axes.start, content);
    let length = finite(span + before + after)?.max(min_depth);
    let positive = matches!(axes.start, Side::Top | Side::Left);
    let along = if positive {
        -before
    } else {
        finite(span + before - length)?
    };
    let end = finite(along + length)?;
    let mut rects = reserved(shells.len())?;
    for (s, &[lo, hi]) in shells.iter().zip(columns) {
        work.visit(1)?;
        let (from, sz) = (axes.physical(lo, along), axes.physical(hi - lo, length));
        let rect = Rect {
            x: from.x,
            y: from.y,
            width: sz.x,
            height: sz.y,
        };
        let title = s.title.map(|_| {
            let inset = if shared_header > 0.0 {
                shared_header
            } else {
                s.padding[axes.start as usize]
            } * 0.5;
            axes.physical(
                lo.midpoint(hi),
                if positive { along + inset } else { end - inset },
            )
        });
        rects.push((rect, title));
    }
    Ok(rects)
}

fn shell_contacts(
    wires: &mut [Wire],
    shells: &[(Rect, Option<Point>)],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.charge(shells.len())?;
    let mut faces = filled::<[Vec<fit_title::Slot>; 4]>(shells.len(), Default::default())?;
    for (index, wire) in wires.iter().enumerate() {
        work.visit(1)?;
        for end in 0..2 {
            let End::Lane {
                index: lane,
                hint,
                side,
                ..
            } = wire.ends[end]
            else {
                continue;
            };
            let rect = shells[lane].0;
            let center = cross(side, rect.center());
            let (at, fixed) = if let PortSideHint::FixedOffset { offset, .. } = hint {
                let (lo, hi) = if side.axis() == Axis::Vertical {
                    (rect.x, finite(rect.x + rect.width)?)
                } else {
                    (rect.y, finite(rect.y + rect.height)?)
                };
                let half = across(
                    side,
                    Size {
                        width: rect.width,
                        height: rect.height,
                    },
                ) * 0.5;
                let tol = f64::EPSILON * (1.0 + lo.abs() + hi.abs()) * 4.0;
                if !offset.is_finite() || offset.abs() > half + tol {
                    return Err(LayoutError::InvalidInput("port offset outside face"));
                }
                (
                    finite(center + offset.clamp(-half, half))?.clamp(lo, hi),
                    true,
                )
            } else {
                let peer = wire.contacts[1 - end].map_or_else(
                    || match wire.ends[1 - end] {
                        End::Lane { index, .. } => shells[index].0.center(),
                        _ => unreachable!("items already have contacts"),
                    },
                    |c| c.at,
                );
                (cross(side, peer), false)
            };
            push(
                &mut faces[lane][side as usize],
                fit_title::Slot {
                    wire: index,
                    end,
                    at,
                    fixed,
                },
            )?;
        }
    }
    for (faces, &(rect, _)) in faces.iter_mut().zip(shells) {
        for (slots, side) in faces.iter_mut().zip(SIDES) {
            work.visit(slots.len() + 1)?;
            if slots.is_empty() {
                continue;
            }
            let width = slots.iter().fold(0.0_f64, |acc, s| {
                let sp = &wires[s.wire].spec;
                acc.max(sp.port_widths()[s.end])
            });
            let inset = options.spacing.corner_clearance.max(width * 0.5);
            let center = cross(side, rect.center());
            let span = (across(
                side,
                Size {
                    width: rect.width,
                    height: rect.height,
                },
            ) * 0.5
                - inset)
                .max(0.0);
            let minimum = BoundaryRoutes::port_pitch(width, &options.spacing);
            if !fit_title::spread_with_minimum(
                slots,
                (center - span, center + span),
                options.spacing.port_pitch,
                minimum,
                work,
            )? {
                return Err(LayoutError::Unroutable("lane face has no separated ports"));
            }
            for s in slots {
                wires[s.wire].contacts[s.end] = Some(Contact {
                    at: face(rect, side, s.at),
                    side,
                });
            }
        }
    }
    Ok(())
}

fn normal(end: End, side: Side) -> Side {
    if matches!(end, End::Lane { inward: true, .. }) {
        routes::opposite(side)
    } else {
        side
    }
}

fn travel(wire: &Wire, end: usize) -> Contact {
    let c = wire.contacts[end].expect("resolved root contact");
    Contact {
        side: normal(wire.ends[end], c.side),
        ..c
    }
}

fn movable_span(
    end: End,
    side: Side,
    port_width: f64,
    nodes: &[Rect],
    shells: &[(Rect, Option<Point>)],
    graph: &Graph,
    options: &Options,
) -> Option<(Rect, f64)> {
    if matches!(end.port(), PortSideHint::FixedOffset { .. }) {
        return None;
    }
    match end {
        End::Lane { index, .. } => {
            let r = shells[index].0;
            let len = across(
                side,
                Size {
                    width: r.width,
                    height: r.height,
                },
            );
            let inset = options.spacing.corner_clearance.max(port_width * 0.5);
            Some((r, (len - 2.0 * inset).max(0.0)))
        }
        End::Item {
            slot, child: None, ..
        } if side.axis() != Axis::Horizontal || graph.nodes[slot].anchor_y.is_none() => Some((
            nodes[slot],
            fit_title::item_span(&graph.nodes[slot], side, graph, options),
        )),
        _ => None,
    }
}

fn reserve_shell_leads(
    wires: &mut [Wire],
    nodes: &[Rect],
    (shells, deferred): (&[(Rect, Option<Point>)], &[bool]),
    graph: &Graph,
    options: &Options,
    router: &mut BoundaryRoutes,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut blocked = Vec::new();
    for fixed in [true, false] {
        for (id, wire) in wires.iter_mut().enumerate() {
            work.visit(1)?;
            if (wire.flat() && (!deferred[id] || route::items(wire, graph).is_some()))
                || (deferred[id] && !fixed)
            {
                continue;
            }
            let widths = wire.spec.port_widths();
            for (end, marker) in [wire.spec.start_marker, wire.spec.end_marker]
                .into_iter()
                .enumerate()
            {
                let public = wire.contacts[end].expect("shell wire contact");
                let mut contact = travel(wire, end);
                if movable_span(
                    wire.ends[end],
                    public.side,
                    widths[end],
                    nodes,
                    shells,
                    graph,
                    options,
                )
                .is_none()
                    != fixed
                {
                    continue;
                }
                if !fixed {
                    let term = wire.ends[end];
                    let shell = matches!(term, End::Lane { .. });
                    let separation =
                        (shell || options.strict_lane_routing || wire.spec.shaft_width > 0.0)
                            .then_some(&options.spacing);
                    let preferred = Some(public.side);
                    let opposite = Some(routes::opposite(public.side));
                    let sides = match term {
                        End::Item {
                            child: None,
                            hint: PortSideHint::Auto,
                            ..
                        } => {
                            let [before, after] = adj_sides(public.side);
                            [preferred, Some(before), Some(after), opposite]
                        }
                        _ => [preferred, None, None, None],
                    };
                    let mut seated = false;
                    for side in sides.into_iter().flatten() {
                        let Some((rect, span)) =
                            movable_span(term, side, widths[end], nodes, shells, graph, options)
                        else {
                            continue;
                        };
                        let center = cross(side, rect.center());
                        let desired = if side == public.side {
                            cross(side, public.at)
                        } else {
                            center
                        };
                        let (stem, at) = (normal(term, side), face(rect, side, desired));
                        router.blocked_contacts(
                            id as u32,
                            (at, stem),
                            (&wire.spec, end),
                            separation,
                            &mut blocked,
                            work,
                        )?;
                        work.visit(blocked.len())?;
                        let chosen = if blocked.iter().any(|&(lo, hi)| lo < desired && desired < hi)
                        {
                            fit_title::closest_clear_port(
                                desired,
                                (center - span * 0.5, center + span * 0.5),
                                &blocked,
                                work,
                            )?
                        } else {
                            Some(desired)
                        };
                        if let Some(c) = chosen {
                            contact = Contact {
                                at: face(rect, side, c),
                                side: stem,
                            };
                        } else if !shell
                            && marker.length > 0.0
                            && marker.width > 0.0
                            && router.marker_clear(id as u32, (at, stem), marker, work)?
                        {
                            contact = Contact { at, side: stem };
                        } else {
                            continue;
                        }
                        wire.contacts[end] = Some(Contact {
                            at: contact.at,
                            side,
                        });
                        seated = true;
                        break;
                    }
                    if shell && !seated {
                        return Err(LayoutError::Unroutable(
                            "lane face has no clear terminal lead",
                        ));
                    }
                }
                router.reserve_lead(
                    id as u32,
                    (contact.at, contact.side),
                    (&wire.spec, end),
                    work,
                )?;
            }
        }
    }
    Ok(())
}

struct Extent {
    low: Point,
    high: Point,
}

impl Extent {
    fn new(c: Size) -> Self {
        Self {
            low: Point::default(),
            high: Point {
                x: c.width,
                y: c.height,
            },
        }
    }

    fn include(&mut self, r: Rect) -> LayoutResult<()> {
        self.low.x = self.low.x.min(finite(r.x)?);
        self.low.y = self.low.y.min(finite(r.y)?);
        self.high.x = self.high.x.max(finite(r.x + r.width)?);
        self.high.y = self.high.y.max(finite(r.y + r.height)?);
        Ok(())
    }

    fn normalize(&self, frame: &mut Frame, work: &mut Work<'_>) -> LayoutResult<()> {
        frame.bounds = Size {
            width: finite(self.high.x - self.low.x)?,
            height: finite(self.high.y - self.low.y)?,
        };
        let off = Point {
            x: -self.low.x,
            y: -self.low.y,
        };
        work.visit(frame.items.len() + frame.lane_shells.len())?;
        for r in &mut frame.items {
            (r.x, r.y) = (r.x + off.x, r.y + off.y);
        }
        for (r, title) in &mut frame.lane_shells {
            (r.x, r.y) = (r.x + off.x, r.y + off.y);
            *title = title.map(|p| translated(p, off));
        }
        for edge in &mut frame.legs {
            work.visit(edge.points.len() + 1)?;
            for k in &mut edge.points {
                (k.x, k.y) = (k.x + off.x, k.y + off.y);
            }
            for c in [
                &mut edge.label_center,
                &mut edge.start_label_center,
                &mut edge.end_label_center,
            ]
            .into_iter()
            .flatten()
            {
                *c = translated(*c, off);
            }
        }
        Ok(())
    }
}

struct Attempt {
    frame: Frame,
    accepted: Vec<bool>,
    used_margins: Vec<[f64; 2]>,
    next_margins: Vec<[f64; 2]>,
    exit_cost: (usize, usize),
    all_deferred_kept: bool,
}

#[derive(Clone, Copy)]
struct ConvergenceScore {
    admissible: bool,
    exit_cost: (usize, usize),
    handoffs: usize,
    bounds: Size,
    round: usize,
}

impl ConvergenceScore {
    fn cmp(self, other: Self, fit_width: bool) -> Ordering {
        let width = || self.bounds.width.total_cmp(&other.bounds.width);
        let handoffs = || other.handoffs.cmp(&self.handoffs);
        let height = || self.bounds.height.total_cmp(&other.bounds.height);
        (Reverse(self.admissible), self.exit_cost)
            .cmp(&(Reverse(other.admissible), other.exit_cost))
            .then_with(|| {
                if fit_width {
                    width().then_with(handoffs).then_with(height)
                } else {
                    handoffs().then_with(height).then_with(width)
                }
            })
            // Keep the later round when it has the same measured score, as Classic did.
            .then_with(|| other.round.cmp(&self.round))
    }
}

impl Attempt {
    fn score(
        &self,
        round: usize,
        uses_margins: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<ConvergenceScore> {
        work.visit(self.accepted.len())?;
        Ok(ConvergenceScore {
            admissible: self.all_deferred_kept && uses_margins,
            exit_cost: self.exit_cost,
            handoffs: self.accepted.iter().filter(|&&ok| ok).count(),
            bounds: self.frame.bounds,
            round,
        })
    }
}

enum Openings<'a> {
    Expanded(&'a Expanded),
    Saved(Vec<compact::Gap>),
}

struct AttemptInputs<'a> {
    wires: &'a mut [Wire],
    topology: &'a scene::WireTopology,
    custom: bool,
    openings: Openings<'a>,
    deferred: &'a [bool],
    required_exits: bool,
    current_margins: &'a [[f64; 2]],
    closed: &'a route::ClosedLanes,
    can_retry: bool,
}

fn finish_attempt(
    ctx: &Pass<'_>,
    graph: &Graph,
    mut drawing: LayoutOutput,
    (mut lane_geometry, lane_shells, frames): (route::Lanes<'_>, &[Shell], FrameView<'_>),
    inputs: AttemptInputs<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Attempt> {
    let AttemptInputs {
        wires,
        topology,
        custom,
        openings,
        deferred,
        required_exits,
        current_margins,
        closed,
        can_retry,
    } = inputs;
    let options = ctx.options;
    let shells = &lane_geometry.rects;
    let mut local = std::mem::take(&mut drawing.edges).into_iter();
    let mut boundary_routing = custom;
    for (id, w) in wires.iter_mut().enumerate() {
        work.visit(1)?;
        w.contacts = [None; 2];
        if !w.flat() {
            w.route = None;
            continue;
        }
        let edge = local
            .next()
            .expect("flat lane wires match flat::lanes drawing edges");
        if deferred.get(id).copied().unwrap_or(false) {
            let [Some(a), Some(b)] = w.ends.map(End::node) else {
                unreachable!("flat lane wires connect two items");
            };
            boundary_routing |= route::items(w, graph).is_none();
            let rev = edge.reversed_for_ranking;
            let (default_s, default_t) = if rev {
                (lane_geometry.axes.start, lane_geometry.axes.finish)
            } else {
                (lane_geometry.axes.finish, lane_geometry.axes.start)
            };
            let placeholder_contact = |slot: usize, hint: PortSideHint, default_side: Side| {
                let rect = drawing.nodes[slot];
                let side = named(hint).unwrap_or(default_side);
                let at = match hint {
                    PortSideHint::FixedOffset { offset, .. } => {
                        let len = across(
                            side,
                            Size {
                                width: rect.width,
                                height: rect.height,
                            },
                        );
                        if !offset.is_finite() || offset.abs() > len / 2.0 {
                            return Err(LayoutError::InvalidInput("port offset outside face"));
                        }
                        finite(cross(side, rect.center()) + offset)?
                    }
                    _ if side.axis() == Axis::Horizontal => graph.nodes[slot]
                        .anchor_y
                        .map_or(Ok(rect.center().y), |y| finite(rect.y + y))?,
                    _ => cross(side, rect.center()),
                };
                Ok(Contact {
                    at: face(rect, side, at),
                    side,
                })
            };
            let s = placeholder_contact(a.0 as usize, w.ends[0].port(), default_s)?;
            let t = placeholder_contact(b.0 as usize, w.ends[1].port(), default_t)?;
            work.charge(2)?;
            let mut points = reserved(2)?;
            points.push(crate::RoutePoint::new(s.at.x, s.at.y, s.side.axis()));
            points.push(crate::RoutePoint::new(t.at.x, t.at.y, t.side.axis()));
            w.route = Some(crate::EdgeGeometry {
                points,
                ports: (s.side, t.side),
                label_center: None,
                start_label_center: None,
                end_label_center: None,
                corridor_clearance: 0.0,
                shared_bus: false,
                reversed_for_ranking: rev,
            });
        } else {
            w.route = Some(edge);
        }
    }
    fit_title::items(wires, graph, &drawing.nodes, options, work)?;
    let mut router = BoundaryRoutes::new();
    if boundary_routing {
        for (&id, &(_, title)) in ctx.graph.lane_order.iter().zip(shells) {
            work.visit(1)?;
            if let (Some(c), Some(sz)) = (title, ctx.graph.groups[id.0 as usize].title) {
                router.obstacle(centered(c, sz), work)?;
            }
        }
        shell_contacts(wires, shells, options, work)?;
        for &rect in &drawing.nodes {
            router.obstacle(rect, work)?;
        }
    }
    for (id, w) in wires.iter_mut().enumerate() {
        work.visit(1)?;
        if let Some(edge) = &mut w.route {
            for (end, c) in w.contacts.into_iter().enumerate() {
                routes::snap(edge, end, c.expect("flat item contact"));
            }
            if boundary_routing && !deferred.get(id).copied().unwrap_or(false) {
                router.record(id as u32, edge, &w.spec, work)?;
            }
        }
    }
    if boundary_routing {
        reserve_shell_leads(
            wires,
            &drawing.nodes,
            (shells, deferred),
            graph,
            options,
            &mut router,
            work,
        )?;
    }
    let mut bypass = bypass::Bypass::new(graph, &drawing.nodes, shells, options);
    for (id, w) in wires.iter_mut().enumerate() {
        work.visit(1)?;
        let boundary_exit = required_exits && deferred[id] && route::items(w, graph).is_none();
        if w.route.is_none() || boundary_exit {
            let id = u32::try_from(id).map_err(|_| crate::WorkError::ArithmeticOverflow)?;
            let mut edge = if boundary_exit {
                let foreign = closed.excluding_endpoints(w, lane_geometry.owners);
                bypass.draw(id, w, foreign, &mut router, work)?
            } else {
                let contacts = [travel(w, 0), travel(w, 1)].map(|p| (p.at, p.side));
                router.draw(id, &w.spec, contacts, std::iter::empty(), options, work)?
            };
            edge.reversed_for_ranking = w.route.as_ref().is_some_and(|r| r.reversed_for_ranking);
            let [s, t] = w.contacts.map(|c| c.expect("resolved root contact").side);
            edge.ports = (s, t);
            w.route = Some(edge);
        }
    }
    let allow_outer = !custom && options.width_policy == WidthPolicy::Natural;
    let handoffs = route::improve(
        ctx,
        graph,
        &drawing.nodes,
        &mut lane_geometry,
        frames,
        route::RouteAttempt {
            wires,
            topology,
            deferred,
            required_exits,
            current_margins,
            closed,
            allow_outer,
            can_retry,
        },
        work,
    )?;
    work.visit(deferred.len())?;
    let all_deferred_kept = deferred.iter().enumerate().all(|(id, &req)| {
        !req || handoffs.accepted.get(id).copied().unwrap_or(false)
            || (required_exits && route::items(&wires[id], graph).is_none())
    });
    if !all_deferred_kept {
        return Ok(Attempt {
            frame: Frame {
                bounds: drawing.bounds,
                items: Vec::new(),
                item_ranks: drawing.geometry.node_ranks,
                title: None,
                legs: Vec::new(),
                ports: Vec::new(),
                stats: drawing.stats,
                lane_shells: Vec::new(),
                editor_choice: false,
            },
            accepted: handoffs.accepted,
            used_margins: handoffs.used_margins,
            next_margins: handoffs.next_margins,
            exit_cost: (handoffs.blocked_exits, handoffs.long_exits),
            all_deferred_kept: false,
        });
    }
    route::align(
        ctx,
        graph,
        &mut drawing.nodes,
        (&lane_geometry, lane_shells, frames),
        (wires, topology),
        work,
    )?;
    handoffs.reserve_rails(&mut lane_geometry)?;
    if options.compact_ranks {
        match openings {
            Openings::Expanded(ranks) => {
                compact::close(&mut drawing, wires, &mut lane_geometry, ranks, ctx, work)?;
            }
            Openings::Saved(gaps) => {
                compact::close_with_openings(
                    &mut drawing,
                    wires,
                    &mut lane_geometry,
                    gaps,
                    ctx,
                    work,
                )?;
            }
        }
    }
    let mut extent = Extent::new(drawing.bounds);
    for (&id, &(rect, title)) in ctx.graph.lane_order.iter().zip(&lane_geometry.rects) {
        work.visit(1)?;
        extent.include(rect)?;
        if let (Some(c), Some(sz)) = (title, ctx.graph.groups[id.0 as usize].title) {
            extent.include(centered(c, sz))?;
        }
    }
    let mut legs = reserved(wires.len())?;
    for (id, w) in wires.iter_mut().enumerate() {
        work.visit(1)?;
        for r in w.label_rects().into_iter().flatten() {
            extent.include(r)?;
        }
        let mut edge = w.route.take().expect("resolved lane route");
        if required_exits
            && deferred[id]
            && !route::clears_closed_lanes(
                edge.points.iter().copied().map(point),
                closed.excluding_endpoints(w, lane_geometry.owners),
                &lane_geometry.rects,
                w.spec.shaft_width * 0.5,
                std::array::from_fn(|end| {
                    let marker = [w.spec.start_marker, w.spec.end_marker][end];
                    let item = w.ends[end].node().map(|n| {
                        let slot = n.0 as usize;
                        (&graph.nodes[slot], drawing.nodes[slot])
                    });
                    scene::marker_fp(travel(w, end), marker, item)
                }),
                work,
            )?
        {
            return Err(NO_LANE_EXIT);
        }
        for &k in &edge.points {
            work.visit(1)?;
            extent.low.x = extent.low.x.min(finite(k.x)?);
            extent.low.y = extent.low.y.min(finite(k.y)?);
            extent.high.x = extent.high.x.max(k.x);
            extent.high.y = extent.high.y.max(k.y);
        }
        for (end, m) in [w.spec.start_marker, w.spec.end_marker]
            .into_iter()
            .enumerate()
        {
            if m.length > 0.0 && m.width > 0.0 {
                extent.include(routes::marker_rect(travel(w, end), m))?;
            }
        }
        // The proof is rebuilt from the settled lane geometry after FitWidth selection.
        edge.corridor_clearance = 0.0;
        legs.push(edge);
    }
    let mut frame = Frame {
        bounds: drawing.bounds,
        items: drawing.geometry.nodes,
        item_ranks: drawing.geometry.node_ranks,
        title: None,
        legs,
        ports: Vec::new(),
        stats: drawing.stats,
        lane_shells: lane_geometry.rects,
        editor_choice: false,
    };
    extent.normalize(&mut frame, work)?;
    Ok(Attempt {
        frame,
        accepted: handoffs.accepted,
        used_margins: handoffs.used_margins,
        next_margins: handoffs.next_margins,
        exit_cost: (handoffs.blocked_exits, handoffs.long_exits),
        all_deferred_kept,
    })
}

struct LaneRun<'a> {
    ctx: &'a Pass<'a>,
    graph: &'a Graph,
    owners: &'a [usize],
    axes: Axes,
    shells: &'a [Shell],
    columns: &'a [Column],
    rank_order: &'a ColumnOrder,
    rank_options: &'a Options,
    closed: &'a route::ClosedLanes,
    required_exits: bool,
}

struct FlatStep {
    drawing: LayoutOutput,
    rects: Vec<(Rect, Option<Point>)>,
    feedback: Vec<Option<usize>>,
}

struct LaneTrials {
    wires: Vec<Wire>,
    flat_ids: Vec<usize>,
    flat_deferred: Vec<bool>,
    custom: bool,
    shells: Vec<Shell>,
    columns: Vec<Column>,
    margins: Vec<[f64; 2]>,
    topology: scene::WireTopology,
}

impl LaneTrials {
    fn new(wires: Vec<Wire>, flat_count: usize, work: &mut Work<'_>) -> LayoutResult<Self> {
        let custom = wires.len() != flat_count;
        let mut flat_ids = Vec::new();
        if custom {
            work.charge(flat_count)?;
            flat_ids = reserved(flat_count)?;
            for (id, wire) in wires.iter().enumerate() {
                work.visit(1)?;
                if wire.flat() {
                    flat_ids.push(id);
                }
            }
        }
        Ok(Self {
            wires,
            flat_ids,
            flat_deferred: Vec::new(),
            custom,
            shells: Vec::new(),
            columns: Vec::new(),
            margins: Vec::new(),
            topology: scene::WireTopology::default(),
        })
    }

    fn update_margins(
        &mut self,
        shells: &[Shell],
        columns: &[Column],
        margins: &[[f64; 2]],
        axes: Axes,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if self.columns.is_empty() {
            work.charge(
                columns
                    .len()
                    .checked_mul(3)
                    .ok_or(crate::WorkError::ArithmeticOverflow)?,
            )?;
            self.shells = reserved(shells.len())?;
            self.shells.extend_from_slice(shells);
            self.columns = reserved(columns.len())?;
            self.columns.extend_from_slice(columns);
            self.margins = filled(columns.len(), [0.0; 2])?;
        }
        for (lane, &margin) in margins.iter().enumerate() {
            work.visit(1)?;
            if self.margins[lane] == margin {
                continue;
            }
            self.margins[lane] = margin;
            let mut shell = shells[lane];
            let mut column = columns[lane];
            for (end, required) in margin.into_iter().enumerate() {
                if required > 0.0 {
                    shell.reserve(axes.cross[end], required);
                }
                column.padding[end] = column.padding[end].max(required);
            }
            self.shells[lane] = shell;
            self.columns[lane] = column;
        }
        Ok(())
    }
}

impl LaneRun<'_> {
    fn run_flat(
        &self,
        expanded: &mut Expanded,
        trials: &mut LaneTrials,
        (deferred, margins): (&[bool], &[[f64; 2]]),
        (retained, converge_cache): (Option<&RetainedOrder>, Option<&mut OrderCache>),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<FlatStep>> {
        let graph = self.graph;
        trials.update_margins(self.shells, self.columns, margins, self.axes, work)?;
        let flat = if trials.custom {
            work.charge(trials.flat_ids.len())?;
            clear_reserve(&mut trials.flat_deferred, trials.flat_ids.len())?;
            trials
                .flat_deferred
                .extend(trials.flat_ids.iter().map(|&id| deferred[id]));
            &trials.flat_deferred
        } else {
            deferred
        };
        let mut has_deferred = false;
        for &defer in flat {
            work.visit(1)?;
            if defer {
                has_deferred = true;
                break;
            }
        }
        let mut cache = self
            .ctx
            .lane_order_cache
            .filter(|_| {
                matches!(self.ctx.options.width_policy, WidthPolicy::FitWidth(_))
                    && (!has_deferred || self.ctx.options.strict_lane_routing)
            })
            .and_then(|c| c.try_borrow_mut().ok());
        let source = if has_deferred {
            match (retained, converge_cache.or(cache.as_deref_mut())) {
                (Some(r), Some(c)) => OrderSource::RetainedOrCached(r, c),
                (Some(r), None) => OrderSource::Retained(r),
                (None, Some(c)) => OrderSource::Cached(c),
                (None, None) => OrderSource::Fresh,
            }
        } else {
            match (retained, cache.as_deref_mut()) {
                (Some(r), _) => OrderSource::Retained(r),
                (None, Some(c)) => OrderSource::Cached(c),
                (None, None) => OrderSource::Fresh,
            }
        };
        let (drawing, placed, feedback) = match flat::lanes::run(
            graph,
            self.rank_options,
            expanded,
            self.owners,
            (&mut trials.columns, self.rank_order, flat, source),
            |placement, _, work| {
                let preferred = route::feedback_preferences(
                    placement,
                    graph,
                    &trials.wires,
                    self.owners,
                    deferred,
                    work,
                )?;
                Ok((preferred, false))
            },
            work,
        ) {
            Ok(res) => res,
            Err(LayoutError::Unroutable(_)) if retained.is_some() => return Ok(None),
            Err(err) => return Err(err),
        };
        let rects = shell_rects(&trials.shells, &placed, drawing.bounds, self.axes, work)?;
        Ok(Some(FlatStep {
            drawing,
            rects,
            feedback,
        }))
    }

    fn run_once(
        &self,
        frames: FrameView<'_>,
        expanded: &mut Expanded,
        trials: &mut LaneTrials,
        (deferred, margins, can_retry): (&[bool], &[[f64; 2]], bool),
        (retained, converge_cache): (Option<&RetainedOrder>, Option<&mut OrderCache>),
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Attempt>> {
        let Some(step) = self.run_flat(
            expanded,
            trials,
            (deferred, margins),
            (retained, converge_cache),
            work,
        )?
        else {
            return Ok(None);
        };
        let lane_geom = route::Lanes {
            axes: self.axes,
            owners: self.owners,
            rects: step.rects,
            feedback: &step.feedback,
        };
        match finish_attempt(
            self.ctx,
            self.graph,
            step.drawing,
            (lane_geom, &trials.shells, frames),
            AttemptInputs {
                wires: &mut trials.wires,
                topology: &trials.topology,
                custom: trials.custom,
                openings: Openings::Expanded(expanded),
                deferred,
                required_exits: self.required_exits,
                current_margins: margins,
                closed: self.closed,
                can_retry,
            },
            work,
        ) {
            Ok(attempt) => Ok(Some(attempt)),
            Err(LayoutError::Unroutable(_)) if retained.is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn converge(
        &self,
        mut best: Attempt,
        initial_deferred: &[bool],
        retained: Option<&RetainedOrder>,
        frames: FrameView<'_>,
        (expanded, trials): (&mut Expanded, &mut LaneTrials),
        work: &mut Work<'_>,
    ) -> LayoutResult<Frame> {
        if self.required_exits {
            // The ranked solve uses the exact oriented rank constraints of required
            // exits, but leaves their geometry to the apron. Rebuild the scene only
            // when room must actually be added to a lane column.
            let mut margins = self.initial_margins(work)?;
            for round in 1..MAX_CONVERGE_ROUNDS {
                if best.all_deferred_kept {
                    return Ok(best.frame);
                }
                work.visit(margins.len())?;
                if margins == best.next_margins {
                    break;
                }
                margins = best.next_margins;
                let Some(retried) = self.run_once(
                    frames,
                    expanded,
                    trials,
                    (initial_deferred, &margins, round + 1 < MAX_CONVERGE_ROUNDS),
                    (retained, None),
                    work,
                )?
                else {
                    return Err(NO_LANE_EXIT);
                };
                best = retried;
            }
            return if best.all_deferred_kept {
                Ok(best.frame)
            } else {
                Err(NO_LANE_EXIT)
            };
        }
        let Some(retained) = retained else {
            return Ok(best.frame);
        };
        work.charge(trials.wires.len() + self.shells.len())?;
        let mut plain = filled(trials.wires.len(), false)?;
        let mut margins = filled(self.shells.len(), [0.0_f64; 2])?;
        let mut converge_cache = OrderCache::default();
        let fit_width = matches!(self.ctx.options.width_policy, WidthPolicy::FitWidth(_));
        let retire_set = |attempt: &Attempt,
                          wires: &[Wire],
                          try_blocked: bool,
                          work: &mut Work<'_>|
         -> LayoutResult<Vec<bool>> {
            work.charge(wires.len())?;
            let mut next = filled(wires.len(), false)?;
            if (self.ctx.options.compact_ranks || fit_width) && !attempt.accepted.is_empty() {
                for (id, w) in wires.iter().enumerate() {
                    work.visit(1)?;
                    let Some([a, b]) = route::items(w, self.graph).filter(|_| {
                        w.flat() && w.ends.iter().all(|end| named(end.port()).is_none())
                    }) else {
                        continue;
                    };
                    let long =
                        attempt.frame.item_ranks[a].abs_diff(attempt.frame.item_ranks[b]) > 1;
                    let same_lane = self.owners[a] == self.owners[b];
                    let disposable = if same_lane {
                        long
                    } else {
                        w.spec.label.is_some() || (self.ctx.options.compact_ranks && long)
                    };
                    let accepted = attempt.accepted.get(id).copied().unwrap_or(false);
                    let trial = try_blocked
                        && if same_lane {
                            attempt
                                .frame
                                .legs
                                .get(id)
                                .is_some_and(|edge| edge.reversed_for_ranking)
                        } else {
                            self.closed.between(self.owners[a], self.owners[b])
                        };
                    next[id] = disposable && (accepted || trial);
                }
            }
            Ok(next)
        };
        let grows = |required: &[[f64; 2]], available: &[[f64; 2]]| {
            required
                .iter()
                .zip(available)
                .any(|(r, a)| r[0] > a[0] || r[1] > a[1])
        };
        // Trials may batch blocked long returns. A failed route keeps its ranked
        // geometry unless every omitted chain can be replaced in the same pass.
        let mut best_score = best.score(0, true, work)?;
        let mut next_plain = retire_set(&best, &trials.wires, fit_width, work)?;
        let mut next_margins = std::mem::take(&mut best.next_margins);
        let max_extra = MAX_CONVERGE_ROUNDS.saturating_sub(1);
        for round in 0..max_extra {
            let can_retry = round + 1 < max_extra;
            work.visit(plain.len() + margins.len())?;
            if next_plain == plain && next_margins == margins {
                break;
            }
            (plain, margins) = (next_plain, next_margins);
            let Some(mut cand) = self.run_once(
                frames,
                expanded,
                trials,
                (&plain, &margins, can_retry),
                (Some(retained), Some(&mut converge_cache)),
                work,
            )?
            else {
                break;
            };
            work.visit(margins.len())?;
            let score = cand.score(round + 1, !grows(&margins, &cand.used_margins), work)?;
            next_margins = std::mem::take(&mut cand.next_margins);
            work.visit(margins.len())?;
            next_plain = if !cand.all_deferred_kept && grows(&next_margins, &margins) {
                work.charge(plain.len())?;
                let mut keep = reserved(plain.len())?;
                keep.extend_from_slice(&plain);
                keep
            } else {
                retire_set(&cand, &trials.wires, false, work)?
            };
            if score.admissible && score.cmp(best_score, fit_width).is_lt() {
                best = cand;
                best_score = score;
            }
        }
        Ok(best.frame)
    }

    fn initial_margins(&self, work: &mut Work<'_>) -> LayoutResult<Vec<[f64; 2]>> {
        initial_margins(self.columns, self.ctx.options.strict_lane_routing, work)
    }
}

fn initial_margins(
    columns: &[Column],
    strict: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<[f64; 2]>> {
    if !strict {
        return filled(columns.len(), [0.0; 2]);
    }
    work.charge(columns.len())?;
    let mut margins = reserved(columns.len())?;
    margins.extend(columns.iter().map(|c| c.padding));
    Ok(margins)
}

/// Proven lower bound on the horizontal width of a pure leaf swimlane under tightened spacing
/// and padding, allowing `FitWidth` to evaluate the turned vertical layout first when horizontal
/// trials cannot possibly fit `target`.
pub(crate) fn longitudinal_width_floor(
    graph: &Graph,
    tight: &Options,
    target: f64,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    if graph.direction.axis() != Axis::Horizontal
        || graph.lane_order.is_empty()
        || graph.nodes.len() < 2
        || graph.groups.len() != graph.lane_order.len()
    {
        return Ok(0.0);
    }
    let groups = graph.groups.len();
    let n = graph.nodes.len();
    work.charge(groups.saturating_add(n))?;
    let mut seen = filled(groups, false)?;
    for &id in &graph.lane_order {
        work.visit(1)?;
        let Some(slot) = seen.get_mut(id.0 as usize) else {
            return Ok(0.0);
        };
        if *slot {
            return Ok(0.0);
        }
        *slot = true;
    }
    let axes = Axes::new(graph.direction);
    let (mut before, mut after, mut min_depth) = (0.0_f64, 0.0_f64, 1.0_f64);
    for g in &graph.groups {
        work.visit(1)?;
        if g.parent.is_some() || g.lane_boundary_only || !crate::validate::measured_group(g) {
            return Ok(0.0);
        }
        let mut tight_group = *g;
        // `tighten_groups` keeps entry-face padding intact and scales the other faces by 0.6.
        match axes.finish {
            Side::Top => tight_group.padding.top *= 0.6,
            Side::Right => tight_group.padding.right *= 0.6,
            Side::Bottom => tight_group.padding.bottom *= 0.6,
            Side::Left => tight_group.padding.left *= 0.6,
        }
        let shell = Shell::new(&tight_group, axes);
        before = before.max(shell.padding[axes.start as usize]);
        after = after.max(shell.padding[axes.finish as usize]);
        min_depth = min_depth.max(depth(axes.start, shell.min));
    }
    let mut width_sum = 0.0_f64;
    for node in &graph.nodes {
        work.visit(1)?;
        if node.parent.is_none_or(|p| (p.0 as usize) >= groups)
            || crate::validate::node(node).is_err()
        {
            return Ok(0.0);
        }
        let mut aligned = *node;
        aligned.align_flow(graph.direction);
        width_sum += aligned.size.width;
    }
    let max_chain = width_sum + ((n - 1) as f64) * tight.spacing.rank;
    if !max_chain.is_finite() || (max_chain + before + after <= target && min_depth <= target) {
        return Ok(0.0);
    }
    work.charge(
        n.checked_mul(3)
            .and_then(|v| v.checked_add(graph.edges.len()))
            .and_then(|v| v.checked_add(graph.rank_constraints.len()))
            .ok_or(crate::WorkError::ArithmeticOverflow)?,
    )?;
    let mut order = reserved(n)?;
    order.extend(0..n);
    work.sort(&mut order, |&a, &b| {
        graph.nodes[a].seq.cmp(&graph.nodes[b].seq).then(a.cmp(&b))
    })?;
    let mut slot_of = filled(n, 0usize)?;
    let mut nodes = reserved(n)?;
    for (slot, &id) in order.iter().enumerate() {
        work.visit(1)?;
        slot_of[id] = slot;
        let mut node = graph.nodes[id];
        node.parent = None;
        node.seq = slot as u32;
        node.align_flow(graph.direction);
        node.order_hint = node.order_hint_in(graph.direction);
        nodes.push(node);
    }
    let mut edges = reserved(graph.edges.len())?;
    for e in &graph.edges {
        work.visit(1)?;
        let (crate::Endpoint::Node(s), crate::Endpoint::Node(t)) = (e.source, e.target) else {
            return Ok(0.0);
        };
        let (s, t) = (s.0 as usize, t.0 as usize);
        if s >= n || t >= n {
            return Ok(0.0);
        }
        edges.push(flat::RankEdge {
            from: slot_of[s],
            to: slot_of[t],
            weight: e.weight,
            min_rank_span: e.min_rank_span.max(1),
        });
    }
    let mut constraints = reserved(graph.rank_constraints.len())?;
    for c in &graph.rank_constraints {
        work.visit(1)?;
        let (crate::Endpoint::Node(s), crate::Endpoint::Node(t)) = (c.source, c.target) else {
            return Ok(0.0);
        };
        let (s, t) = (s.0 as usize, t.0 as usize);
        if s >= n || t >= n {
            return Ok(0.0);
        }
        constraints.push(crate::RankConstraint::new(
            crate::NodeId(slot_of[s] as u32).into(),
            crate::NodeId(slot_of[t] as u32).into(),
            c.min_rank_span,
        ));
    }
    let chain =
        flat::longitudinal_chain_floor(&nodes, &edges, &constraints, graph.direction, tight, work)?;
    let floor = (chain + before + after).next_down().max(min_depth);
    Ok(if floor.is_finite() { floor } else { 0.0 })
}

/// Sound lower bound on converged swimlane width so `PendingLanes` only defers trials
/// that cannot possibly satisfy `max_width` via `compact::close` or `retire_set`.
#[allow(clippy::too_many_arguments)]
fn min_width_floor(
    ctx: &Pass<'_>,
    graph: &Graph,
    wires: &[Wire],
    owners: &[usize],
    axes: Axes,
    shells: &[Shell],
    columns: &[Column],
    step: &FlatStep,
    expanded: &Expanded,
    openings: &[compact::Gap],
    retained: bool,
    raw_width: f64,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    let has_ranks = step.drawing.node_ranks.len() == graph.nodes.len();
    let can_retire = retained && {
        let mut any = false;
        for (id, w) in wires.iter().enumerate() {
            work.visit(1)?;
            if w.flat()
                && w.ends.iter().all(|end| named(end.port()).is_none())
                && route::items(w, graph).is_some_and(|[a, b]| {
                    let long = step.drawing.stats.dummy_nodes > 0
                        && has_ranks
                        && step.drawing.node_ranks[a].abs_diff(step.drawing.node_ranks[b]) > 1;
                    if owners[a] == owners[b] {
                        step.feedback[id].is_some() && long
                    } else {
                        w.spec.label.is_some() || (ctx.options.compact_ranks && long)
                    }
                })
            {
                any = true;
                break;
            }
        }
        any
    };
    if graph.direction.axis() == Axis::Vertical {
        if !can_retire {
            return Ok(raw_width);
        }
        let lanes_len = columns.len();
        let n = step.drawing.nodes.len();
        work.charge(
            lanes_len
                .checked_mul(4)
                .ok_or(crate::WorkError::ArithmeticOverflow)?,
        )?;
        let mut max_item = filled(lanes_len, 0.0_f64)?;
        let mut occupied = filled(lanes_len, false)?;
        let node_ranks = expanded.node_ranks(n);
        if node_ranks.len() == n && n > 0 {
            work.charge(
                n.checked_mul(4)
                    .ok_or(crate::WorkError::ArithmeticOverflow)?,
            )?;
            let mut rank_order = reserved(n)?;
            rank_order.extend(0..n);
            work.sort(&mut rank_order, |&a, &b| {
                node_ranks[a].cmp(&node_ranks[b]).then(a.cmp(&b))
            })?;
            let mut real_idx = filled(n, 0usize)?;
            let mut prev_rank = None;
            let mut next_real = 0usize;
            for v in rank_order {
                work.visit(1)?;
                let r = node_ranks[v];
                if prev_rank != Some(r) {
                    if prev_rank.is_some() {
                        next_real += 1;
                    }
                    prev_rank = Some(r);
                }
                real_idx[v] = next_real;
            }
            let mut entries = reserved(n)?;
            for (slot, rect) in step.drawing.nodes.iter().enumerate() {
                work.visit(1)?;
                let lane = owners[slot];
                occupied[lane] = true;
                entries.push((
                    lane,
                    real_idx[slot],
                    finite(rect.width + ctx.options.spacing.node)?,
                ));
            }
            work.charge_sort(entries.len())?;
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
            let mut cells: Vec<(usize, usize, f64)> = reserved(n)?;
            for (lane, rank, width) in entries {
                work.visit(1)?;
                if let Some(last) = cells.last_mut()
                    && last.0 == lane
                    && last.1 == rank
                {
                    last.2 = finite(last.2 + width)?;
                } else {
                    cells.push((lane, rank, width));
                }
            }
            let mut lane_range = filled(lanes_len, (0usize, 0usize))?;
            let mut idx = 0usize;
            while idx < cells.len() {
                work.visit(1)?;
                let lane = cells[idx].0;
                let start = idx;
                while idx < cells.len() && cells[idx].0 == lane {
                    work.visit(1)?;
                    idx += 1;
                }
                lane_range[lane] = (start, idx);
            }
            // Only forward same-lane edges necessarily keep their real-rank waypoints.
            // Accepted reverse edges can retire their chains, and their side rails are optional.
            let mut multi_labels: Vec<(usize, usize, usize, f64)> = Vec::new();
            if step.drawing.stats.direct_fallback_edges == 0 {
                let mut dummy_delta = filled(cells.len() + 1, 0_i64)?;
                let chain_edges = expanded.chain_edges();
                let direct_chains = expanded.direct_chains();
                for (&edge_id, &direct) in chain_edges.iter().zip(direct_chains) {
                    work.visit(1)?;
                    if direct || step.drawing.edges[edge_id as usize].reversed_for_ranking {
                        continue;
                    }
                    let Some(spec) = graph.edges.get(edge_id as usize) else {
                        continue;
                    };
                    let (crate::Endpoint::Node(s), crate::Endpoint::Node(t)) =
                        (spec.source, spec.target)
                    else {
                        continue;
                    };
                    let (s, t) = (s.0 as usize, t.0 as usize);
                    if s >= n || t >= n || s == t || owners[s] != owners[t] {
                        continue;
                    }
                    let lane = owners[s];
                    let (r_lo, r_hi) = (real_idx[s].min(real_idx[t]), real_idx[s].max(real_idx[t]));
                    if r_hi <= r_lo + 1 {
                        continue;
                    }
                    let (start, end) = lane_range[lane];
                    let slice = &cells[start..end];
                    work.visit(2 * (slice.len().max(1).ilog2() as usize + 1))?;
                    let lo = slice.partition_point(|c| c.1 <= r_lo);
                    let hi = slice.partition_point(|c| c.1 < r_hi);
                    if lo < hi {
                        dummy_delta[start + lo] += 1;
                        dummy_delta[start + hi] -= 1;
                    }
                    if let Some(lbl) = spec.label {
                        let interior_real = r_hi - r_lo - 1;
                        if interior_real == 1 {
                            if lo < hi && slice[lo].1 == r_lo + 1 {
                                cells[start + lo].2 = finite(cells[start + lo].2 + lbl.width)?;
                            } else {
                                max_item[lane] = max_item[lane]
                                    .max(finite(lbl.width + ctx.options.spacing.edge)?);
                            }
                        } else if hi - lo == interior_real {
                            push(&mut multi_labels, (lane, start + lo, start + hi, lbl.width))?;
                        } else {
                            max_item[lane] =
                                max_item[lane].max(finite(lbl.width + ctx.options.spacing.edge)?);
                        }
                    }
                }
                for &(start, end) in &lane_range {
                    let mut count = 0_i64;
                    for pos in start..end {
                        work.visit(1)?;
                        count += dummy_delta[pos];
                        if count > 0 {
                            cells[pos].2 =
                                finite(cells[pos].2 + count as f64 * ctx.options.spacing.edge)?;
                        }
                    }
                }
            }
            for &(lane, _, width) in &cells {
                work.visit(1)?;
                max_item[lane] = max_item[lane].max(width);
            }
            for (lane, lo, hi, lbl_w) in multi_labels {
                let mut best = f64::INFINITY;
                for cell in &cells[lo..hi] {
                    work.visit(1)?;
                    best = best.min(finite(cell.2 + lbl_w)?);
                }
                if best.is_finite() {
                    max_item[lane] = max_item[lane].max(best);
                }
            }
        } else {
            for (slot, rect) in step.drawing.nodes.iter().enumerate() {
                work.visit(1)?;
                let lane = owners[slot];
                occupied[lane] = true;
                max_item[lane] = max_item[lane].max(finite(rect.width + ctx.options.spacing.node)?);
            }
        }
        let mut floor = 0.0_f64;
        for (lane, col) in columns.iter().enumerate() {
            work.visit(1)?;
            let item_w = if occupied[lane] {
                finite(max_item[lane] + col.padding[0] + col.padding[1])?
            } else {
                0.0
            };
            floor = finite(floor + col.min_width.max(item_w))?;
        }
        return Ok(floor.min(raw_width));
    }
    let (mut before, mut after, mut min_depth) = (0.0_f64, 0.0_f64, 1.0_f64);
    for s in shells {
        work.visit(1)?;
        before = before.max(s.padding[axes.start as usize]);
        after = after.max(s.padding[axes.finish as usize]);
        min_depth = min_depth.max(depth(axes.start, s.min));
    }
    if !can_retire {
        let max_shrink = compact::max_shrink(openings, work)?;
        return Ok(finite(raw_width - max_shrink)?
            .max(min_depth)
            .min(raw_width));
    }
    let n = step.drawing.nodes.len();
    if n == 0 {
        return Ok(min_depth.min(raw_width));
    }
    let edge_cap = graph
        .edges
        .len()
        .checked_add(graph.rank_constraints.len())
        .ok_or(crate::WorkError::ArithmeticOverflow)?;
    work.charge(
        n.checked_mul(3)
            .and_then(|v| v.checked_add(edge_cap))
            .ok_or(crate::WorkError::ArithmeticOverflow)?,
    )?;
    let mut order = reserved(n)?;
    order.extend(0..n);
    let forward = axes.start == Side::Left;
    work.sort(&mut order, |&a, &b| {
        let ord = step.drawing.nodes[a]
            .center()
            .x
            .total_cmp(&step.drawing.nodes[b].center().x);
        (if forward { ord } else { ord.reverse() }).then(a.cmp(&b))
    })?;
    let mut pos = filled(n, 0usize)?;
    for (rank_pos, &v) in order.iter().enumerate() {
        work.visit(1)?;
        pos[v] = rank_pos;
    }
    let mut edges = reserved(edge_cap)?;
    for (e, geom) in graph.edges.iter().zip(&step.drawing.edges) {
        work.visit(1)?;
        let (crate::Endpoint::Node(s), crate::Endpoint::Node(t)) = (e.source, e.target) else {
            continue;
        };
        let (from, to) = if geom.reversed_for_ranking {
            (t.0 as usize, s.0 as usize)
        } else {
            (s.0 as usize, t.0 as usize)
        };
        if from < n && to < n && pos[from] < pos[to] {
            edges.push((from, to));
        }
    }
    for c in &graph.rank_constraints {
        work.visit(1)?;
        if c.min_rank_span > 0
            && let (crate::Endpoint::Node(s), crate::Endpoint::Node(t)) = (c.source, c.target)
        {
            let (from, to) = (s.0 as usize, t.0 as usize);
            if from < n && to < n && pos[from] < pos[to] {
                edges.push((from, to));
            }
        }
    }
    work.charge_sort(edges.len())?;
    edges.sort_unstable_by_key(|&(a, _)| pos[a]);
    let mut dp = reserved(n)?;
    for rect in &step.drawing.nodes {
        work.visit(1)?;
        dp.push(rect.width);
    }
    for (from, to) in edges {
        work.visit(1)?;
        let cand = finite(dp[from] + ctx.options.spacing.rank + step.drawing.nodes[to].width)?;
        dp[to] = dp[to].max(cand);
    }
    let chain = dp.into_iter().fold(0.0_f64, f64::max);
    Ok(finite(chain + before + after)?
        .max(min_depth)
        .min(raw_width))
}

pub(super) fn finish_pending(
    pending: PendingLanes,
    ctx: &Pass<'_>,
    frames: FrameView<'_>,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Frame> {
    let PendingLanes {
        width_floor: _,
        options,
        graph,
        mut trials,
        owners,
        axes,
        shells,
        columns,
        rank_order,
        rank_options,
        retained,
        drawing,
        rects,
        feedback,
        deferred,
        required_exits,
        openings,
        editor_choice: _,
    } = pending;
    let root_ctx = Pass {
        options: &options,
        ..*ctx
    };
    let margins = initial_margins(&columns, required_exits, work)?;
    let closed = route::ClosedLanes::new(root_ctx.graph, &owners, work)?;
    let lane_geom = route::Lanes {
        axes,
        owners: &owners,
        rects,
        feedback: &feedback,
    };
    let best = finish_attempt(
        &root_ctx,
        &graph,
        drawing,
        (lane_geom, &trials.shells, frames),
        AttemptInputs {
            wires: &mut trials.wires,
            topology: &trials.topology,
            custom: trials.custom,
            openings: Openings::Saved(openings),
            deferred: &deferred,
            required_exits,
            current_margins: &margins,
            closed: &closed,
            can_retry: options.strict_lane_routing || retained.is_some(),
        },
        work,
    )?;
    let run = LaneRun {
        ctx: &root_ctx,
        graph: &graph,
        owners: &owners,
        axes,
        shells: &shells,
        columns: &columns,
        rank_order: &rank_order,
        rank_options: &rank_options,
        closed: &closed,
        required_exits,
    };
    run.converge(
        best,
        &deferred,
        retained.as_ref(),
        frames,
        (expanded, &mut trials),
        work,
    )
}

pub(super) fn root(
    ctx: &Pass<'_>,
    membership: &LaneMembership,
    graph: Graph,
    frames: FrameView<'_>,
    mut wires: Vec<Wire>,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<LaneRoot> {
    let items = &ctx.hierarchy.levels[ctx.graph.groups.len()].items;
    work.charge(items.len() + ctx.graph.lane_order.len())?;
    let mut owners = reserved(items.len())?;
    owners.extend(items.iter().map(|&item| membership.item(ctx.graph, item)));
    let axes = Axes::new(graph.direction);
    let mut shells = reserved(ctx.graph.lane_order.len())?;
    for &id in &ctx.graph.lane_order {
        work.visit(1)?;
        let g = &ctx.graph.groups[id.0 as usize];
        if g.lane_boundary_only && g.title.is_some() {
            return Err(LayoutError::InvalidInput(
                "a boundary-only swimlane cannot have a title",
            ));
        }
        shells.push(Shell::new(g, axes));
    }
    let mut columns = reserved(shells.len())?;
    columns.extend(shells.iter().map(|s| s.column(axes)));
    let order = ColumnOrder::new(&columns, &owners, work)?;
    let closed = route::ClosedLanes::new(ctx.graph, &owners, work)?;
    choose_sides(
        &mut wires,
        &mut shells,
        (&owners, &closed),
        &order,
        axes,
        ctx.options,
        work,
    )?;
    for (col, sh) in columns.iter_mut().zip(&shells) {
        work.visit(1)?;
        *col = sh.column(axes);
    }
    work.charge(columns.len())?;
    let mut occupied = filled(columns.len(), false)?;
    for &o in &owners {
        work.visit(1)?;
        occupied[o] = true;
    }
    let rank_order = if columns
        .iter()
        .zip(&occupied)
        .any(|(c, &occ)| c.min_width > 0.0 && !occ)
    {
        let mut occ_cols = reserved(columns.len())?;
        for (&c, occ) in columns.iter().zip(occupied) {
            work.visit(1)?;
            occ_cols.push(Column {
                min_width: if occ { c.min_width } else { 0.0 },
                ..c
            });
        }
        ColumnOrder::new(&occ_cols, &owners, work)?
    } else {
        order
    };
    let mut rank_options = *ctx.options;
    rank_options.capture_node_ranks |=
        rank_options.compact_ranks || matches!(rank_options.width_policy, WidthPolicy::FitWidth(_));

    let mut required_exits = false;
    let deferred = if ctx.options.strict_lane_routing {
        let mut deferred = reserved(wires.len())?;
        for wire in &wires {
            work.visit(1)?;
            let requires_exit = !closed.for_wire(wire, &owners).is_empty();
            required_exits |= requires_exit;
            deferred.push(requires_exit);
        }
        deferred
    } else {
        filled(wires.len(), false)?
    };
    let margins = initial_margins(&columns, required_exits, work)?;
    let mut trials = LaneTrials::new(wires, graph.edges.len(), work)?;
    let run = LaneRun {
        ctx,
        graph: &graph,
        owners: &owners,
        axes,
        shells: &shells,
        columns: &columns,
        rank_order: &rank_order,
        rank_options: &rank_options,
        closed: &closed,
        required_exits,
    };
    let step = run
        .run_flat(
            expanded,
            &mut trials,
            (&deferred, &margins),
            (None, None),
            work,
        )?
        .expect("initial lane solve has no retained order");
    let retained = if graph.edges.len() <= 256 {
        Some(RetainedOrder::capture(expanded, graph.nodes.len(), work)?)
    } else {
        None
    };
    let mut saved_openings = None;
    if !trials.custom
        && let WidthPolicy::FitWidth(crate::FitWidthOptions { max_width, .. }) =
            ctx.options.width_policy
    {
        let mut raw_extent = Extent::new(step.drawing.bounds);
        for (&id, &(rect, title)) in ctx.graph.lane_order.iter().zip(&step.rects) {
            work.visit(1)?;
            raw_extent.include(rect)?;
            if let (Some(c), Some(sz)) = (title, ctx.graph.groups[id.0 as usize].title) {
                raw_extent.include(centered(c, sz))?;
            }
        }
        let raw_width = finite(raw_extent.high.x - raw_extent.low.x)?;
        if raw_width > max_width {
            let openings = if ctx.options.compact_ranks
                && step.drawing.nodes.len() >= 2
                && ctx.options.spacing.rank > 0.0
            {
                compact::openings(
                    &step.drawing,
                    expanded,
                    axes,
                    ctx.options.spacing.rank,
                    work,
                )?
            } else {
                Vec::new()
            };
            let width_floor = min_width_floor(
                ctx,
                &graph,
                &trials.wires,
                &owners,
                axes,
                &shells,
                &columns,
                &step,
                expanded,
                &openings,
                retained.is_some(),
                raw_width,
                work,
            )?;
            if width_floor > max_width {
                return Ok(LaneRoot::Pending(PendingBox::try_new(
                    PendingLanes {
                        width_floor,
                        options: *ctx.options,
                        graph,
                        trials,
                        owners,
                        axes,
                        shells,
                        columns,
                        rank_order,
                        rank_options,
                        retained,
                        drawing: step.drawing,
                        rects: step.rects,
                        feedback: step.feedback,
                        deferred,
                        required_exits,
                        openings,
                        editor_choice: false,
                    },
                    work,
                )?));
            }
            saved_openings = Some(openings);
        }
    }
    let lane_geom = route::Lanes {
        axes,
        owners: &owners,
        rects: step.rects,
        feedback: &step.feedback,
    };
    let best = finish_attempt(
        ctx,
        &graph,
        step.drawing,
        (lane_geom, &trials.shells, frames),
        AttemptInputs {
            wires: &mut trials.wires,
            topology: &trials.topology,
            custom: trials.custom,
            openings: match saved_openings {
                Some(gaps) => Openings::Saved(gaps),
                None => Openings::Expanded(expanded),
            },
            deferred: &deferred,
            required_exits,
            current_margins: &margins,
            closed: &closed,
            can_retry: ctx.options.strict_lane_routing || retained.is_some(),
        },
        work,
    )?;
    run.converge(
        best,
        &deferred,
        retained.as_ref(),
        frames,
        (expanded, &mut trials),
        work,
    )
    .map(LaneRoot::Completed)
}
