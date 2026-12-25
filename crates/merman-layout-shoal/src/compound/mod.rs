//! Solve each container in its own drawing coordinates and join its routes at shared border ports.

mod assemble;
mod clearance;
mod crossings;
mod hierarchy;
#[cfg(feature = "lanes")]
mod lanes;
mod sides;
mod solve;

pub(crate) use crossings::count_crossings;
#[cfg(feature = "adaptive")]
pub(super) use hierarchy::{authored_directions, validate_lane_order};
#[cfg(feature = "adaptive")]
pub(super) use lanes::NO_LANE_EXIT;
#[cfg(feature = "adaptive")]
pub(crate) use lanes::longitudinal_width_floor as swimlane_longitudinal_width_floor;
#[cfg(test)]
mod tests;

#[cfg(feature = "lanes")]
use crate::flat::lanes::OrderCache;
use crate::flat::{self, Expanded, FlatOrder, LevelOrder};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Endpoint, Graph, GroupId, LayoutError, LayoutOutput, NodeId, NodeSpec, Options,
    PortSideHint, RankConstraint, RoutingStyle, Side, Solved, WidthPolicy, WorkError,
};
use hierarchy::{Hierarchy, Terminal};
#[cfg(feature = "lanes")]
use solve::FrameArena;
use solve::{FrameId, LevelMemo};
use std::cell::RefCell;

const IN_LINE: f64 = 0.5;
pub(super) const GROUP_PORT_OUTSIDE_FACE: LayoutError =
    LayoutError::InvalidInput("port offset outside group face");

pub(super) struct LeafOrders {
    pub(super) slots: Vec<Option<LevelOrder>>,
    pub(super) flat: Vec<Option<FlatOrder>>,
    pub(super) shared_work: u64,
}

impl LeafOrders {
    fn new(levels: usize) -> LayoutResult<Self> {
        let mut slots = reserved(levels)?;
        slots.resize_with(levels, || None);
        let mut flat = reserved(levels)?;
        flat.resize_with(levels, || None);
        Ok(Self {
            slots,
            flat,
            shared_work: 0,
        })
    }
}

struct Pass<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    options: &'a Options,
    sides: &'a [Side],
    items: &'a [Option<f64>],
    ports: &'a [Option<f64>],
    ordered_by_editor: bool,
    #[cfg(feature = "lanes")]
    lane_order_cache: Option<&'a RefCell<OrderCache>>,
    leaf_orders: Option<&'a RefCell<LeafOrders>>,
    memo: Option<&'a RefCell<LevelMemo>>,
}

pub(super) fn item_index(graph: &Graph, item: Endpoint) -> usize {
    match item {
        Endpoint::Node(id) => id.0 as usize,
        Endpoint::Group(id) => graph.nodes.len() + id.0 as usize,
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum CandidateWidth {
    /// Exact final width of a completed compound layout candidate.
    Actual(f64),
    /// Proven sound lower bound on the converged width of an unconverged lane candidate.
    LowerBound(f64),
}

// `Completed` is the common path and stays balanced with `WidthDrawing::Flat(LayoutOutput)`.
#[allow(clippy::large_enum_variant)]
enum PreparedState {
    Completed(Drawing),
    #[cfg(feature = "lanes")]
    PendingLanes {
        pending: lanes::PendingBox,
        frames: LaneFrames,
        editor_choice: bool,
    },
}

#[cfg(test)]
impl PreparedState {
    fn completed(&self) -> &Drawing {
        match self {
            Self::Completed(drawing) => drawing,
            #[cfg(feature = "lanes")]
            Self::PendingLanes { .. } => panic!("expected completed compound drawing"),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Drawing {
    output: LayoutOutput,
    width: f64,
    editor_choice: bool,
    exact_crossings: bool,
}

struct Frames {
    // Completed drawings only need the identities for their next refinement.
    levels: Vec<Option<FrameId>>,
}

#[cfg(feature = "lanes")]
struct LaneFrames {
    arena: FrameArena,
    levels: Vec<Option<FrameId>>,
}

impl Frames {
    fn new(count: usize) -> LayoutResult<Self> {
        let mut levels = reserved(count)?;
        levels.resize_with(count, || None);
        Ok(Self { levels })
    }

    fn clone_from(&self, work: &mut Work<'_>) -> LayoutResult<Self> {
        work.charge(self.levels.len())?;
        let mut levels = reserved(self.levels.len())?;
        levels.extend_from_slice(&self.levels);
        Ok(Self { levels })
    }

    fn draw(
        &mut self,
        ctx: &Pass<'_>,
        expanded: &mut Expanded,
        scoring: Option<(u64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<PreparedState>> {
        let mut shared = ctx.memo.map(RefCell::borrow_mut);
        let mut local = LevelMemo::default();
        let memo = shared.as_deref_mut().unwrap_or(&mut local);
        // Admit both initialization and the cleanup scan, which must also run on interruption.
        work.charge(
            self.levels
                .len()
                .checked_mul(1 + usize::from(ctx.memo.is_some()))
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let mut next = reserved(self.levels.len())?;
        next.resize_with(self.levels.len(), || None);
        let result = self.draw_pass(ctx, expanded, (memo, &mut next), scoring, work);
        if ctx.memo.is_some() {
            memo.arena.release_transient(&next);
        }
        if matches!(result, Ok(Some(PreparedState::Completed(_)))) {
            self.levels = next;
        }
        result
    }

    fn draw_pass(
        &self,
        ctx: &Pass<'_>,
        expanded: &mut Expanded,
        (memo, next): (&mut LevelMemo, &mut Vec<Option<FrameId>>),
        scoring: Option<(u64, f64)>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<PreparedState>> {
        let mut remaining = ctx.options.caps.max_dummies;
        #[cfg(feature = "lanes")]
        let root_id = ctx.graph.groups.len();
        let (mut editor_choice, mut changed) = (ctx.ordered_by_editor, false);
        for &id in ctx.hierarchy.order.iter().rev() {
            let level = &ctx.hierarchy.levels[id];
            work.visit(level.items.len() + level.ports.len() + 1)?;
            let mut options = *ctx.options;
            if options.width_policy == WidthPolicy::Natural
                && let Some(packing) = ctx.graph.groups.get(id).and_then(|group| group.packing)
            {
                options.packing = packing;
                options.packing_override = None;
            }
            options.caps.max_dummies = remaining;
            options.inline_labels = false;
            let pass = Pass {
                options: &options,
                ..*ctx
            };
            #[cfg(feature = "lanes")]
            let frame = if id == root_id && ctx.hierarchy.lanes.is_some() {
                match solve::lane_root(&pass, memo.arena.view(next), expanded, work)? {
                    lanes::LaneRoot::Completed(frame) => memo.arena.insert(frame, work)?,
                    lanes::LaneRoot::Pending(pending) => {
                        debug_assert!(ctx.memo.is_none());
                        editor_choice |= pending.editor_choice;
                        return Ok(Some(PreparedState::PendingLanes {
                            pending,
                            frames: LaneFrames {
                                arena: std::mem::take(&mut memo.arena),
                                levels: std::mem::take(next),
                            },
                            editor_choice,
                        }));
                    }
                }
            } else {
                solve::level(id, &pass, next, memo, expanded, work)?
            };
            #[cfg(not(feature = "lanes"))]
            let frame = solve::level(id, &pass, next, memo, expanded, work)?;
            changed |= ctx.memo.is_none() || self.levels[id] != Some(frame);
            next[id] = Some(frame);
            let frame = memo.arena.get(frame);
            editor_choice |= frame.editor_choice;
            remaining = remaining
                .checked_sub(frame.stats.dummy_nodes as usize)
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
        if !changed {
            return Ok(None);
        }
        let mut output = assemble::drawing(ctx, memo.arena.view(next), work)?;
        let scoring = scoring.or_else(|| editor_choice.then_some((u64::MAX, f64::INFINITY)));
        let mut exact_crossings = false;
        let width = if ctx.options.width_policy == WidthPolicy::Natural {
            output.bounds.width
        } else {
            crate::painted_width(ctx.graph, &output, work)?
        };
        if let Some((limit, _)) = scoring.filter(|&(_, w)| width <= w) {
            output.stats.routed_crossings =
                crossings::count_crossings(ctx.graph, &output, ctx.options.routing, limit, work)?;
            exact_crossings = limit == u64::MAX || output.stats.routed_crossings < limit;
        }
        Ok(Some(PreparedState::Completed(Drawing {
            output,
            width,
            editor_choice,
            exact_crossings,
        })))
    }
}

struct FlatHints {
    items: Vec<Option<f64>>,
    ports: Vec<Option<f64>>,
    flat_crossings: u64,
}

impl FlatHints {
    fn try_clone(&self, work: &mut Work<'_>) -> LayoutResult<Self> {
        let len = self
            .items
            .len()
            .checked_add(self.ports.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(len)?;
        let mut items = reserved(self.items.len())?;
        items.extend_from_slice(&self.items);
        let mut ports = reserved(self.ports.len())?;
        ports.extend_from_slice(&self.ports);
        Ok(Self {
            items,
            ports,
            flat_crossings: self.flat_crossings,
        })
    }
}

#[derive(Default)]
struct OrderedHints {
    hints: Option<FlatHints>,
    by_editor: bool,
}

impl OrderedHints {
    fn try_clone(&self, work: &mut Work<'_>) -> LayoutResult<Self> {
        Ok(Self {
            hints: self
                .hints
                .as_ref()
                .map(|hints| hints.try_clone(work))
                .transpose()?,
            by_editor: self.by_editor,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Leaves {
    count: usize,
    mean: f64,
    first_rank: u32,
    last_rank: u32,
}

impl Leaves {
    fn include(&mut self, other: Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = other;
            return;
        }
        let total = self.count + other.count;
        let frac = other.count as f64 / total as f64;
        self.mean = if self.mean.is_sign_positive() == other.mean.is_sign_positive() {
            self.mean + (other.mean - self.mean) * frac
        } else {
            self.mean * (1.0 - frac) + other.mean * frac
        };
        self.first_rank = self.first_rank.min(other.first_rank);
        self.last_rank = self.last_rank.max(other.last_rank);
        self.count = total;
    }
}

fn flow_hint(
    chain: &[u32],
    ranks: &[u32],
    across: &[f64],
    boundary_rank: u32,
    first_face: bool,
    near: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<f64>> {
    work.visit(chain.len().max(1).ilog2() as usize + 2)?;
    let at = chain.partition_point(|&v| ranks[v as usize] < boundary_rank);
    let on_face = chain
        .get(at)
        .filter(|&&v| ranks[v as usize] == boundary_rank);
    let inside = on_face.map_or(across[near], |&v| across[v as usize]);
    let (outside, out_rank) = if first_face {
        (at.checked_sub(1), boundary_rank.checked_sub(1))
    } else {
        (
            Some(at + usize::from(on_face.is_some())),
            boundary_rank.checked_add(1),
        )
    };
    if let Some(&v) = outside.and_then(|i| chain.get(i))
        && Some(ranks[v as usize]) == out_rank
    {
        let key = inside + across[v as usize] * 1e-6;
        return Ok(key.is_finite().then_some(key));
    }
    Ok(None)
}

/// Each tier of a serial hierarchy can already order its members along an authored path.
fn has_member_paths(
    graph: &Graph,
    hierarchy: &Hierarchy,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    for level in &hierarchy.levels[..graph.groups.len()] {
        work.visit(level.items.len() + level.legs.len() + 1)?;
        if level.direction != graph.direction || level.items.len() < 2 {
            return Ok(false);
        }
        for &item in &level.items {
            let Endpoint::Node(id) = item else {
                return Ok(false);
            };
            let node = &graph.nodes[id.0 as usize];
            if node.effective_cross_key().is_some() || node.position_hint.is_some() {
                return Ok(false);
            }
        }
        work.charge(level.items.len())?;
        let mut path = filled(level.items.len(), (None, false))?;
        let mut links = 0;
        for leg in &level.legs {
            let (Terminal::Item(from, None), Terminal::Item(to, None)) = (leg.source, leg.target)
            else {
                continue;
            };
            let (from, to) = (hierarchy.item_slot(from), hierarchy.item_slot(to));
            if from == to || path[from].0.is_some() || path[to].1 {
                return Ok(false);
            }
            path[from].0 = Some(to);
            path[to].1 = true;
            links += 1;
        }
        if links + 1 != path.len() {
            return Ok(false);
        }
        work.visit(path.len())?;
        let mut next = path.iter().position(|&(_, incoming)| !incoming);
        let mut visited = 0;
        while let Some(item) = next {
            work.visit(1)?;
            visited += 1;
            next = path[item].0;
        }
        if visited != path.len() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Clone, Copy, Default)]
struct ForwardNeighbors {
    incoming: bool,
    targets: Option<ForwardTargets>,
}

#[derive(Clone, Copy)]
struct ForwardTargets {
    first: usize,
    last: usize,
    count: usize,
}

fn flow_key(near: f64, far: f64) -> Option<f64> {
    let key = near + far * 1e-6;
    key.is_finite().then_some(key)
}

fn forward_hints(
    graph: &Graph,
    hierarchy: &Hierarchy,
    sides: &[Side],
    returns: &[bool],
    work: &mut Work<'_>,
) -> LayoutResult<Option<FlatHints>> {
    let nodes = graph.nodes.len();
    let groups = graph.groups.len();
    if nodes > graph.edges.len().saturating_mul(2) {
        return Ok(None);
    }
    work.charge(nodes)?;
    let mut neighbors = filled(nodes, ForwardNeighbors::default())?;
    for (edge, &returning) in graph.edges.iter().zip(returns) {
        work.visit(1)?;
        if returning {
            continue;
        }
        let (Endpoint::Node(from), Endpoint::Node(to)) = (edge.source, edge.target) else {
            return Ok(None);
        };
        let (from, to) = (from.0 as usize, to.0 as usize);
        if graph.nodes[from].parent == graph.nodes[to].parent
            || edge.min_rank_span > 1
            || edge.source_port != PortSideHint::Auto
            || edge.target_port != PortSideHint::Auto
        {
            return Ok(None);
        }
        let target = hierarchy.node_slots[to];
        neighbors[to].incoming = true;
        let targets = neighbors[from].targets.get_or_insert(ForwardTargets {
            first: target,
            last: target,
            count: 0,
        });
        targets.first = targets.first.min(target);
        targets.last = targets.last.max(target);
        targets.count += 1;
    }

    let items = nodes
        .checked_add(groups)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(items)?;
    let mut keys = filled(items, None)?;
    for (group, level) in hierarchy.levels[..groups].iter().enumerate() {
        work.visit(1)?;
        let Some(&Endpoint::Node(first)) = level.items.first() else {
            return Ok(None);
        };
        let first = neighbors[first.0 as usize];
        let mut previous_target = None;
        let mut leaves = Leaves::default();
        let middle = (level.items.len() - 1) as f64 * 0.5;
        for (slot, &item) in level.items.iter().enumerate() {
            work.visit(1)?;
            let Endpoint::Node(node) = item else {
                return Ok(None);
            };
            let id = node.0 as usize;
            let member = neighbors[id];
            let spec = &graph.nodes[id];
            if member.incoming != first.incoming
                || member.targets.is_some() != first.targets.is_some()
                || spec.effective_cross_key().is_some()
                || spec.solver.boundary.is_some()
                || spec.solver.pin != 0
                || spec.solver.group_proxy
            {
                return Ok(None);
            }
            if let Some(targets) = member.targets {
                if previous_target.is_some_and(|previous| previous > targets.first)
                    || targets.count != targets.last - targets.first + 1
                {
                    return Ok(None);
                }
                previous_target = Some(targets.last);
            }
            let mean = slot as f64 - middle;
            keys[id] = Some(mean);
            leaves.include(Leaves {
                count: 1,
                mean,
                ..Leaves::default()
            });
        }
        keys[nodes + group] = Some(leaves.mean);
    }

    work.charge(hierarchy.borders.len())?;
    let mut ports = reserved(hierarchy.borders.len())?;
    let (start, end) = sides::flow_sides(graph.direction);
    for (border, &side) in hierarchy.borders.iter().zip(sides) {
        work.visit(1)?;
        let edge = graph.edges[border.edge];
        let (Endpoint::Node(from), Endpoint::Node(to)) = (edge.source, edge.target) else {
            return Ok(None);
        };
        let (near, far) = if border.outgoing {
            (from, to)
        } else {
            (to, from)
        };
        let far = keys[far.0 as usize];
        let forward_face = if border.outgoing { end } else { start };
        let hint = if !returns[border.edge] && side == forward_face {
            keys[near.0 as usize]
                .zip(far)
                .and_then(|(near, far)| flow_key(near, far))
                .or(far)
        } else {
            far
        };
        ports.push(hint);
    }
    work.finish()?;
    Ok(Some(FlatHints {
        items: keys,
        ports,
        flat_crossings: 0,
    }))
}

fn count_cross_group_links(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<usize> {
    let mut count = 0usize;
    let node_parent = |endpoint: Endpoint| match endpoint {
        Endpoint::Node(id) => graph.nodes.get(id.0 as usize).map(|node| node.parent),
        Endpoint::Group(_) => None,
    };
    for edge in &graph.edges {
        work.visit(1)?;
        let crosses = match (node_parent(edge.source), node_parent(edge.target)) {
            (Some(a), Some(b)) => a != b,
            _ => true,
        };
        if crosses {
            count = count.saturating_add(1);
        }
    }
    for constraint in &graph.rank_constraints {
        work.visit(1)?;
        let crosses = match (
            node_parent(constraint.source),
            node_parent(constraint.target),
        ) {
            (Some(a), Some(b)) => a != b,
            _ => true,
        };
        if crosses {
            count = count.saturating_add(1);
        }
    }
    Ok(count)
}

fn compute_flat_order(
    graph: &Graph,
    hierarchy: &Hierarchy,
    (sides, root_returns): (&[Side], Option<&[bool]>),
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Option<FlatHints>> {
    if (graph.nodes.is_empty() && graph.groups.is_empty())
        || hierarchy.borders.len() > options.caps.max_ordered_compound_ports
    {
        return Ok(None);
    }
    let mut all_same_direction = true;
    for level in &hierarchy.levels {
        work.visit(1)?;
        if level.direction != graph.direction {
            all_same_direction = false;
            break;
        }
    }
    let has_group_endpoint = graph
        .edges
        .iter()
        .any(|e| matches!(e.source, Endpoint::Group(_)) || matches!(e.target, Endpoint::Group(_)));
    if hierarchy.borders.len() < 2 && !has_group_endpoint {
        return Ok(None);
    }
    if all_same_direction
        && !has_group_endpoint
        && let Some(returns) = root_returns
        && let Some(hints) = forward_hints(graph, hierarchy, sides, returns, work)?
    {
        return Ok(Some(hints));
    }
    // Keep exact full-graph proxy semantics below the edge threshold; above it, fall back to a
    // cross-group-only ordinal proxy rather than shutting off global ordering at an arbitrary cliff.
    let cross_only = graph
        .edges
        .len()
        .saturating_add(graph.rank_constraints.len())
        > options.caps.max_ordered_compound_edges;
    let (nodes, root) = (graph.nodes.len(), graph.groups.len());
    let items = nodes
        .checked_add(root)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(items + hierarchy.levels.len())?;
    let (mut parents, mut same_scope) =
        (filled(root, None)?, filled(hierarchy.levels.len(), false)?);
    same_scope[root] = true;
    for &parent in &hierarchy.order {
        work.visit(1)?;
        for &item in &hierarchy.levels[parent].items {
            work.visit(1)?;
            if let Endpoint::Group(id) = item {
                let id = id.0 as usize;
                parents[id] = (parent != root).then_some(GroupId(parent as u32));
                same_scope[id] =
                    same_scope[parent] && hierarchy.levels[id].direction == graph.direction;
            }
        }
    }
    let endpoint_scope = |ep: Endpoint| match ep {
        Endpoint::Node(id) => graph.nodes[id.0 as usize]
            .parent
            .map_or(root, |g| g.0 as usize),
        Endpoint::Group(id) => parents[id.0 as usize].map_or(root, |g| g.0 as usize),
    };
    let endpoint_parent = |ep: Endpoint| match ep {
        Endpoint::Node(id) => graph.nodes[id.0 as usize].parent,
        Endpoint::Group(id) => Some(id),
    };
    let is_ancestor =
        |group: GroupId, other: Endpoint, work: &mut Work<'_>| -> LayoutResult<bool> {
            let mut current = match other {
                Endpoint::Node(id) => graph.nodes[id.0 as usize].parent,
                Endpoint::Group(id) => parents[id.0 as usize],
            };
            while let Some(parent) = current {
                work.visit(1)?;
                if parent == group {
                    return Ok(true);
                }
                current = parents[parent.0 as usize];
            }
            Ok(false)
        };
    let pair_eligible = |a: Endpoint, b: Endpoint, work: &mut Work<'_>| -> LayoutResult<bool> {
        if a == b || !same_scope[endpoint_scope(a)] || !same_scope[endpoint_scope(b)] {
            return Ok(false);
        }
        if cross_only && endpoint_parent(a) == endpoint_parent(b) {
            return Ok(false);
        }
        if let Endpoint::Group(ga) = a
            && is_ancestor(ga, b, work)?
        {
            return Ok(false);
        }
        if let Endpoint::Group(gb) = b
            && is_ancestor(gb, a, work)?
        {
            return Ok(false);
        }
        Ok(true)
    };
    work.charge(items)?;
    let mut linked = filled(nodes, false)?;
    let mut cross_linked_nodes = filled(nodes, false)?;
    let mut linked_groups = filled(root, false)?;
    let mut admitted_edges = 0usize;
    let mut admitted_constraints = 0usize;
    let mut linked_count = 0usize;
    // Pass 1: admit real node-to-node edges/constraints first, and track which nodes already
    // participate in cross-group node-to-node links.
    for (index, &orig) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        if !root_returns.is_some_and(|returns| returns[index])
            && let (Endpoint::Node(a), Endpoint::Node(b)) = (orig.source, orig.target)
            && pair_eligible(orig.source, orig.target, work)?
        {
            admitted_edges += 1;
            if !std::mem::replace(&mut linked[a.0 as usize], true) {
                linked_count += 1;
            }
            if !std::mem::replace(&mut linked[b.0 as usize], true) {
                linked_count += 1;
            }
            if graph.nodes[a.0 as usize].parent != graph.nodes[b.0 as usize].parent {
                cross_linked_nodes[a.0 as usize] = true;
                cross_linked_nodes[b.0 as usize] = true;
            }
        }
    }
    for &c in &graph.rank_constraints {
        work.visit(1)?;
        if let (Endpoint::Node(a), Endpoint::Node(b)) = (c.source, c.target)
            && pair_eligible(c.source, c.target, work)?
        {
            admitted_constraints += 1;
            if !std::mem::replace(&mut linked[a.0 as usize], true) {
                linked_count += 1;
            }
            if !std::mem::replace(&mut linked[b.0 as usize], true) {
                linked_count += 1;
            }
            if graph.nodes[a.0 as usize].parent != graph.nodes[b.0 as usize].parent {
                cross_linked_nodes[a.0 as usize] = true;
                cross_linked_nodes[b.0 as usize] = true;
            }
        }
    }
    // Bottom-up: mark same-scope groups that already have cross-group node-to-node descendants.
    // Only groups without cross-group node anchors synthesize lightweight `proxy_group` anchors,
    // avoiding disconnected duplicate proxies for already-anchored clusters.
    work.charge(root)?;
    let mut cross_anchored_group = filled(root, false)?;
    for &level in hierarchy.order.iter().rev() {
        work.visit(1)?;
        if level == root || !same_scope[level] {
            continue;
        }
        let mut anchored = false;
        for &item in &hierarchy.levels[level].items {
            work.visit(1)?;
            anchored |= match item {
                Endpoint::Node(id) => cross_linked_nodes[id.0 as usize],
                Endpoint::Group(id) => cross_anchored_group[id.0 as usize],
            };
        }
        cross_anchored_group[level] = anchored;
    }
    let group_endpoint_ok = |ep: Endpoint| match ep {
        Endpoint::Node(_) => true,
        Endpoint::Group(id) => !cross_anchored_group[id.0 as usize],
    };
    let mut mark_linked = |ep: Endpoint| match ep {
        Endpoint::Node(id) => {
            if !std::mem::replace(&mut linked[id.0 as usize], true) {
                linked_count += 1;
            }
        }
        Endpoint::Group(id) => {
            if !std::mem::replace(&mut linked_groups[id.0 as usize], true) {
                linked_count += 1;
            }
        }
    };
    for (index, &orig) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        if !root_returns.is_some_and(|returns| returns[index])
            && (matches!(orig.source, Endpoint::Group(_))
                || matches!(orig.target, Endpoint::Group(_)))
            && group_endpoint_ok(orig.source)
            && group_endpoint_ok(orig.target)
            && pair_eligible(orig.source, orig.target, work)?
        {
            admitted_edges += 1;
            mark_linked(orig.source);
            mark_linked(orig.target);
        }
    }
    for &c in &graph.rank_constraints {
        work.visit(1)?;
        if (matches!(c.source, Endpoint::Group(_)) || matches!(c.target, Endpoint::Group(_)))
            && group_endpoint_ok(c.source)
            && group_endpoint_ok(c.target)
            && pair_eligible(c.source, c.target, work)?
        {
            admitted_constraints += 1;
            mark_linked(c.source);
            mark_linked(c.target);
        }
    }
    if linked_count == 0
        || (cross_only
            && admitted_edges.saturating_add(admitted_constraints)
                > options.caps.max_ordered_compound_edges)
    {
        return Ok(None);
    }
    let proxy_node_cap = if cross_only {
        linked_count
    } else {
        linked_count.min(items)
    };
    work.charge(
        proxy_node_cap
            .checked_add(items)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let (mut groups, mut proxy_node, mut proxy_group) =
        (reserved(proxy_node_cap)?, reserved(nodes)?, reserved(root)?);
    let mut proxy = Graph {
        direction: graph.direction,
        nodes: reserved(proxy_node_cap)?,
        ..Default::default()
    };
    for (idx, &orig) in graph.nodes.iter().enumerate() {
        work.visit(1)?;
        if !linked[idx] {
            proxy_node.push(None);
            continue;
        }
        proxy_node.push(Some(NodeId(proxy.nodes.len() as u32)));
        groups.push(orig.parent);
        let mut node = NodeSpec {
            parent: None,
            order_hint: orig.order_hint_in(graph.direction),
            solver: crate::SolverNodeMeta {
                cross_only_order_hint: true,
                ..orig.solver
            },
            position_hint: None,
            ..orig
        };
        node.align_flow(graph.direction);
        proxy.nodes.push(node);
    }
    for g in 0..root {
        work.visit(1)?;
        if !linked_groups[g] {
            proxy_group.push(None);
            continue;
        }
        proxy_group.push(Some(NodeId(proxy.nodes.len() as u32)));
        // Anchor unanchored groups in their parent scope so `SubA --> SubB` edges order groups
        // as atomic siblings without splitting their internal disconnected components.
        groups.push(parents[g]);
        let mut node = NodeSpec::new(crate::Size::default(), graph.groups[g].seq);
        node.order_hint = hierarchy.group_order_hint(GroupId(g as u32), graph.direction);
        node.solver.cross_only_order_hint = true;
        node.solver.group_proxy = true;
        proxy.nodes.push(node);
    }
    if proxy.nodes.is_empty() {
        return Ok(None);
    }
    let proxy_of = |ep: Endpoint| match ep {
        Endpoint::Node(id) => proxy_node[id.0 as usize],
        Endpoint::Group(id) => proxy_group[id.0 as usize],
    };
    let proxy_edge_cap = if cross_only {
        admitted_edges
    } else {
        graph.edges.len()
    };
    work.charge(
        proxy_edge_cap
            .checked_add(graph.edges.len())
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    proxy.edges = reserved(proxy_edge_cap)?;
    let mut proxy_edge = reserved(graph.edges.len())?;
    for (index, &orig) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        if !root_returns.is_some_and(|returns| returns[index])
            && pair_eligible(orig.source, orig.target, work)?
            && let (Some(a), Some(b)) = (proxy_of(orig.source), proxy_of(orig.target))
            && a != b
        {
            proxy_edge.push(Some(proxy.edges.len()));
            let mut edge = orig;
            edge.source = a.into();
            edge.target = b.into();
            if root_returns.is_some() || cross_only {
                edge.label = None;
            }
            proxy.edges.push(edge);
        } else {
            proxy_edge.push(None);
        }
    }
    if admitted_constraints > 0 {
        let cap = if cross_only {
            admitted_constraints
        } else {
            graph.rank_constraints.len()
        };
        work.charge(cap)?;
        proxy.rank_constraints = reserved(cap)?;
        for &c in &graph.rank_constraints {
            work.visit(1)?;
            if pair_eligible(c.source, c.target, work)?
                && let (Some(a), Some(b)) = (proxy_of(c.source), proxy_of(c.target))
                && a != b
            {
                proxy.rank_constraints.push(RankConstraint::new(
                    a.into(),
                    b.into(),
                    c.min_rank_span,
                ));
            }
        }
    }
    let (across, flat_crossings) = flat::compound_order(
        &proxy,
        &groups,
        &parents,
        options,
        root_returns.is_some() || cross_only,
        expanded,
        work,
    )?;
    let (ranks, chains) = (expanded.order_ranks(), expanded.order_chains());
    work.charge(items + hierarchy.levels.len())?;
    let (mut keys, mut leaves) = (
        filled(items, None)?,
        filled(hierarchy.levels.len(), Leaves::default())?,
    );
    for &level in hierarchy.order.iter().rev() {
        work.visit(1)?;
        if !same_scope[level] {
            if level != root
                && let Some(p) = proxy_group[level]
            {
                let mean = across[p.0 as usize];
                if !mean.is_finite() {
                    return Err(LayoutError::Precision("non-finite leaf order coordinate"));
                }
                let r = ranks[p.0 as usize];
                leaves[level] = Leaves {
                    count: 1,
                    mean,
                    first_rank: r,
                    last_rank: r,
                };
                keys[nodes + level] = Some(mean);
            }
            continue;
        }
        let mut group = Leaves::default();
        for &item in &hierarchy.levels[level].items {
            work.visit(1)?;
            let child = match item {
                Endpoint::Node(id) => {
                    let idx = id.0 as usize;
                    let Some(p) = proxy_node[idx] else { continue };
                    let mean = across[p.0 as usize];
                    if !mean.is_finite() {
                        return Err(LayoutError::Precision("non-finite leaf order coordinate"));
                    }
                    keys[idx] = Some(mean);
                    let r = ranks[p.0 as usize];
                    Leaves {
                        count: 1,
                        mean,
                        first_rank: r,
                        last_rank: r,
                    }
                }
                Endpoint::Group(id) => leaves[id.0 as usize],
            };
            group.include(child);
        }
        if level != root
            && let Some(p) = proxy_group[level]
        {
            let mean = across[p.0 as usize];
            if !mean.is_finite() {
                return Err(LayoutError::Precision("non-finite leaf order coordinate"));
            }
            let r = ranks[p.0 as usize];
            group = Leaves {
                count: 1,
                mean,
                first_rank: r,
                last_rank: r,
            };
        }
        leaves[level] = group;
        if level != root && group.count != 0 {
            keys[nodes + level] = Some(group.mean);
        }
    }
    work.charge(hierarchy.borders.len())?;
    let mut ports = reserved(hierarchy.borders.len())?;
    for (border, &side) in hierarchy.borders.iter().zip(sides) {
        work.visit(1)?;
        let e = graph.edges[border.edge];
        let (near, far) = if border.outgoing {
            (e.source, e.target)
        } else {
            (e.target, e.source)
        };
        let peer = if far == Endpoint::Group(GroupId(border.level as u32)) {
            near
        } else {
            far
        };
        let mut hint = keys[item_index(graph, peer)];
        let (first, last) = sides::flow_sides(hierarchy.levels[border.level].direction);
        if (side == first || side == last)
            && let (Some(idx), Endpoint::Node(near)) = (proxy_edge[border.edge], near)
            && let Some(near) = proxy_node[near.0 as usize]
        {
            let g = leaves[border.level];
            if g.count != 0 {
                let br = if side == first {
                    g.first_rank
                } else {
                    g.last_rank
                };
                hint = flow_hint(
                    &chains[idx],
                    ranks,
                    &across,
                    br,
                    side == first,
                    near.0 as usize,
                    work,
                )?
                .or(hint);
            }
        }
        ports.push(hint);
    }
    work.finish()?;
    Ok(Some(FlatHints {
        items: keys,
        ports,
        flat_crossings,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FaceFilter {
    All,
    Start,
    End,
    Low,
    High,
}

type PortTurnHints = (Vec<Option<f64>>, Option<[FaceFilter; 2]>);

fn port_turn_hints(
    ctx: &Pass<'_>,
    output: &LayoutOutput,
    inner: bool,
    filter: FaceFilter,
    work: &mut Work<'_>,
) -> LayoutResult<Option<PortTurnHints>> {
    let stitches = &output.border_stitches;
    if stitches.len() < 2 {
        return Ok(None);
    }
    work.charge(stitches.len())?;
    let mut by_border = reserved(stitches.len())?;
    by_border.extend(0..stitches.len());
    let key = |&i: &usize| (stitches[i].group.0 as usize, stitches[i].edge.0 as usize);
    work.sort(&mut by_border, |a, b| key(a).cmp(&key(b)))?;
    let lookup_cost = 1 + by_border.len().ilog2() as usize;
    let mut next_ports: Option<Vec<Option<f64>>> = None;
    let (
        mut inv_start,
        mut inv_end,
        mut inv_low,
        mut inv_high,
        mut inverted_faces,
        mut entries,
        mut order,
    ) = (false, false, false, false, 0usize, Vec::new(), Vec::new());
    for level_id in 0..ctx.graph.groups.len() {
        work.visit(1)?;
        let level = &ctx.hierarchy.levels[level_id];
        if level.ports.len() < 2 {
            continue;
        }
        if inner {
            let outside = output.groups[level_id]
                .parent
                .map_or(ctx.graph.direction, |p| {
                    ctx.hierarchy.levels[p.0 as usize].direction
                });
            if ctx.graph.groups[level_id]
                .direction
                .is_none_or(|d| d == outside)
            {
                continue;
            }
        }
        let owner = Endpoint::Group(GroupId(level_id as u32));
        let (start, end) = sides::flow_sides(level.direction);
        'face: for face_side in [start, end] {
            let skip = match filter {
                FaceFilter::All => false,
                FaceFilter::Start => face_side != start,
                FaceFilter::End => face_side != end,
                FaceFilter::Low => !matches!(face_side, Side::Top | Side::Left),
                FaceFilter::High => !matches!(face_side, Side::Bottom | Side::Right),
            };
            if skip {
                continue;
            }
            entries.clear();
            order.clear();
            let mut dirs = [false; 2];
            for &border in &level.ports {
                work.visit(1)?;
                if ctx.sides[border] != face_side {
                    continue;
                }
                let rec = ctx.hierarchy.borders[border];
                work.visit(lookup_cost)?;
                let Ok(pos) = by_border.binary_search_by_key(&(level_id, rec.edge), key) else {
                    let edge = ctx.graph.edges[rec.edge];
                    if edge.source == owner || edge.target == owner {
                        continue;
                    }
                    continue 'face;
                };
                let (s_idx, stitch) = (by_border[pos], stitches[by_border[pos]]);
                let pts = &output.edges[rec.edge].points;
                let Some(&sp) = pts.get(stitch.point as usize) else {
                    return Err(LayoutError::Precision("missing compound port seam"));
                };
                let cross_of = |p: crate::RoutePoint| {
                    if face_side.axis() == Axis::Vertical {
                        p.x
                    } else {
                        p.y
                    }
                };
                let seam = cross_of(sp);
                let hint = if inner {
                    let (step, term) = if rec.outgoing {
                        (-1_isize, 0)
                    } else {
                        (1_isize, pts.len() - 1)
                    };
                    let peer = s_idx
                        .checked_add_signed(step)
                        .and_then(|i| stitches.get(i))
                        .filter(|p| p.edge == stitch.edge)
                        .map_or(term, |p| p.point as usize);
                    cross_of(pts[peer])
                } else {
                    let step = if rec.outgoing { 1_isize } else { -1_isize };
                    let mut cur = stitch.point as isize + step;
                    while (0..pts.len() as isize).contains(&cur)
                        && (cross_of(pts[cur as usize]) - seam).abs() < IN_LINE
                    {
                        work.visit(1)?;
                        cur += step;
                    }
                    if (0..pts.len() as isize).contains(&cur) {
                        cross_of(pts[cur as usize])
                    } else {
                        seam
                    }
                };
                if !seam.is_finite() || !hint.is_finite() {
                    return Err(WorkError::ArithmeticOverflow.into());
                }
                dirs[usize::from(rec.outgoing)] = true;
                push(&mut order, entries.len())?;
                push(&mut entries, (seam, hint, border))?;
            }
            if (inner && dirs != [true; 2]) || entries.len() < 2 {
                continue;
            }
            work.sort(&mut order, |&a, &b| {
                entries[a]
                    .0
                    .total_cmp(&entries[b].0)
                    .then_with(|| entries[a].1.total_cmp(&entries[b].1))
                    .then(entries[a].2.cmp(&entries[b].2))
            })?;
            let (mut inverted, mut prev_seam, mut prev_max, mut cur_max) = (
                false,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for &idx in &order {
                let (seam, hint, _) = entries[idx];
                if seam > prev_seam {
                    prev_max = cur_max;
                    prev_seam = seam;
                }
                if hint < prev_max {
                    inverted = true;
                    break;
                }
                cur_max = cur_max.max(hint);
            }
            if inverted {
                inverted_faces += 1;
                if face_side == start {
                    inv_start = true;
                } else if face_side == end {
                    inv_end = true;
                }
                if matches!(face_side, Side::Top | Side::Left) {
                    inv_low = true;
                } else {
                    inv_high = true;
                }
                let out = match next_ports.as_mut() {
                    Some(out) => out,
                    None => {
                        work.charge(ctx.ports.len())?;
                        let mut cloned = reserved(ctx.ports.len())?;
                        cloned.extend_from_slice(ctx.ports);
                        next_ports.insert(cloned)
                    }
                };
                for &idx in &order {
                    out[entries[idx].2] = Some(entries[idx].1);
                }
            }
        }
    }
    let split = if inv_start && inv_end {
        Some([FaceFilter::Start, FaceFilter::End])
    } else if inverted_faces >= 2 && inv_low && inv_high {
        Some([FaceFilter::Low, FaceFilter::High])
    } else {
        None
    };
    Ok(next_ports.map(|ports| (ports, split)))
}

pub(super) struct Topology {
    hierarchy: Hierarchy,
    sides: Vec<Side>,
    root_returns: Option<Vec<bool>>,
    #[cfg(feature = "lanes")]
    lane_order_cache: RefCell<OrderCache>,
    leaf_orders: RefCell<LeafOrders>,
    flat_order: RefCell<Option<(Options, OrderedHints)>>,
    memo: RefCell<LevelMemo>,
}

impl Topology {
    pub(super) fn new(graph: &Graph, options: &Options, work: &mut Work<'_>) -> LayoutResult<Self> {
        let hierarchy = hierarchy::build(graph, options, work)?;
        let (sides, root_returns) = sides::assign(graph, &hierarchy, options, work)?;
        let levels = hierarchy.levels.len();
        work.charge(levels)?;
        Ok(Self {
            hierarchy,
            sides,
            root_returns,
            #[cfg(feature = "lanes")]
            lane_order_cache: RefCell::default(),
            leaf_orders: RefCell::new(LeafOrders::new(levels)?),
            flat_order: RefCell::new(None),
            memo: RefCell::new(LevelMemo::new(levels)?),
        })
    }

    fn order(
        &self,
        graph: &Graph,
        options: &Options,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<OrderedHints> {
        let mut ord = *options;
        ord.inline_labels = false;
        let mut key = ord;
        if self.root_returns.is_some() {
            (key.spacing.node, key.spacing.rank) = (0.0, 0.0);
        }
        if let Some((cached, hints)) = self.flat_order.borrow().as_ref()
            && *cached == key
        {
            return hints.try_clone(work);
        }
        let (hints, by_editor) = work.capture_editor_choice(|w| {
            compute_flat_order(
                graph,
                &self.hierarchy,
                (&self.sides, self.root_returns.as_deref()),
                &ord,
                expanded,
                w,
            )
        })?;
        let result = OrderedHints { hints, by_editor };
        let cached = result.try_clone(work)?;
        *self.flat_order.borrow_mut() = Some((key, cached));
        Ok(result)
    }
}

pub(super) fn run(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<Solved> {
    let topology = Topology::new(graph, options, work)?;
    Prepared::draw(graph, options, &topology, expanded, work)?
        .finish(graph, options, &topology, expanded, work)
}

struct InitialOrder {
    refine_ports: bool,
    independent_first: bool,
    ordered: OrderedHints,
    no_keys: Vec<Option<f64>>,
    no_hints: Vec<Option<f64>>,
}

impl InitialOrder {
    fn passes<'a>(
        &'a self,
        graph: &'a Graph,
        options: &'a Options,
        topology: &'a Topology,
    ) -> (Pass<'a>, Pass<'a>) {
        let no_lanes = topology.hierarchy.lanes.is_none();
        let independent = Pass {
            graph,
            hierarchy: &topology.hierarchy,
            options,
            sides: &topology.sides,
            items: &self.no_keys,
            ports: &self.no_hints,
            ordered_by_editor: false,
            #[cfg(feature = "lanes")]
            lane_order_cache: Some(&topology.lane_order_cache),
            leaf_orders: no_lanes.then_some(&topology.leaf_orders),
            memo: no_lanes.then_some(&topology.memo),
        };
        let hints = self.ordered.hints.as_ref();
        let proxy = Pass {
            items: hints.map_or(&self.no_keys, |h| &h.items),
            ports: hints.map_or(&self.no_hints, |h| &h.ports),
            ordered_by_editor: hints.is_some() && self.ordered.by_editor,
            ..independent
        };
        (proxy, independent)
    }
}

pub(super) struct WidthProof {
    pub(super) bound: f64,
    order: InitialOrder,
    solve_work: u64,
}

impl WidthProof {
    pub(super) fn resume(
        self,
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Prepared> {
        Prepared::draw_ordered(
            graph,
            options,
            topology,
            expanded,
            self.order,
            (self.solve_work, false),
            work,
        )
    }
}

pub(super) struct Prepared {
    state: PreparedState,
    frames: Frames,
    order: InitialOrder,
    solve_work: u64,
}

/// Sound minimum extra horizontal width contributed by root return edges that strictly span
/// leaf group `id` in a `serial_groups` hierarchy (`root_returns.is_some()`).
fn serial_spanning_corridor(
    id: usize,
    graph: &Graph,
    options: &Options,
    topology: &Topology,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    let Some(returns) = topology.root_returns.as_deref() else {
        return Ok(0.0);
    };
    let hierarchy = &topology.hierarchy;
    let root = &hierarchy.levels[graph.groups.len()];
    let mut worst_dummies = 0usize;
    for level in &hierarchy.levels {
        work.visit(1)?;
        let n = level.items.len() + level.ports.len();
        worst_dummies =
            worst_dummies.saturating_add(level.legs.len().saturating_mul(n.saturating_mul(2)));
    }
    if worst_dummies > options.caps.max_dummies {
        return Ok(0.0);
    }
    let count = root.items.len();
    work.charge(count * 2)?;
    let mut next_slot = filled(count, None::<usize>)?;
    let mut has_prev = filled(count, false)?;
    for leg in &root.legs {
        work.visit(1)?;
        if returns[leg.edge] {
            continue;
        }
        let (Terminal::Item(from, _), Terminal::Item(to, _)) = (leg.source, leg.target) else {
            return Ok(0.0);
        };
        let (u, v) = (hierarchy.item_slot(from), hierarchy.item_slot(to));
        if u < count && v < count {
            next_slot[u] = Some(v);
            has_prev[v] = true;
        }
    }
    let Some(mut cur) = has_prev.iter().position(|&p| !p) else {
        return Ok(0.0);
    };
    let mut rank_of = filled(count, usize::MAX)?;
    let mut r = 0usize;
    while r < count {
        work.visit(1)?;
        if rank_of[cur] != usize::MAX {
            return Ok(0.0);
        }
        rank_of[cur] = r;
        r += 1;
        match next_slot[cur] {
            Some(nxt) => cur = nxt,
            None => break,
        }
    }
    if r != count {
        return Ok(0.0);
    }
    let target_rank = rank_of[hierarchy.item_slot(Endpoint::Group(GroupId(id as u32)))];
    let mut spanning = 0usize;
    for leg in &root.legs {
        work.visit(1)?;
        if !returns[leg.edge] {
            continue;
        }
        let (Terminal::Item(from, _), Terminal::Item(to, _)) = (leg.source, leg.target) else {
            continue;
        };
        let rf = rank_of[hierarchy.item_slot(from)];
        let rt = rank_of[hierarchy.item_slot(to)];
        if rt < target_rank && target_rank < rf {
            spanning += 1;
        }
    }
    if spanning == 0 {
        return Ok(0.0);
    }
    let edge_gap = options.spacing.edge;
    let node_slack = ((options.spacing.node - edge_gap) * 0.5).clamp(0.0, 2.0);
    let first_gap = (options.spacing.node + edge_gap) * 0.5 - node_slack;
    let corridor = if spanning == 1 {
        first_gap
    } else {
        (first_gap + (spanning - 1) as f64 * edge_gap)
            .min(2.0 * first_gap + (spanning - 2) as f64 * edge_gap)
    };
    solve::finite(corridor)
}

fn accepts_refinement(
    current: &Drawing,
    candidate: &Drawing,
    width_limit: f64,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    work.visit(current.output.groups.len())?;
    let titles_ok = current
        .output
        .groups
        .iter()
        .zip(&candidate.output.groups)
        .all(|(a, b)| a.title_struck || !b.title_struck);
    Ok(titles_ok
        && candidate.width <= width_limit
        && candidate.output.stats.routed_crossings < current.output.stats.routed_crossings)
}

impl Prepared {
    pub(super) fn draw(
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        Ok(
            Self::draw_wide(graph, options, topology, expanded, None, work)?
                .ok()
                .expect("unbounded solve finishes"),
        )
    }

    pub(super) fn can_prove_width(graph: &Graph, options: &Options, topology: &Topology) -> bool {
        topology.hierarchy.lanes.is_none()
            && topology.hierarchy.depth >= 1
            && graph.direction.axis() == Axis::Vertical
            && options.routing != RoutingStyle::Orthogonal
    }

    pub(super) fn draw_wide(
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        limit: Option<f64>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Result<Self, WidthProof>> {
        work.finish()?;
        let started = work.completed();
        let hierarchy = &topology.hierarchy;
        let has_ordered_borders = hierarchy.lanes.is_none()
            && (2..=options.caps.max_ordered_compound_ports).contains(&hierarchy.borders.len());
        let refine_ports = has_ordered_borders
            && (graph
                .edges
                .len()
                .saturating_add(graph.rank_constraints.len())
                <= options.caps.max_ordered_compound_edges
                || count_cross_group_links(graph, work)?
                    <= options.caps.max_ordered_compound_edges);
        let independent_first = refine_ports
            && topology.root_returns.is_some()
            && has_member_paths(graph, hierarchy, work)?;
        let ordered = if refine_ports && !independent_first {
            topology.order(graph, options, expanded, work)?
        } else {
            OrderedHints::default()
        };
        let item_count = graph
            .nodes
            .len()
            .checked_add(graph.groups.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(
            item_count
                .checked_add(hierarchy.borders.len())
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let order = InitialOrder {
            refine_ports,
            independent_first,
            ordered,
            no_keys: filled(item_count, None)?,
            no_hints: filled(hierarchy.borders.len(), None)?,
        };
        let mut solve_work = work.completed() - started;
        if let Some(max_width) = limit {
            let (up, down) = sides::flow_sides(graph.direction);
            let mut prior = 0usize;
            for &id in hierarchy.order.iter().rev() {
                if id == graph.groups.len() {
                    break;
                }
                let level = &hierarchy.levels[id];
                let nodes = level.items.len() + level.ports.len();
                work.visit(nodes + 1)?;
                if level.direction == graph.direction
                    && level.items.iter().all(|i| matches!(i, Endpoint::Node(_)))
                    && level.ports.iter().any(|&p| topology.sides[p] == up)
                    && level.ports.iter().any(|&p| topology.sides[p] == down)
                {
                    let mut probe = *options;
                    probe.inline_labels = false;
                    probe.caps.max_dummies = probe.caps.max_dummies.saturating_sub(prior);
                    let (proxy, _) = order.passes(graph, &probe, topology);
                    let body = match solve::body_width(id, &proxy, expanded, work) {
                        Ok(Some(body)) => {
                            let corridor =
                                serial_spanning_corridor(id, graph, options, topology, work)?;
                            Some(solve::finite(body + corridor)?)
                        }
                        Ok(None) | Err(LayoutError::Unroutable(_)) => None,
                        Err(err) => return Err(err),
                    };
                    work.finish()?;
                    solve_work = work.completed() - started;
                    if let Some(bound) = body.filter(|&w| w.next_down() > max_width) {
                        return Ok(Err(WidthProof {
                            bound,
                            order,
                            solve_work,
                        }));
                    }
                    break;
                }
                prior =
                    prior.saturating_add(nodes.saturating_mul(2).saturating_mul(level.legs.len()));
            }
        }
        Self::draw_ordered(
            graph,
            options,
            topology,
            expanded,
            order,
            (solve_work, limit.is_none()),
            work,
        )
        .map(Ok)
    }

    fn draw_ordered(
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        mut order: InitialOrder,
        (prior_work, include_shared): (u64, bool),
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let started = work.completed();
        topology.leaf_orders.borrow_mut().shared_work = 0;
        work.charge(topology.hierarchy.levels.len())?;
        let mut frames = Frames::new(topology.hierarchy.levels.len())?;
        let (proxy, independent) = order.passes(graph, options, topology);
        let first = if order.independent_first {
            &independent
        } else {
            &proxy
        };
        let scoring =
            (options.routing == RoutingStyle::Orthogonal).then_some((u64::MAX, f64::INFINITY));
        let state = match frames.draw(first, expanded, scoring, work) {
            Err(LayoutError::Unroutable(_)) if order.independent_first => {
                order.independent_first = false;
                order.ordered = topology.order(graph, options, expanded, work)?;
                let (proxy, _) = order.passes(graph, options, topology);
                frames.draw(&proxy, expanded, scoring, work)?
            }
            result => result?,
        }
        .expect("initial solve creates its root frame");
        work.finish()?;
        let mut solve_work = prior_work.saturating_add(work.completed() - started);
        if include_shared {
            solve_work = solve_work.saturating_add(topology.leaf_orders.borrow().shared_work);
        }
        Ok(Self {
            state,
            frames,
            order,
            solve_work,
        })
    }

    pub(super) fn width(&self) -> CandidateWidth {
        match &self.state {
            PreparedState::Completed(drawing) => CandidateWidth::Actual(drawing.width),
            #[cfg(feature = "lanes")]
            PreparedState::PendingLanes { pending, .. } => {
                CandidateWidth::LowerBound(pending.width_floor)
            }
        }
    }

    #[cfg(feature = "lanes")]
    pub(super) fn resolve_lanes(
        self,
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let Self {
            state,
            frames,
            order,
            solve_work,
        } = self;
        let drawing = match state {
            PreparedState::Completed(drawing) => drawing,
            #[cfg(feature = "lanes")]
            PreparedState::PendingLanes {
                pending,
                frames: mut lane_frames,
                mut editor_choice,
            } => {
                let (first, _) = order.passes(graph, options, topology);
                let frame = solve::finish_pending_lane_root(
                    pending.into_inner(),
                    &first,
                    lane_frames.arena.view(&lane_frames.levels),
                    expanded,
                    work,
                )?;
                editor_choice |= frame.editor_choice;
                lane_frames.levels[graph.groups.len()] =
                    Some(lane_frames.arena.insert(frame, work)?);
                let output =
                    assemble::drawing(&first, lane_frames.arena.view(&lane_frames.levels), work)?;
                let width = if options.width_policy == WidthPolicy::Natural {
                    output.bounds.width
                } else {
                    crate::painted_width(graph, &output, work)?
                };
                Drawing {
                    width,
                    output,
                    editor_choice,
                    exact_crossings: false,
                }
            }
        };
        Ok(Self {
            state: PreparedState::Completed(drawing),
            frames,
            order,
            solve_work,
        })
    }

    pub(super) fn finish(
        self,
        graph: &Graph,
        options: &Options,
        topology: &Topology,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Solved> {
        let width_limit = match options.width_policy {
            WidthPolicy::Natural => f64::INFINITY,
            WidthPolicy::FitWidth(crate::FitWidthOptions { max_width, .. }) => max_width,
        };
        #[cfg(feature = "lanes")]
        let resolved = self.resolve_lanes(graph, options, topology, expanded, work)?;
        #[cfg(not(feature = "lanes"))]
        let resolved = self;
        let Self {
            state,
            mut frames,
            order,
            solve_work,
        } = resolved;
        let PreparedState::Completed(mut drawing) = state else {
            unreachable!("resolve_lanes produces a completed drawing")
        };
        let refine_frames = order.refine_ports && drawing.width <= width_limit;
        let measure_optional = !drawing.exact_crossings && refine_frames;
        let try_refine = |d: &Drawing| refine_frames && d.output.stats.routed_crossings != 0;
        if measure_optional || try_refine(&drawing) {
            let (first, independent) = order.passes(graph, options, topology);
            let flat_c = order.ordered.hints.as_ref().map(|h| h.flat_crossings);
            let mixed_dir = graph
                .groups
                .iter()
                .any(|g| g.direction.is_some_and(|d| d != graph.direction));
            let mut refine = |drawing: &mut Drawing, trial: &mut Work<'_>| -> LayoutResult<()> {
                if !try_refine(drawing) {
                    return Ok(());
                }
                let mut baseline = if order.independent_first {
                    &independent
                } else {
                    &first
                };
                let mut try_alt = |pass: &Pass<'_>,
                                   drawing: &mut Drawing,
                                   trial: &mut Work<'_>|
                 -> LayoutResult<bool> {
                    let started = trial.completed();
                    let best_c = drawing.output.stats.routed_crossings;
                    let mut cand_frames = frames.clone_from(trial)?;
                    let Some(PreparedState::Completed(cand)) =
                        cand_frames.draw(pass, expanded, Some((best_c, width_limit)), trial)?
                    else {
                        return Ok(false);
                    };
                    if accepts_refinement(drawing, &cand, width_limit, trial)? {
                        trial.charge(0)?;
                        *drawing = cand;
                        frames = cand_frames;
                        trial.retain_trial_room_after_progress(started);
                        return Ok(true);
                    }
                    Ok(false)
                };
                if !order.independent_first
                    && let Some(fc) = flat_c
                    && drawing.output.stats.routed_crossings
                        > fc.saturating_add(fc / 2).saturating_add(4)
                    && try_alt(&independent, drawing, trial)?
                {
                    baseline = &independent;
                }
                let mut port_hints: Option<Vec<Option<f64>>> = None;
                for _ in 0..topology.hierarchy.depth.min(2) {
                    if drawing.output.stats.routed_crossings == 0 || drawing.width > width_limit {
                        break;
                    }
                    let mut updated = None;
                    {
                        let current = Pass {
                            ports: port_hints.as_deref().unwrap_or(baseline.ports),
                            ..*baseline
                        };
                        for inner in [false, true] {
                            if inner && !mixed_dir {
                                break;
                            }
                            let Some((next_ports, split_faces)) = port_turn_hints(
                                &current,
                                &drawing.output,
                                inner,
                                FaceFilter::All,
                                trial,
                            )?
                            else {
                                continue;
                            };
                            if try_alt(
                                &Pass {
                                    ports: &next_ports,
                                    ..current
                                },
                                drawing,
                                trial,
                            )? {
                                updated = Some(next_ports);
                                break;
                            }
                            // When opposing exit and entry faces invert each other, flipping both
                            // simultaneously mirrors the bowtie; try each face polarity alone.
                            if !inner && let Some(filters) = split_faces {
                                for filter in filters {
                                    if let Some((half_ports, _)) = port_turn_hints(
                                        &current,
                                        &drawing.output,
                                        false,
                                        filter,
                                        trial,
                                    )? && try_alt(
                                        &Pass {
                                            ports: &half_ports,
                                            ..current
                                        },
                                        drawing,
                                        trial,
                                    )? {
                                        updated = Some(half_ports);
                                        break;
                                    }
                                }
                                if updated.is_some() {
                                    break;
                                }
                            }
                        }
                    }
                    let Some(next) = updated else {
                        break;
                    };
                    port_hints = Some(next);
                }
                Ok(())
            };
            let trial = if measure_optional {
                work.compare_scored(
                    solve_work,
                    &mut drawing,
                    |d, t| {
                        crossings::count_crossings(graph, &d.output, options.routing, u64::MAX, t)
                    },
                    |d, c, t| {
                        d.output.stats.routed_crossings = c;
                        d.exact_crossings = true;
                        refine(d, t)
                    },
                )
            } else {
                work.compare_with_limit(Some(solve_work), |t| refine(&mut drawing, t))
            };
            match trial {
                Ok(_) | Err(LayoutError::AllocationLimit | LayoutError::Unroutable(_)) => {}
                Err(error) => return Err(error),
            }
        }
        // Only the selected drawing needs the cross-level and settled lane proofs.
        clearance::certify_assembled(
            graph,
            &mut drawing.output,
            options,
            topology.hierarchy.lanes.as_ref(),
            work,
        )?;
        work.editor_choice |= drawing.editor_choice;
        Ok(Solved {
            output: drawing.output,
            exact_crossings: drawing.exact_crossings,
        })
    }
}
