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
    dummy_cap: usize,
    frame: FrameId,
}

#[derive(Default)]
pub(super) struct LevelMemo {
    buckets: Vec<Vec<MemoEntry>>,
    pub(super) arena: FrameArena,
}

impl LevelMemo {
    pub(super) fn new(levels: usize) -> LayoutResult<Self> {
        let mut buckets = reserved(levels)?;
        buckets.resize_with(levels, Vec::new);
        Ok(Self {
            buckets,
            arena: FrameArena::default(),
        })
    }

    fn get(
        &self,
        level: usize,
        key: &[u64],
        remaining_dummies: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<FrameId>> {
        for e in &self.buckets[level] {
            work.visit(1)?;
            let stats = &self.arena.get(e.frame).stats;
            let cap_ok = e.dummy_cap == remaining_dummies
                || (stats.direct_fallback_edges == 0 && stats.dummy_nodes <= remaining_dummies);
            if cap_ok && e.key.len() == key.len() {
                work.visit(key.len() / 16 + 1)?;
                if e.key.as_slice() == key {
                    return Ok(Some(e.frame));
                }
            }
        }
        Ok(None)
    }

    fn insert(
        &mut self,
        level: usize,
        key: Vec<u64>,
        dummy_cap: usize,
        frame: Frame,
        work: &mut Work<'_>,
    ) -> LayoutResult<FrameId> {
        let bucket = &mut self.buckets[level];
        work.charge(bucket.len() + 1)?;
        if bucket.len() < MAX_MEMO_PER_LEVEL {
            bucket
                .try_reserve(1)
                .map_err(|_| LayoutError::AllocationLimit)?;
        }
        let frame = self.arena.insert(frame, work)?;
        if bucket.len() == MAX_MEMO_PER_LEVEL {
            self.arena.release(bucket.remove(0).frame);
        }
        bucket.push(MemoEntry {
            key,
            dummy_cap,
            frame,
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
) -> LayoutResult<Vec<u64>> {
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
    let mut k = reserved(capacity)?;
    for &item in &level.items {
        push_opt_f64(&mut k, ctx.items[super::item_index(ctx.graph, item)])?;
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
            push_f64s(&mut k, &[child.bounds.width, child.bounds.height])?;
            for &p in &child.ports {
                push_f64s(&mut k, &[p.x, p.y])?;
            }
        }
    }
    for &border in &level.ports {
        push_opt_f64(&mut k, ctx.ports[border])?;
    }
    if let Some(g) = ctx.graph.groups.get(id) {
        let p = g.padding;
        push_f64s(&mut k, &[p.top, p.right, p.bottom, p.left])?;
    }
    let opt = ctx.options;
    let sp = opt.spacing;
    push_f64s(
        &mut k,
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
        | (u64::from(opt.global_orthogonal) << 11)
        | (u64::from(gp.adaptive_title_clearance) << 12)
        | (u64::from(gp.adaptive_centered_titles) << 13)
        | (u64::from(gp.flush_top_left_titles) << 14)
        | (u64::from(opt.bus_routing) << 15)
        | (u64::from(opt.reuse_unchanged_components) << 16);
    push(&mut k, flags)?;
    let caps = opt.caps;
    push(&mut k, u64::from(caps.max_sweeps))?;
    push(&mut k, caps.max_transpose_nodes as u64)?;
    push(&mut k, caps.max_weighed_gap_pieces as u64)?;
    push(&mut k, caps.max_ortho_grid_nodes as u64)?;
    push(
        &mut k,
        match opt.rank_policy {
            RankPolicy::TightenedLongestPath => 0,
            RankPolicy::BoundedNetworkSimplex { max_pivots } => 1 | (u64::from(max_pivots) << 32),
        },
    )?;
    match opt.packing {
        PackingPolicy::AspectTargeted { target_ratio } => push_f64s(&mut k, &[0.0, target_ratio])?,
        PackingPolicy::BalancedAspect { target_ratio } => push_f64s(&mut k, &[1.0, target_ratio])?,
        PackingPolicy::Strip => push(&mut k, 2)?,
        PackingPolicy::FitWidth { max_width } => push_f64s(&mut k, &[3.0, max_width])?,
    }
    match opt.width_policy {
        WidthPolicy::Natural => push(&mut k, 0)?,
        WidthPolicy::FitWidth {
            max_width,
            allow_turn,
            turn_breakpoint,
            fold_wide_ranks,
        } => {
            push(
                &mut k,
                1 | (u64::from(allow_turn) << 1) | (u64::from(fold_wide_ranks) << 2),
            )?;
            push_f64s(&mut k, &[max_width, turn_breakpoint])?;
        }
    }
    Ok(k)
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
        let Some(r) = &self.route else {
            return [None; 3];
        };
        [
            r.label_center.zip(self.spec.label),
            r.start_label_center.zip(self.spec.start_label),
            r.end_label_center.zip(self.spec.end_label),
        ]
        .map(|pair| pair.map(|(c, s)| centered(c, s)))
    }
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
                n.group_proxy = true;
                if let Some(hint) = ctx.hierarchy.group_order_hint(group, level.direction) {
                    n.order_hint = Some(hint);
                    n.order_hint_direction = Some(level.direction);
                    n.cross_only_order_hint = true;
                }
                n
            }
        };
        node.parent = None;
        node.seq = slot as u32;
        node.align_flow(level.shape_direction);
        node.order_hint = node.order_hint_in(level.direction);
        node.internal_cross_key = ctx.items[super::item_index(ctx.graph, item)];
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
            node.boundary = Some(if side == start {
                BoundaryRank::Start
            } else {
                BoundaryRank::End
            });
            node.internal_cross_key = ctx.ports[border];
            graph.nodes.push(node);
            dummies.push(Some(NodeId(index)));
        } else {
            dummies.push(None);
        }
    }
    let mut pins = filled(level.items.len(), 0i64)?;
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
            } if !graph.nodes[slot].group_proxy => Some(slot),
            _ => None,
        });
        if member.contains(&None) {
            for slot in member.into_iter().flatten() {
                graph.nodes[slot].compound_contact = true;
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
        } else if let Some((border, _, side)) = wire.border()
            && let End::Item { slot, .. } = ends[1 - border]
        {
            pins[slot] += if matches!(side, Side::Top | Side::Left) {
                -1
            } else {
                1
            };
        }
        wires.push(wire);
    }
    for (node, pin) in graph.nodes.iter_mut().zip(pins) {
        node.pin = pin.signum() as i8;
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
    let memo_key = if !memo.buckets.is_empty() && lv.items.len() + lv.ports.len() <= MAX_MEMO_NODES
    {
        let key = encode_level_key(id, ctx, frames, work)?;
        if let Some(hit) = memo.get(id, &key, ctx.options.caps.max_dummies, work)? {
            return Ok(hit);
        }
        Some(key)
    } else {
        None
    };
    let (graph, mut wires) = measure(id, ctx, frames, work)?;

    let (mut frame, local_choice) = work.capture_editor_choice(|work| {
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
        } else if matches!(ctx.options.width_policy, WidthPolicy::FitWidth { .. })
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
        if is_root
            && let WidthPolicy::FitWidth {
                max_width,
                fold_wide_ranks: true,
                ..
            } = ctx.options.width_policy
            && drawing.bounds.width > max_width
        {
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
        let mut edges = drawing.edges.into_iter();
        for w in &mut wires {
            work.visit(1)?;
            if w.flat() {
                w.route = edges.next();
            }
        }
        let mut nodes = drawing.nodes;
        let mut item_ranks = drawing.node_ranks;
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
        let mut content = drawing.bounds;
        if is_root && matches!(ctx.options.width_policy, WidthPolicy::FitWidth { .. }) {
            work.visit(graph.nodes.len())?;
            for n in graph.nodes.iter().filter(|n| n.group_proxy) {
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
        Ok(Frame {
            bounds: fit.size,
            items: nodes,
            item_ranks,
            title,
            legs,
            ports,
            stats: drawing.stats,
            lane_shells: Vec::new(),
            editor_choice: false,
        })
    })?;
    frame.editor_choice = local_choice;
    if let Some(key) = memo_key {
        memo.insert(id, key, ctx.options.caps.max_dummies, frame, work)
    } else {
        memo.arena.insert(frame, work)
    }
}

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
