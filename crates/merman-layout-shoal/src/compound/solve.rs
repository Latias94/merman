mod arena;
pub(super) mod fit_title;
pub(super) mod routes;
#[cfg(test)]
mod tests;

use super::Pass;
use super::hierarchy::Terminal;
use super::sides::flow_sides;
use crate::flat::{self, BoundaryRank, Expanded};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, EdgeGeometry, EdgeSpec, Endpoint, Graph, GroupId, LayoutDetail, LayoutError, LayoutStats,
    NodeId, NodeSpec, PackingPolicy, Point, PortSideHint, RankPolicy, Rect, RoutePoint, Side, Size,
    TitlePosition, WidthPolicy, WorkError,
};
pub(super) use arena::{FrameArena, FrameId, FrameView};

const MAX_MEMO_PER_LEVEL: usize = 4;
const MAX_MEMO_NODES: usize = 256;
pub(super) const SIDES: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];
pub(super) const TITLE_CLEAR: f64 = 10.0;
const NESTED_LANE_TITLE_CLEAR: f64 = 12.0;

#[derive(Debug)]
pub(super) struct Frame {
    pub(super) bounds: Size,
    pub(super) items: Vec<Rect>,
    pub(super) item_ranks: Vec<u32>,
    pub(super) title: Option<PlacedTitle>,
    pub(super) legs: Vec<EdgeGeometry>,
    pub(super) ports: Vec<Point>,
    pub(super) stats: LayoutStats,
    pub(super) lane_shells: Vec<(Rect, Option<Point>)>,
    pub(super) editor_choice: bool,
}

#[derive(Debug)]
pub(super) struct PlacedTitle {
    pub(super) center: Point,
    pub(super) struck: bool,
}

struct MemoEntry {
    key: Vec<u64>,
    frame: FrameId,
    max_dummies: usize,
    dummy_nodes: usize,
    hit_dummy_cap: bool,
}

#[derive(Default)]
pub(super) struct LevelMemo {
    buckets: Vec<Vec<MemoEntry>>,
    key_buffer: Vec<u64>,
    pub(super) arena: FrameArena,
}

impl LevelMemo {
    pub(super) fn new(levels: usize) -> LayoutResult<Self> {
        let mut buckets = reserved(levels)?;
        buckets.resize_with(levels, Vec::new);
        Ok(Self {
            buckets,
            key_buffer: Vec::new(),
            arena: FrameArena::default(),
        })
    }

    pub(super) fn get(
        &self,
        level: usize,
        key: &[u64],
        max_dummies: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<FrameId>> {
        for e in &self.buckets[level] {
            work.visit(1)?;
            let cap_ok =
                (!e.hit_dummy_cap && e.dummy_nodes <= max_dummies) || e.max_dummies == max_dummies;
            if cap_ok && e.key.len() == key.len() && e.key.first() == key.first() {
                work.visit(key.len() / 16 + 1)?;
                if e.key.as_slice() == key {
                    return Ok(Some(e.frame));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn insert(
        &mut self,
        level: usize,
        key: Vec<u64>,
        frame: Frame,
        max_dummies: usize,
        hit_dummy_cap: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<FrameId> {
        let bucket = &mut self.buckets[level];
        work.charge(bucket.len() + 1)?;
        if bucket.len() < MAX_MEMO_PER_LEVEL {
            bucket
                .try_reserve(1)
                .map_err(|_| LayoutError::AllocationLimit)?;
        }
        let dummy_nodes = frame.stats.dummy_nodes as usize;
        let frame = self.arena.insert(frame, work)?;
        if bucket.len() == MAX_MEMO_PER_LEVEL {
            let evicted = bucket.remove(0);
            self.arena.release(evicted.frame);
            self.key_buffer = evicted.key;
        }
        bucket.push(MemoEntry {
            key,
            frame,
            max_dummies,
            dummy_nodes,
            hit_dummy_cap,
        });
        self.arena.mark_memoized(frame);
        Ok(frame)
    }
}

#[inline]
fn f_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

fn push_f64s(out: &mut Vec<u64>, vals: &[f64]) -> LayoutResult<()> {
    for &v in vals {
        push(out, f_bits(v))?;
    }
    Ok(())
}

fn push_opt_f64(out: &mut Vec<u64>, v: Option<f64>) -> LayoutResult<()> {
    match v {
        None => push(out, 0),
        Some(x) => {
            push(out, 1)?;
            push(out, f_bits(x))
        }
    }
}

/// Bit-exact key over every input that can vary across calls for `id` within a fixed `Topology`.
fn encode_level_key(
    id: usize,
    ctx: &Pass<'_>,
    frames: FrameView<'_>,
    work: &mut Work<'_>,
    k: &mut Vec<u64>,
) -> LayoutResult<()> {
    let level = &ctx.hierarchy.levels[id];
    let entries = level
        .items
        .len()
        .checked_add(level.ports.len())
        .ok_or(WorkError::ArithmeticOverflow)?;
    let capacity = entries
        .checked_mul(2)
        .and_then(|words| words.checked_add(44))
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(entries + 1)?;
    crate::scratch::clear_reserve(k, capacity)?;
    for &item in &level.items {
        push_opt_f64(k, ctx.items[super::item_index(ctx.graph, item)])?;
        if let Endpoint::Group(g) = item {
            let child = frames
                .get(g.0 as usize)
                .expect("child solved before its parent");
            let coordinates = child
                .ports
                .len()
                .checked_add(1)
                .ok_or(WorkError::ArithmeticOverflow)?;
            let words = coordinates
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?;
            work.charge(coordinates)?;
            k.try_reserve(words)
                .map_err(|_| LayoutError::AllocationLimit)?;
            push_f64s(k, &[child.bounds.width, child.bounds.height])?;
            for &p in &child.ports {
                push_f64s(k, &[p.x, p.y])?;
            }
        }
    }
    for &border in &level.ports {
        push_opt_f64(k, ctx.ports[border])?;
    }
    if let Some(g) = ctx.graph.groups.get(id) {
        let p = g.padding;
        push_f64s(k, &[p.top, p.right, p.bottom, p.left])?;
    }
    let opt = ctx.options;
    let sp = opt.spacing;
    push_f64s(
        k,
        &[
            sp.node,
            sp.rank,
            sp.edge,
            sp.component,
            sp.port_sep,
            sp.port_pitch,
            sp.min_port_pitch,
            sp.corner_clearance,
            sp.loop_gap,
            sp.end_label_along,
            sp.end_label_across,
        ],
    )?;
    let gp = opt.group_policy;
    let flags = (opt.routing as u64)
        | ((opt.cycle_policy as u64) << 4)
        | (u64::from(opt.compact_ranks) << 8)
        | (u64::from(opt.capture_node_ranks) << 9)
        | (u64::from(opt.inline_labels) << 10)
        | (u64::from(gp.adaptive_title_clearance) << 12)
        | (u64::from(gp.adaptive_centered_titles) << 13)
        | (u64::from(gp.flush_top_left_titles) << 14)
        | (u64::from(opt.bus_routing) << 15)
        | (u64::from(opt.reuse_unchanged_components) << 16);
    push(k, flags)?;
    let caps = opt.caps;
    push(k, u64::from(caps.max_sweeps))?;
    push(k, caps.max_transpose_nodes as u64)?;
    push(k, caps.max_weighed_gap_pieces as u64)?;
    push(k, caps.max_ortho_grid_nodes as u64)?;
    push(
        k,
        match opt.rank_policy {
            RankPolicy::TightenedLongestPath => 0,
            RankPolicy::BoundedNetworkSimplex { max_pivots } => 1 | (u64::from(max_pivots) << 32),
        },
    )?;
    match opt.component_packing() {
        crate::ComponentPacking::Standard(PackingPolicy::AspectTargeted { target_ratio }) => {
            push_f64s(k, &[0.0, target_ratio])?
        }
        crate::ComponentPacking::Standard(PackingPolicy::Strip) => push(k, 2)?,
        crate::ComponentPacking::FitWidth { max_width } => push_f64s(k, &[3.0, max_width])?,
    }
    match opt.width_policy {
        WidthPolicy::Natural => push(k, 0)?,
        WidthPolicy::FitWidth(fit) => {
            push(
                k,
                1 | (u64::from(fit.allow_turn) << 1) | (u64::from(fit.fold_wide_ranks) << 2),
            )?;
            push_f64s(k, &[fit.max_width, fit.turn_breakpoint])?;
        }
    }
    Ok(())
}

pub(super) fn finite(v: f64) -> LayoutResult<f64> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

pub(super) fn cross(side: Side, p: Point) -> f64 {
    if side.axis() == Axis::Vertical {
        p.x
    } else {
        p.y
    }
}

pub(super) fn along(side: Side, p: Point) -> f64 {
    if side.axis() == Axis::Vertical {
        p.y
    } else {
        p.x
    }
}

pub(super) fn with_along(side: Side, p: Point, v: f64) -> Point {
    if side.axis() == Axis::Vertical {
        Point { y: v, ..p }
    } else {
        Point { x: v, ..p }
    }
}

pub(super) fn with_cross(side: Side, p: Point, v: f64) -> Point {
    if side.axis() == Axis::Vertical {
        Point { x: v, ..p }
    } else {
        Point { y: v, ..p }
    }
}

pub(super) fn across(side: Side, size: Size) -> f64 {
    if side.axis() == Axis::Vertical {
        size.width
    } else {
        size.height
    }
}

pub(super) fn depth(side: Side, size: Size) -> f64 {
    if side.axis() == Axis::Vertical {
        size.height
    } else {
        size.width
    }
}

pub(super) fn adj_sides(side: Side) -> [Side; 2] {
    if side.axis() == Axis::Vertical {
        [Side::Left, Side::Right]
    } else {
        [Side::Top, Side::Bottom]
    }
}

pub(super) fn face(rect: Rect, side: Side, at: f64) -> Point {
    match side {
        Side::Top => Point { x: at, y: rect.y },
        Side::Right => Point {
            x: rect.x + rect.width,
            y: at,
        },
        Side::Bottom => Point {
            x: at,
            y: rect.y + rect.height,
        },
        Side::Left => Point { x: rect.x, y: at },
    }
}

pub(super) fn towards(p: Point, side: Side, d: f64) -> Point {
    match side {
        Side::Top => Point { y: p.y - d, ..p },
        Side::Right => Point { x: p.x + d, ..p },
        Side::Bottom => Point { y: p.y + d, ..p },
        Side::Left => Point { x: p.x - d, ..p },
    }
}

pub(super) fn translated(p: Point, off: Point) -> Point {
    Point {
        x: p.x + off.x,
        y: p.y + off.y,
    }
}

pub(super) fn point(k: RoutePoint) -> Point {
    Point { x: k.x, y: k.y }
}

pub(super) fn centered(p: Point, s: Size) -> Rect {
    Rect {
        x: p.x - s.width / 2.0,
        y: p.y - s.height / 2.0,
        width: s.width,
        height: s.height,
    }
}

pub(super) fn contains(r: Rect, p: Point) -> bool {
    p.x >= r.x && p.x <= r.x + r.width && p.y >= r.y && p.y <= r.y + r.height
}

pub(super) fn in_bounds(r: Rect, s: Size) -> bool {
    r.x >= 0.0 && r.y >= 0.0 && r.x + r.width <= s.width && r.y + r.height <= s.height
}

pub(super) fn pad_rect(r: Rect, m: f64) -> LayoutResult<Rect> {
    Ok(Rect {
        x: finite(r.x - m)?,
        y: finite(r.y - m)?,
        width: finite(r.width + 2.0 * m)?,
        height: finite(r.height + 2.0 * m)?,
    })
}

pub(super) fn named(hint: PortSideHint) -> Option<Side> {
    match hint {
        PortSideHint::Auto => None,
        PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => Some(side),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Contact {
    pub(super) at: Point,
    pub(super) side: Side,
}

#[derive(Clone, Copy)]
pub(super) enum End {
    Item {
        slot: usize,
        hint: PortSideHint,
        child: Option<Contact>,
    },
    Border {
        slot: usize,
        side: Side,
        flat: Option<NodeId>,
        hint: PortSideHint,
    },
    Lane {
        index: usize,
        hint: PortSideHint,
        side: Side,
        inward: bool,
    },
}

impl End {
    pub(super) fn node(self) -> Option<NodeId> {
        match self {
            Self::Item { slot, .. } => Some(NodeId(slot as u32)),
            Self::Border { flat, .. } => flat,
            Self::Lane { .. } => None,
        }
    }

    pub(super) fn port(self) -> PortSideHint {
        match self {
            Self::Item { hint, .. } | Self::Lane { hint, .. } => hint,
            Self::Border { .. } => PortSideHint::Auto,
        }
    }
}

pub(super) struct Wire {
    pub(super) ends: [End; 2],
    pub(super) spec: EdgeSpec,
    pub(super) route: Option<EdgeGeometry>,
    pub(super) contacts: [Option<Contact>; 2],
}

impl Wire {
    pub(super) fn border(&self) -> Option<(usize, usize, Side)> {
        self.ends.iter().enumerate().find_map(|(end, &t)| match t {
            End::Border { slot, side, .. } => Some((end, slot, side)),
            _ => None,
        })
    }

    pub(super) fn flat(&self) -> bool {
        self.ends.iter().all(|e| e.node().is_some())
    }

    pub(super) fn title_clearance(&self, end: usize, margin: f64) -> f64 {
        margin + self.spec.port_widths()[end] / 2.0
    }

    pub(super) fn uses_caption_band(&self) -> bool {
        self.spec.label.is_some() && self.border().is_some()
    }

    pub(super) fn manual_end_label(&self, end: usize) -> bool {
        !self.flat() || self.uses_caption_band() || matches!(self.ends[end], End::Border { .. })
    }

    pub(super) fn label_rects(&self) -> [Option<Rect>; 3] {
        self.route
            .as_ref()
            .map_or([None; 3], |route| label_rects(route, &self.spec))
    }
}

pub(super) fn label_rects(route: &EdgeGeometry, spec: &EdgeSpec) -> [Option<Rect>; 3] {
    [
        route.label_center.zip(spec.label),
        route.start_label_center.zip(spec.start_label),
        route.end_label_center.zip(spec.end_label),
    ]
    .map(|pair| pair.map(|(c, s)| centered(c, s)))
}

fn end(
    terminal: Terminal,
    original: Endpoint,
    hint: PortSideHint,
    ctx: &Pass<'_>,
    frames: FrameView<'_>,
    dummies: &[Option<NodeId>],
) -> LayoutResult<End> {
    let h = ctx.hierarchy;
    Ok(match terminal {
        Terminal::Boundary(border) => {
            let slot = h.borders[border].slot;
            End::Border {
                slot,
                side: ctx.sides[border],
                flat: dummies[slot],
                hint,
            }
        }
        Terminal::Item(item, border) => {
            if let Some(index) = h.lane_shell(ctx.graph, item) {
                return Ok(End::Lane {
                    index,
                    hint,
                    side: flow_sides(ctx.graph.direction).0,
                    inward: false,
                });
            }
            let slot = h.item_slot(item);
            let mut child = None;
            let hint = if let Some(border) = border {
                let rec = &h.borders[border];
                let frame = frames
                    .get(rec.level)
                    .expect("child solved before its parent");
                let at = frame.ports[rec.slot];
                let side = ctx.sides[border];
                child = Some(Contact { at, side });
                PortSideHint::FixedOffset {
                    side,
                    offset: finite(cross(side, at) - across(side, frame.bounds) / 2.0)?,
                }
            } else if item == original {
                hint
            } else {
                PortSideHint::Auto
            };
            End::Item { slot, hint, child }
        }
    })
}

fn measure(
    id: usize,
    ctx: &Pass<'_>,
    frames: FrameView<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<(Graph, Vec<Wire>)> {
    let level = &ctx.hierarchy.levels[id];
    let count = level
        .items
        .len()
        .checked_add(level.ports.len())
        .ok_or(WorkError::ArithmeticOverflow)?;
    u32::try_from(count).map_err(|_| WorkError::ArithmeticOverflow)?;
    work.charge(
        count
            .checked_add(level.legs.len())
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let mut graph = Graph {
        direction: level.direction,
        nodes: reserved(count)?,
        edges: reserved(level.legs.len())?,
        ..Graph::default()
    };
    if !level.constraints.is_empty() {
        work.charge(level.constraints.len())?;
        graph.rank_constraints = reserved(level.constraints.len())?;
        graph.rank_constraints.extend_from_slice(&level.constraints);
    }
    let flipped = flow_sides(level.direction).0.axis() != flow_sides(ctx.graph.direction).0.axis();
    for (slot, &item) in level.items.iter().enumerate() {
        work.visit(1)?;
        let mut node = match item {
            Endpoint::Node(node) => {
                let mut m = ctx.graph.nodes[node.0 as usize];
                if flipped {
                    let p = m.port_span;
                    m.port_span = m.perpendicular_port_span.or(p);
                    m.perpendicular_port_span = p;
                }
                m
            }
            Endpoint::Group(group) => {
                let child = frames
                    .get(group.0 as usize)
                    .expect("child solved before its parent");
                let mut n = NodeSpec::new(child.bounds, slot as u32);
                n.solver.group_proxy = true;
                if let Some(hint) = ctx.hierarchy.group_order_hint(group, level.direction) {
                    n.order_hint = Some(hint);
                    n.order_hint_direction = Some(level.direction);
                    n.solver.cross_only_order_hint = true;
                }
                n
            }
        };
        node.parent = None;
        node.seq = slot as u32;
        node.align_flow(level.shape_direction);
        node.order_hint = node.order_hint_in(level.direction);
        node.solver.internal_cross_key = ctx.items[super::item_index(ctx.graph, item)];
        graph.nodes.push(node);
    }
    let (start, finish) = flow_sides(level.direction);
    let mut dummies = reserved(level.ports.len())?;
    for &border in &level.ports {
        work.visit(1)?;
        let side = ctx.sides[border];
        if side == start || side == finish {
            let index = graph.nodes.len() as u32;
            let mut node = NodeSpec::new(Size::default(), index);
            node.solver.boundary = Some(if side == start {
                BoundaryRank::Start
            } else {
                BoundaryRank::End
            });
            node.solver.internal_cross_key = ctx.ports[border];
            graph.nodes.push(node);
            dummies.push(Some(NodeId(index)));
        } else {
            dummies.push(None);
        }
    }
    let mut pins = filled(level.items.len(), 0i64)?;
    let mut perp_hints = filled(level.items.len(), (0.0_f64, 0_usize))?;
    let mut wires = reserved(level.legs.len())?;
    for (slot, leg) in level.legs.iter().enumerate() {
        work.visit(1)?;
        let mut spec = ctx.graph.edges[leg.edge];
        let (min_rank_span, weight) = leg.rank_span_and_weight(ctx.graph);
        let path = &ctx.hierarchy.paths[leg.edge];
        if path.first() != Some(&(id, slot)) {
            spec.start_marker = Default::default();
            spec.start_label = None;
            spec.source_port = PortSideHint::Auto;
            let runways = spec.raw_marker_runways();
            spec.set_marker_runways([0.0, runways[1]]);
        }
        if path.last() != Some(&(id, slot)) {
            spec.end_marker = Default::default();
            spec.end_label = None;
            spec.target_port = PortSideHint::Auto;
            let runways = spec.raw_marker_runways();
            spec.set_marker_runways([runways[0], 0.0]);
        }
        if !leg.main {
            spec.label = None;
        }
        spec.min_rank_span = min_rank_span;
        spec.weight = weight;
        let ends = [
            end(
                leg.source,
                spec.source,
                spec.source_port,
                ctx,
                frames,
                &dummies,
            )?,
            end(
                leg.target,
                spec.target,
                spec.target_port,
                ctx,
                frames,
                &dummies,
            )?,
        ];
        let member = ends.map(|e| match e {
            End::Item {
                slot, child: None, ..
            } if !graph.nodes[slot].solver.group_proxy => Some(slot),
            _ => None,
        });
        if member.contains(&None) {
            for slot in member.into_iter().flatten() {
                graph.nodes[slot].solver.compound_contact = true;
            }
        }
        let wire = Wire {
            ends,
            spec,
            route: None,
            contacts: [None; 2],
        };
        if let [Some(source), Some(target)] = ends.map(End::node) {
            let mut local = spec;
            local.source = source.into();
            local.target = target.into();
            local.source_port = ends[0].port();
            local.target_port = ends[1].port();
            if matches!(ends[0], End::Border { .. }) {
                local.start_marker = Default::default();
                let runways = local.raw_marker_runways();
                local.set_marker_runways([0.0, runways[1]]);
            }
            if matches!(ends[1], End::Border { .. }) {
                local.end_marker = Default::default();
                let runways = local.raw_marker_runways();
                local.set_marker_runways([runways[0], 0.0]);
            }
            if wire.uses_caption_band() {
                local.label = None;
            }
            if wire.manual_end_label(0) {
                local.start_label = None;
            }
            if wire.manual_end_label(1) {
                local.end_label = None;
            }
            graph.edges.push(local);
        } else if let Some((border, border_slot, side)) = wire.border()
            && let End::Item { slot, .. } = ends[1 - border]
        {
            pins[slot] += if matches!(side, Side::Top | Side::Left) {
                -1
            } else {
                1
            };
            if let Some(hint) = ctx.ports[level.ports[border_slot]]
                && hint.is_finite()
            {
                perp_hints[slot].0 += hint;
                perp_hints[slot].1 += 1;
            }
        }
        wires.push(wire);
    }
    for ((node, pin), (sum, count)) in graph.nodes.iter_mut().zip(pins).zip(perp_hints) {
        node.solver.pin = pin.signum() as i8;
        if node.solver.internal_cross_key.is_none() && node.order_hint.is_none() && count > 0 {
            let avg = sum / count as f64;
            if avg.is_finite() {
                node.order_hint = Some(crate::OrderHint {
                    rank: 0,
                    cross_key: avg,
                });
                node.order_hint_direction = Some(level.direction);
                node.solver.cross_only_order_hint = true;
            }
        }
    }
    Ok((graph, wires))
}

pub(super) fn body_width(
    id: usize,
    ctx: &Pass<'_>,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    let Some(orders) = ctx.leaf_orders else {
        return Ok(None);
    };
    let (graph, _) = measure(id, ctx, FrameArena::default().view(&[]), work)?;
    let mut retained = flat::LevelOrder::default();
    let body = retained.body_width(&graph, ctx.options, expanded, work)?;
    if body.is_some() {
        orders.borrow_mut().slots[id] = Some(retained);
    }
    let p = ctx.graph.groups[id].padding;
    body.map(|w| finite(p.left + w + p.right)).transpose()
}

#[cfg(feature = "lanes")]
pub(super) fn lane_root(
    ctx: &Pass<'_>,
    frames: FrameView<'_>,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<super::lanes::LaneRoot> {
    let id = ctx.graph.groups.len();
    let (graph, wires) = measure(id, ctx, frames, work)?;
    let membership = ctx.hierarchy.lanes.as_ref().expect("lane membership");
    let (mut root, local_choice) = work.capture_editor_choice(|work| {
        super::lanes::root(ctx, membership, graph, frames, wires, expanded, work)
    })?;
    match &mut root {
        super::lanes::LaneRoot::Completed(frame) => frame.editor_choice = local_choice,
        super::lanes::LaneRoot::Pending(pending) => pending.editor_choice = local_choice,
    }
    Ok(root)
}

pub(super) fn level(
    id: usize,
    ctx: &Pass<'_>,
    levels: &[Option<FrameId>],
    memo: &mut LevelMemo,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<FrameId> {
    let is_root = id == ctx.graph.groups.len();
    debug_assert!(!(is_root && ctx.hierarchy.lanes.is_some()));
    let lv = &ctx.hierarchy.levels[id];
    let frames = memo.arena.view(levels);
    let max_dummies = ctx.options.caps.max_dummies;
    let memo_key = if !memo.buckets.is_empty() && lv.items.len() + lv.ports.len() <= MAX_MEMO_NODES
    {
        encode_level_key(id, ctx, frames, work, &mut memo.key_buffer)?;
        if let Some(hit) = memo.get(id, &memo.key_buffer, max_dummies, work)? {
            return Ok(hit);
        }
        Some(std::mem::take(&mut memo.key_buffer))
    } else {
        None
    };
    let (graph, mut wires) = measure(id, ctx, frames, work)?;

    let ((mut frame, fold_attempted), local_choice) = work.capture_editor_choice(|work| {
        let leaf_only = !is_root && lv.items.iter().all(|i| matches!(i, Endpoint::Node(_)));
        let mut drawing = if leaf_only
            && let Some(orders) = ctx.leaf_orders
            && orders.borrow().slots[id].is_some()
        {
            let mut cache = orders.borrow_mut();
            let (d, shared) =
                cache.slots[id]
                    .as_mut()
                    .unwrap()
                    .draw(&graph, ctx.options, expanded, work)?;
            cache.shared_work = cache.shared_work.saturating_add(shared);
            d
        } else if matches!(ctx.options.width_policy, WidthPolicy::FitWidth(_))
            && let Some(orders) = ctx.leaf_orders
        {
            let mut cache = orders.borrow_mut();
            flat::run_with_order(
                &graph,
                ctx.options,
                expanded,
                LayoutDetail::Geometry,
                &mut cache.flat[id],
                work,
            )?
        } else {
            flat::run_with_detail(&graph, ctx.options, expanded, LayoutDetail::Geometry, work)?
        };
        let mut fold_attempted = false;
        if is_root
            && let WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width,
                fold_wide_ranks: true,
                ..
            }) = ctx.options.width_policy
            && drawing.bounds.width > max_width
        {
            fold_attempted = true;
            match work.capture_editor_choice(|work| {
                flat::fold(
                    &graph,
                    ctx.options,
                    expanded,
                    max_width,
                    LayoutDetail::Geometry,
                    work,
                )
            }) {
                Ok((Some(folded), choice)) if folded.bounds.width < drawing.bounds.width => {
                    drawing = folded;
                    work.editor_choice |= choice;
                }
                Ok(_) | Err(LayoutError::Unroutable(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let mut edges = drawing.geometry.edges.into_iter();
        for w in &mut wires {
            work.visit(1)?;
            if w.flat() {
                w.route = edges.next();
            }
        }
        let mut nodes = drawing.geometry.nodes;
        let mut item_ranks = drawing.geometry.node_ranks;
        item_ranks.truncate(lv.items.len());
        fit_title::items(
            &mut wires,
            &graph,
            &nodes[..lv.items.len()],
            ctx.options,
            work,
        )?;
        routes::straighten_group_contacts(
            &graph,
            &nodes[..lv.items.len()],
            &mut wires,
            ctx.options,
            work,
        )?;
        let mut group = ctx.graph.groups.get(id).copied();
        let gp = ctx.options.group_policy;
        if gp.adaptive_centered_titles
            && gp.adaptive_title_clearance
            && let Some(g) = group.as_mut()
            && g.title_position == TitlePosition::TopCenter
            && g.title.is_some()
        {
            let owner = Endpoint::Group(GroupId(id as u32));
            let mut top_stitches = 0;
            for &b in &lv.ports {
                work.visit(1)?;
                let e = &ctx.graph.edges[ctx.hierarchy.borders[b].edge];
                if ctx.sides[b] == Side::Top && e.source != owner && e.target != owner {
                    top_stitches += 1;
                    if top_stitches == 2 {
                        g.title_position = TitlePosition::TopAuto;
                        break;
                    }
                }
            }
        }
        let protected = if ctx.hierarchy.lanes.is_some() {
            NESTED_LANE_TITLE_CLEAR
        } else {
            0.0
        };
        let mut content = drawing.geometry.bounds;
        if is_root && matches!(ctx.options.width_policy, WidthPolicy::FitWidth(_)) {
            work.visit(graph.nodes.len())?;
            for n in graph.nodes.iter().filter(|n| n.solver.group_proxy) {
                content.width = content.width.max(n.size.width);
            }
        }
        let (fit, ports, title) = fit_title::solve_shell(
            group.as_mut(),
            content,
            &nodes,
            &wires,
            lv.ports.len(),
            protected,
            ctx.options,
            work,
        )?;
        nodes.truncate(lv.items.len());
        for r in &mut nodes {
            work.visit(1)?;
            r.x += fit.offset.x;
            r.y += fit.offset.y;
        }
        let legs = routes::finish(&fit, title, &nodes, &mut wires, &ports, ctx.options, work)?;
        let title = match title {
            Some(rect) => Some(PlacedTitle {
                center: rect.center(),
                struck: routes::title_struck(rect, &legs, ctx.options.routing, work)?,
            }),
            None => None,
        };
        Ok((
            Frame {
                bounds: fit.size,
                items: nodes,
                item_ranks,
                title,
                legs,
                ports,
                stats: drawing.stats,
                lane_shells: Vec::new(),
                editor_choice: false,
            },
            fold_attempted,
        ))
    })?;
    frame.editor_choice = local_choice;
    if let Some(key) = memo_key {
        let hit_dummy_cap = frame.stats.direct_fallback_edges > 0 || fold_attempted;
        memo.insert(id, key, frame, max_dummies, hit_dummy_cap, work)
    } else {
        memo.arena.insert(frame, work)
    }
}

#[cfg(feature = "lanes")]
pub(super) fn finish_pending_lane_root(
    pending: super::lanes::PendingLanes,
    ctx: &Pass<'_>,
    frames: FrameView<'_>,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Frame> {
    let prior_choice = pending.editor_choice;
    let (mut frame, choice) = work.capture_editor_choice(|w| {
        super::lanes::finish_pending(pending, ctx, frames, expanded, w)
    })?;
    frame.editor_choice = prior_choice | choice;
    Ok(frame)
}
