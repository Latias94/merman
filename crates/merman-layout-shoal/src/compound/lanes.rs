//! FitWidth-native swimlane layout with in-root `(plain, margins)` convergence.

mod compact;
mod route;
#[cfg(test)]
mod tests;

use super::Pass;
use super::hierarchy::LaneMembership;
use super::sides::flow_sides;
use super::solve::{
    Contact, End, Frame, SIDES, TITLE_CLEAR, Wire, across, adj_sides, centered, cross, depth, face,
    finite, fit_title, named, point, routes, towards, translated,
};
use crate::flat::{
    self, BoundaryRoutes, Expanded,
    lanes::{Column, ColumnOrder, OrderCache, OrderSource, RetainedOrder},
};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, Graph, GroupSpec, LayoutError, LayoutOutput, MarkerMetrics, Options, Point,
    PortSideHint, RankConstraint, Rect, Side, Size, WidthPolicy,
};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) struct PendingLanes {
    options: Options,
    graph: Graph,
    wires: Vec<Wire>,
    owners: Vec<usize>,
    axes: Axes,
    shells: Vec<Shell>,
    columns: Vec<Column>,
    rank_order: ColumnOrder,
    rank_options: Options,
    retained: Option<RetainedOrder>,
    round0_reversed: Vec<bool>,
    drawing: LayoutOutput,
    rects: Vec<(Rect, Option<Point>)>,
    shells_copy: Vec<Shell>,
    feedback: route::LaneReservations,
    trial_wires: Vec<Wire>,
    openings: Vec<compact::Gap>,
}

impl std::fmt::Debug for PendingLanes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingLanes").finish_non_exhaustive()
    }
}

const ROTATED_TITLE_MARGIN: f64 = 12.0;
const MAX_CONVERGE_ROUNDS: usize = 4;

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
    owners: &[usize],
    order: &ColumnOrder,
    axes: Axes,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let gap = options.spacing.edge.max(1.0);
    for wire in wires {
        work.visit(1)?;
        let markers = [wire.spec.start_marker, wire.spec.end_marker];
        let ends = wire.ends;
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
            let side = named(hint).unwrap_or(side);
            if let PortSideHint::FixedOffset { offset, .. } = hint {
                shells[index].keep_offset(side, offset)?;
            }
            let (room, peer) = (
                finite(markers[end].length + gap)?,
                finite(markers[1 - end].length + gap)?,
            );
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
            let inset = slots
                .iter()
                .fold(options.spacing.corner_clearance, |acc, s| {
                    let sp = &wires[s.wire].spec;
                    acc.max([sp.start_marker, sp.end_marker][s.end].width * 0.5)
                });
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
            fit_title::spread(
                slots,
                center - span,
                center + span,
                options.spacing.port_pitch,
                work,
            )?;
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
    marker: MarkerMetrics,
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
            let inset = options.spacing.corner_clearance.max(marker.width * 0.5);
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
    shells: &[(Rect, Option<Point>)],
    graph: &Graph,
    options: &Options,
    router: &mut BoundaryRoutes,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let mut blocked = Vec::new();
    for fixed in [true, false] {
        for (id, wire) in wires.iter_mut().enumerate() {
            work.visit(1)?;
            if wire.flat() {
                continue;
            }
            for (end, marker) in [wire.spec.start_marker, wire.spec.end_marker]
                .into_iter()
                .enumerate()
            {
                let public = wire.contacts[end].expect("shell wire contact");
                let mut contact = travel(wire, end);
                if movable_span(
                    wire.ends[end],
                    public.side,
                    marker,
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
                    let lat = adj_sides(public.side);
                    let len = if matches!(
                        term,
                        End::Item {
                            child: None,
                            hint: PortSideHint::Auto,
                            ..
                        }
                    ) {
                        4
                    } else {
                        1
                    };
                    let sides = [public.side, lat[0], lat[1], routes::opposite(public.side)];
                    for &side in &sides[..len] {
                        let Some((rect, span)) =
                            movable_span(term, side, marker, nodes, shells, graph, options)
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
                            marker,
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
                        } else if marker.length > 0.0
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
                        break;
                    }
                }
                router.reserve_lead(id as u32, (contact.at, contact.side), marker, work)?;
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
    all_deferred_kept: bool,
}

enum Openings<'a> {
    Expanded(&'a Expanded),
    Saved(Vec<compact::Gap>),
}

struct AttemptInputs<'a> {
    wires: Vec<Wire>,
    openings: Openings<'a>,
    deferred: &'a [bool],
    deferred_reversed: &'a [bool],
    current_margins: &'a [[f64; 2]],
    can_retry: bool,
}

fn finish_attempt(
    ctx: &Pass<'_>,
    graph: &Graph,
    mut drawing: LayoutOutput,
    (mut lane_geometry, lane_shells, frames): (route::Lanes<'_>, &[Shell], &[Option<Rc<Frame>>]),
    inputs: AttemptInputs<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Attempt> {
    let AttemptInputs {
        mut wires,
        openings,
        deferred,
        deferred_reversed,
        current_margins,
        can_retry,
    } = inputs;
    let options = ctx.options;
    let shells = &lane_geometry.rects;
    let mut local = std::mem::take(&mut drawing.edges).into_iter();
    let custom = wires.iter().any(|w| !w.flat());
    for (id, w) in wires.iter_mut().enumerate() {
        work.visit(1)?;
        if !w.flat() {
            continue;
        }
        if deferred.get(id).copied().unwrap_or(false) {
            let [a, b] = route::items(w, graph).expect("deferred lane wires connect two items");
            let rev = deferred_reversed.get(id).copied().unwrap_or(false);
            if rev {
                drawing.stats.reversed_edges = drawing.stats.reversed_edges.saturating_add(1);
            }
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
            let s = placeholder_contact(a, w.ends[0].port(), default_s)?;
            let t = placeholder_contact(b, w.ends[1].port(), default_t)?;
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
            w.route = local.next();
        }
    }
    fit_title::items(&mut wires, graph, &drawing.nodes, options, work)?;
    let mut router = BoundaryRoutes::new();
    if custom {
        for (&id, &(_, title)) in ctx.graph.lane_order.iter().zip(shells) {
            work.visit(1)?;
            if let (Some(c), Some(sz)) = (title, ctx.graph.groups[id.0 as usize].title) {
                router.obstacle(centered(c, sz), work)?;
            }
        }
        shell_contacts(&mut wires, shells, options, work)?;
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
            if custom && !deferred.get(id).copied().unwrap_or(false) {
                router.record(id as u32, edge, &w.spec, work)?;
            }
        }
    }
    if custom {
        reserve_shell_leads(
            &mut wires,
            &drawing.nodes,
            shells,
            graph,
            options,
            &mut router,
            work,
        )?;
    }
    for (id, w) in wires.iter_mut().enumerate() {
        work.visit(1)?;
        if w.route.is_none() {
            let contacts = [travel(w, 0), travel(w, 1)].map(|p| (p.at, p.side));
            let mut edge = router.draw(id as u32, &w.spec, contacts, options, work)?;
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
        (
            &mut wires,
            deferred,
            current_margins,
            allow_outer,
            can_retry,
        ),
        work,
    )?;
    let all_deferred_kept = deferred
        .iter()
        .enumerate()
        .all(|(id, &req)| !req || handoffs.accepted.get(id).copied().unwrap_or(false));
    if !all_deferred_kept {
        return Ok(Attempt {
            frame: Frame {
                bounds: drawing.bounds,
                items: Vec::new(),
                item_ranks: drawing.node_ranks,
                title: None,
                legs: Vec::new(),
                ports: Vec::new(),
                stats: drawing.stats,
                lane_shells: Vec::new(),
                editor_choice: false,
                pending_lanes: RefCell::new(None),
            },
            accepted: handoffs.accepted,
            used_margins: handoffs.used_margins,
            all_deferred_kept: false,
        });
    }
    route::align(
        ctx,
        graph,
        &mut drawing.nodes,
        (&lane_geometry, lane_shells, frames),
        &mut wires,
        work,
    )?;
    handoffs.reserve_rails(&mut lane_geometry)?;
    if options.compact_ranks {
        match openings {
            Openings::Expanded(ranks) => {
                compact::close(
                    &mut drawing,
                    &mut wires,
                    &mut lane_geometry,
                    ranks,
                    ctx,
                    work,
                )?;
            }
            Openings::Saved(gaps) => {
                compact::close_with_openings(
                    &mut drawing,
                    &mut wires,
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
    for mut w in wires {
        work.visit(1)?;
        for r in w.label_rects().into_iter().flatten() {
            extent.include(r)?;
        }
        let edge = w.route.take().expect("resolved lane route");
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
                extent.include(routes::marker_rect(travel(&w, end), m))?;
            }
        }
        legs.push(edge);
    }
    let mut frame = Frame {
        bounds: drawing.bounds,
        items: drawing.nodes,
        item_ranks: drawing.node_ranks,
        title: None,
        legs,
        ports: Vec::new(),
        stats: drawing.stats,
        lane_shells: lane_geometry.rects,
        editor_choice: false,
        pending_lanes: RefCell::new(None),
    };
    extent.normalize(&mut frame, work)?;
    Ok(Attempt {
        frame,
        accepted: handoffs.accepted,
        used_margins: handoffs.used_margins,
        all_deferred_kept,
    })
}

struct LaneRun<'a> {
    ctx: &'a Pass<'a>,
    graph: &'a Graph,
    wires: &'a [Wire],
    owners: &'a [usize],
    axes: Axes,
    shells: &'a [Shell],
    columns: &'a [Column],
    rank_order: &'a ColumnOrder,
    rank_options: &'a Options,
    round0_reversed: &'a [bool],
}

struct FlatStep {
    drawing: LayoutOutput,
    rects: Vec<(Rect, Option<Point>)>,
    shells_copy: Vec<Shell>,
    feedback: route::LaneReservations,
    trial_wires: Vec<Wire>,
}

impl LaneRun<'_> {
    fn run_flat(
        &self,
        expanded: &mut Expanded,
        deferred: &[bool],
        margins: &[[f64; 2]],
        retained: Option<&RetainedOrder>,
        converge_cache: Option<&mut OrderCache>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<FlatStep>> {
        let (graph, wires, shells, columns, axes) =
            (self.graph, self.wires, self.shells, self.columns, self.axes);
        work.charge(wires.len() + shells.len() + columns.len() + graph.edges.len())?;
        let (mut trial_wires, mut flat) = (reserved(wires.len())?, reserved(graph.edges.len())?);
        for (id, w) in wires.iter().enumerate() {
            if w.flat() {
                flat.push(deferred.get(id).copied().unwrap_or(false));
            }
            trial_wires.push(Wire {
                ends: w.ends,
                spec: w.spec,
                route: None,
                contacts: [None; 2],
            });
        }
        let mut shells_copy = reserved(shells.len())?;
        shells_copy.extend_from_slice(shells);
        for (sh, &[lo, hi]) in shells_copy.iter_mut().zip(margins) {
            if lo > 0.0 {
                sh.reserve(axes.cross[0], lo);
            }
            if hi > 0.0 {
                sh.reserve(axes.cross[1], hi);
            }
        }
        let mut cols_copy = reserved(columns.len())?;
        cols_copy.extend(shells_copy.iter().map(|s| s.column(axes)));
        let has_deferred = flat.contains(&true);
        let mut cache = self
            .ctx
            .lane_order_cache
            .filter(|_| {
                matches!(self.ctx.options.width_policy, WidthPolicy::FitWidth { .. })
                    && !has_deferred
            })
            .and_then(|c| c.try_borrow_mut().ok());
        let source = if has_deferred {
            match converge_cache {
                Some(c) => OrderSource::Cached(c),
                None => OrderSource::Fresh,
            }
        } else {
            match (retained, cache.as_deref_mut()) {
                (Some(r), _) => OrderSource::Retained(r),
                (None, Some(c)) => OrderSource::Cached(c),
                (None, None) => OrderSource::Fresh,
            }
        };
        let trial_graph;
        let (run_graph, run_deferred): (&Graph, &[bool]) = if has_deferred {
            let constraint_cap = graph
                .rank_constraints
                .len()
                .checked_add(graph.edges.len())
                .ok_or(crate::WorkError::ArithmeticOverflow)?;
            work.charge(graph.nodes.len() + graph.edges.len() + constraint_cap)?;
            let mut nodes = reserved(graph.nodes.len())?;
            nodes.extend_from_slice(&graph.nodes);
            let mut edges = reserved(graph.edges.len())?;
            let mut rank_constraints = reserved(constraint_cap)?;
            rank_constraints.extend_from_slice(&graph.rank_constraints);
            let mut graph_edges = graph.edges.iter();
            for (id, w) in wires.iter().enumerate() {
                work.visit(1)?;
                if !w.flat() {
                    continue;
                }
                let e = *graph_edges
                    .next()
                    .expect("flat lane wires match graph edges");
                if deferred.get(id).copied().unwrap_or(false) {
                    // Replace deferred cross-lane edges with oriented rank constraints so
                    // `flat::extras` does not build unused orthogonal visibility graphs for
                    // routes that `route::improve` will immediately replace.
                    let (from, to) = if self.round0_reversed.get(id).copied().unwrap_or(false) {
                        (e.target, e.source)
                    } else {
                        (e.source, e.target)
                    };
                    rank_constraints.push(RankConstraint::new(from, to, e.min_rank_span));
                } else {
                    edges.push(e);
                }
            }
            trial_graph = Graph {
                direction: graph.direction,
                nodes,
                groups: Vec::new(),
                lane_order: Vec::new(),
                edges,
                rank_constraints,
            };
            (&trial_graph, &[])
        } else {
            (graph, &flat)
        };
        let (drawing, placed, feedback) = match flat::lanes::run(
            run_graph,
            self.rank_options,
            expanded,
            self.owners,
            (&mut cols_copy, self.rank_order, run_deferred, source),
            |placement, cols, work| {
                let (fb, widened) = route::reserve_feedback(
                    placement,
                    graph,
                    (&trial_wires, deferred, self.owners),
                    &mut shells_copy,
                    self.ctx.options,
                    work,
                )?;
                if widened {
                    for (col, sh) in cols.iter_mut().zip(&shells_copy) {
                        work.visit(1)?;
                        *col = sh.column(axes);
                    }
                }
                Ok((fb, widened))
            },
            work,
        ) {
            Ok(res) => res,
            Err(flat::NO_CORRIDOR) if retained.is_some() => return Ok(None),
            Err(LayoutError::InvalidInput(_)) if has_deferred => return Ok(None),
            Err(err) => return Err(err),
        };
        let rects = shell_rects(&shells_copy, &placed, drawing.bounds, axes, work)?;
        Ok(Some(FlatStep {
            drawing,
            rects,
            shells_copy,
            feedback,
            trial_wires,
        }))
    }

    fn run_once(
        &self,
        frames: &[Option<Rc<Frame>>],
        expanded: &mut Expanded,
        (deferred, margins, can_retry): (&[bool], &[[f64; 2]], bool),
        retained: Option<&RetainedOrder>,
        converge_cache: Option<&mut OrderCache>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Attempt>> {
        let Some(step) =
            self.run_flat(expanded, deferred, margins, retained, converge_cache, work)?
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
            (lane_geom, &step.shells_copy, frames),
            AttemptInputs {
                wires: step.trial_wires,
                openings: Openings::Expanded(expanded),
                deferred,
                deferred_reversed: self.round0_reversed,
                current_margins: margins,
                can_retry,
            },
            work,
        ) {
            Ok(attempt) => Ok(Some(attempt)),
            Err(flat::NO_CORRIDOR) if retained.is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn converge(
        &self,
        mut best: Attempt,
        retained: Option<&RetainedOrder>,
        frames: &[Option<Rc<Frame>>],
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Frame> {
        let (mut plain, mut margins) = (
            filled(self.wires.len(), false)?,
            filled(self.shells.len(), [0.0_f64; 2])?,
        );
        let mut converge_cache = OrderCache::default();
        let fit_width = matches!(self.ctx.options.width_policy, WidthPolicy::FitWidth { .. });
        let retire_set = |attempt: &Attempt, work: &mut Work<'_>| -> LayoutResult<Vec<bool>> {
            let mut next = filled(self.wires.len(), false)?;
            if (self.ctx.options.compact_ranks || fit_width) && !attempt.accepted.is_empty() {
                for (id, w) in self.wires.iter().enumerate() {
                    work.visit(1)?;
                    if w.flat()
                        && w.ends.iter().all(|end| named(end.port()).is_none())
                        && route::items(w, self.graph).is_some_and(|[a, b]| {
                            self.owners[a] != self.owners[b]
                                && ((fit_width && w.spec.label.is_some())
                                    || (self.ctx.options.compact_ranks
                                        && (w.spec.label.is_some()
                                            || (attempt.frame.stats.dummy_nodes > 0
                                                && attempt.frame.item_ranks[a]
                                                    .abs_diff(attempt.frame.item_ranks[b])
                                                    > 1))))
                        })
                    {
                        next[id] = attempt.accepted.get(id).copied().unwrap_or(false);
                    }
                }
            }
            Ok(next)
        };
        let mut req_margins = reserved(best.used_margins.len())?;
        req_margins.extend_from_slice(&best.used_margins);
        let max_extra = MAX_CONVERGE_ROUNDS.saturating_sub(1);
        for round in 0..max_extra {
            if retained.is_none() {
                break;
            }
            let can_retry = round + 1 < max_extra;
            let next_plain = retire_set(&best, work)?;
            let mut next_margins = reserved(req_margins.len())?;
            next_margins.extend_from_slice(&req_margins);
            if next_plain == plain && next_margins == margins {
                break;
            }
            let Some(cand) = self.run_once(
                frames,
                expanded,
                (&next_plain, &next_margins, can_retry),
                retained,
                Some(&mut converge_cache),
                work,
            )?
            else {
                break;
            };
            let count = |a: &Attempt| a.accepted.iter().filter(|&&ok| ok).count();
            let better = |c: &Attempt, b: &Attempt| {
                count(c) > count(b)
                    || (count(c) == count(b)
                        && c.frame.bounds.width <= b.frame.bounds.width
                        && c.frame.bounds.height <= b.frame.bounds.height)
            };
            let grew = |used: &[[f64; 2]], cur: &[[f64; 2]]| {
                used.iter()
                    .zip(cur)
                    .any(|(u, c)| u[0] > c[0] || u[1] > c[1])
            };
            if cand.all_deferred_kept {
                if better(&cand, &best) {
                    req_margins.clear();
                    req_margins.extend_from_slice(&cand.used_margins);
                    (best, plain, margins) = (cand, next_plain, next_margins);
                    continue;
                }
                if grew(&cand.used_margins, &next_margins) {
                    for (r, (u, c)) in req_margins
                        .iter_mut()
                        .zip(cand.used_margins.iter().zip(&next_margins))
                    {
                        r[0] = u[0].max(c[0]);
                        r[1] = u[1].max(c[1]);
                    }
                    margins = next_margins;
                    continue;
                }
                break;
            }
            if grew(&cand.used_margins, &next_margins) {
                for (r, (u, c)) in req_margins
                    .iter_mut()
                    .zip(cand.used_margins.iter().zip(&next_margins))
                {
                    r[0] = u[0].max(c[0]);
                    r[1] = u[1].max(c[1]);
                }
                margins = next_margins;
                continue;
            }
            let retry_plain = retire_set(&cand, work)?;
            if retry_plain != next_plain
                && (retry_plain != plain || next_margins != margins)
                && let Some(retry) = self.run_once(
                    frames,
                    expanded,
                    (&retry_plain, &next_margins, can_retry),
                    retained,
                    Some(&mut converge_cache),
                    work,
                )?
                && retry.all_deferred_kept
                && better(&retry, &best)
            {
                req_margins.clear();
                req_margins.extend_from_slice(&retry.used_margins);
                (best, plain, margins) = (retry, retry_plain, next_margins);
                continue;
            }
            break;
        }
        Ok(best.frame)
    }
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
    round0_reversed: &[bool],
    step: &FlatStep,
    openings: &[compact::Gap],
    retained: bool,
    raw_width: f64,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    let has_ranks = step.drawing.node_ranks.len() == graph.nodes.len();
    let can_retire = retained && {
        let mut any = false;
        for w in wires {
            work.visit(1)?;
            if w.flat()
                && w.ends.iter().all(|end| named(end.port()).is_none())
                && route::items(w, graph).is_some_and(|[a, b]| {
                    owners[a] != owners[b]
                        && (w.spec.label.is_some()
                            || (ctx.options.compact_ranks
                                && step.drawing.stats.dummy_nodes > 0
                                && has_ranks
                                && step.drawing.node_ranks[a].abs_diff(step.drawing.node_ranks[b])
                                    > 1))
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
        work.charge(columns.len())?;
        let mut max_item = filled(columns.len(), 0.0_f64)?;
        let mut occupied = filled(columns.len(), false)?;
        for (slot, rect) in step.drawing.nodes.iter().enumerate() {
            work.visit(1)?;
            let lane = owners[slot];
            occupied[lane] = true;
            max_item[lane] = max_item[lane].max(finite(rect.width + ctx.options.spacing.node)?);
        }
        let min_stem = route::runway(0.0, &ctx.options.spacing)?;
        let mut floor = 0.0_f64;
        for (lane, (col, shell)) in columns.iter().zip(&step.shells_copy).enumerate() {
            work.visit(1)?;
            let sc = shell.column(axes);
            let base_pad = finite(col.padding[0] + col.padding[1])?;
            // Same-lane feedback rails are never retired by `converge()`. Even if rails split
            // across both walls in a later round, each wall pays at least `min_stem`, so total
            // padding is unconditionally bounded below by `wide + min(b0, b1, min_stem)`.
            let min_pad = if sc.padding == col.padding {
                base_pad
            } else {
                let wide = sc.padding[0].max(sc.padding[1]);
                let base_min = col.padding[0].min(col.padding[1]);
                base_pad.max(finite(wide + base_min.min(min_stem))?)
            };
            let item_w = if occupied[lane] {
                finite(max_item[lane] + min_pad)?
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
    let mut flat_edges = graph.edges.iter();
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if !w.flat() {
            continue;
        }
        let e = *flat_edges
            .next()
            .expect("flat lane wires match graph edges");
        let (crate::Endpoint::Node(s), crate::Endpoint::Node(t)) = (e.source, e.target) else {
            continue;
        };
        let (from, to) = if round0_reversed.get(id).copied().unwrap_or(false) {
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
    frames: &[Option<Rc<Frame>>],
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Frame> {
    let PendingLanes {
        options,
        graph,
        wires,
        owners,
        axes,
        shells,
        columns,
        rank_order,
        rank_options,
        retained,
        round0_reversed,
        drawing,
        rects,
        shells_copy,
        feedback,
        trial_wires,
        openings,
    } = pending;
    let root_ctx = Pass {
        options: &options,
        ..*ctx
    };
    let plain = filled(wires.len(), false)?;
    let margins = filled(shells.len(), [0.0_f64; 2])?;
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
        (lane_geom, &shells_copy, frames),
        AttemptInputs {
            wires: trial_wires,
            openings: Openings::Saved(openings),
            deferred: &plain,
            deferred_reversed: &round0_reversed,
            current_margins: &margins,
            can_retry: retained.is_some(),
        },
        work,
    )?;
    let run = LaneRun {
        ctx: &root_ctx,
        graph: &graph,
        wires: &wires,
        owners: &owners,
        axes,
        shells: &shells,
        columns: &columns,
        rank_order: &rank_order,
        rank_options: &rank_options,
        round0_reversed: &round0_reversed,
    };
    run.converge(best, retained.as_ref(), frames, expanded, work)
}

pub(super) fn root(
    ctx: &Pass<'_>,
    membership: &LaneMembership,
    graph: Graph,
    frames: &[Option<Rc<Frame>>],
    mut wires: Vec<Wire>,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Frame> {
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
    choose_sides(
        &mut wires,
        &mut shells,
        &owners,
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
    rank_options.capture_node_ranks |= rank_options.compact_ranks;

    let (plain, margins) = (
        filled(wires.len(), false)?,
        filled(shells.len(), [0.0_f64; 2])?,
    );
    let step = {
        let run = LaneRun {
            ctx,
            graph: &graph,
            wires: &wires,
            owners: &owners,
            axes,
            shells: &shells,
            columns: &columns,
            rank_order: &rank_order,
            rank_options: &rank_options,
            round0_reversed: &plain,
        };
        run.run_flat(expanded, &plain, &margins, None, None, work)?
            .ok_or(LayoutError::InvalidInput("swimlane root did not resolve"))?
    };
    let mut round0_reversed = filled(wires.len(), false)?;
    let mut r0_edges = step.drawing.edges.iter();
    for (id, w) in wires.iter().enumerate() {
        work.visit(1)?;
        if w.flat()
            && let Some(e) = r0_edges.next()
        {
            round0_reversed[id] = e.reversed_for_ranking;
        }
    }
    let retained = if graph.edges.len() <= 256 {
        Some(RetainedOrder::capture(expanded, graph.nodes.len(), work)?)
    } else {
        None
    };
    let custom = wires.iter().any(|w| !w.flat());
    let mut saved_openings = None;
    if !custom && let WidthPolicy::FitWidth { max_width, .. } = ctx.options.width_policy {
        let mut raw_extent = Extent::new(step.drawing.bounds);
        for (&id, &(rect, title)) in ctx.graph.lane_order.iter().zip(&step.rects) {
            work.visit(1)?;
            raw_extent.include(rect)?;
            if let (Some(c), Some(sz)) = (title, ctx.graph.groups[id.0 as usize].title) {
                raw_extent.include(centered(c, sz))?;
            }
        }
        let raw_width = finite(raw_extent.high.x - raw_extent.low.x)?;
        let raw_height = finite(raw_extent.high.y - raw_extent.low.y)?;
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
                &wires,
                &owners,
                axes,
                &shells,
                &columns,
                &round0_reversed,
                &step,
                &openings,
                retained.is_some(),
                raw_width,
                work,
            )?;
            if width_floor > max_width {
                let stats = step.drawing.stats;
                return Ok(Frame {
                    bounds: Size {
                        width: raw_width,
                        height: raw_height,
                    },
                    items: Vec::new(),
                    item_ranks: Vec::new(),
                    title: None,
                    legs: Vec::new(),
                    ports: Vec::new(),
                    stats,
                    lane_shells: Vec::new(),
                    editor_choice: false,
                    pending_lanes: RefCell::new(Some(PendingLanes {
                        options: *ctx.options,
                        graph,
                        wires,
                        owners,
                        axes,
                        shells,
                        columns,
                        rank_order,
                        rank_options,
                        retained,
                        round0_reversed,
                        drawing: step.drawing,
                        rects: step.rects,
                        shells_copy: step.shells_copy,
                        feedback: step.feedback,
                        trial_wires: step.trial_wires,
                        openings,
                    })),
                });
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
        (lane_geom, &step.shells_copy, frames),
        AttemptInputs {
            wires: step.trial_wires,
            openings: match saved_openings {
                Some(gaps) => Openings::Saved(gaps),
                None => Openings::Expanded(expanded),
            },
            deferred: &plain,
            deferred_reversed: &round0_reversed,
            current_margins: &margins,
            can_retry: retained.is_some(),
        },
        work,
    )?;
    let run = LaneRun {
        ctx,
        graph: &graph,
        wires: &wires,
        owners: &owners,
        axes,
        shells: &shells,
        columns: &columns,
        rank_order: &rank_order,
        rank_options: &rank_options,
        round0_reversed: &round0_reversed,
    };
    run.converge(best, retained.as_ref(), frames, expanded, work)
}
