//! Component-local topology and geometry in the canonical top-to-bottom coordinate space.

mod acyclic;
mod boundary;
mod bus;
mod component_cache;
mod crossings;
mod expand;
mod extras;
mod fan;
mod hub;
pub(crate) mod lanes;
pub(crate) use extras::{BoundaryRoutes, NO_CORRIDOR};
mod label_place;
mod order;
pub(crate) use order::LevelOrder;
mod pack;
mod position;
mod rank;
mod refine;
mod routing;
mod validate;

use crate::scratch::capacity_bytes;
use crate::work::{LayoutResult, Work, filled};
use crate::{
    Axis, Direction, Graph, LayoutError, NodeSpec, Options, RankConstraint, Size, WorkError,
};
use std::borrow::Cow;

pub(crate) use extras::route_corridor as corridor;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BoundaryRank {
    Start,
    End,
}

/// Orientation is independent of the edge's semantic direction and input occurrence.
#[derive(Clone, Copy, Debug)]
struct Link {
    from: u32,
    to: u32,
    edge: u32,
    span: u32,
    weight: f32,
}

impl Link {
    fn flipped(self) -> Self {
        Self {
            from: self.to,
            to: self.from,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Constraint {
    from: u32,
    to: u32,
    span: u32,
}

impl Constraint {
    fn rank_link(self, declaration: u32) -> Link {
        Link {
            from: self.from,
            to: self.to,
            edge: declaration,
            span: self.span,
            weight: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Node,
    Dummy,
    Label,
    StartPort,
    EndPort,
}

impl Kind {
    fn interior(self) -> bool {
        matches!(self, Self::Dummy | Self::Label)
    }
}

#[derive(Debug, Default)]
struct Csr {
    start: Vec<u32>,
    entries: Vec<u32>,
}

impl Csr {
    fn new(
        n: usize,
        endpoints: impl Iterator<Item = u32> + Clone,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut result = Self::default();
        result.rebuild(n, endpoints, work)?;
        Ok(result)
    }

    fn rebuild(
        &mut self,
        n: usize,
        endpoints: impl Iterator<Item = u32> + Clone,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let count = n.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(count)?;
        self.start.clear();
        self.start
            .try_reserve_exact(count)
            .map_err(|_| LayoutError::AllocationLimit)?;
        self.start.resize(count, 0);
        for endpoint in endpoints.clone() {
            work.visit(1)?;
            let endpoint = endpoint as usize;
            if endpoint >= n {
                return Err(LayoutError::InvalidInput("invalid adjacency endpoint"));
            }
            let bin = &mut self.start[endpoint + 1];
            *bin = bin.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        }
        for i in 1..count {
            self.start[i] = self.start[i]
                .checked_add(self.start[i - 1])
                .ok_or(WorkError::ArithmeticOverflow)?;
        }
        let len = self.start[n] as usize;
        work.charge(len)?;
        self.entries.clear();
        self.entries
            .try_reserve_exact(len)
            .map_err(|_| LayoutError::AllocationLimit)?;
        self.entries.resize(len, 0);
        // The starts double as fill cursors; restore the prefix array in place afterwards.
        for (index, endpoint) in endpoints.enumerate() {
            let cursor = &mut self.start[endpoint as usize];
            self.entries[*cursor as usize] = index as u32;
            *cursor += 1;
        }
        self.start.copy_within(..n, 1);
        self.start[0] = 0;
        Ok(())
    }

    fn at(&self, node: u32) -> &[u32] {
        let i = node as usize;
        &self.entries[self.start[i] as usize..self.start[i + 1] as usize]
    }
}

#[derive(Debug, Default)]
pub(crate) struct Expanded {
    rank: Vec<u32>,
    logical_rank: Vec<u64>,
    /// Tiers inserted between previously adjacent logical ranks.
    inserted_ranks: Vec<u32>,
    layers: Vec<Vec<u32>>,
    width: Vec<f64>,
    height: Vec<f64>,
    kind: Vec<Kind>,
    keep: Vec<bool>,
    from: Vec<u32>,
    to: Vec<u32>,
    weight: Vec<f32>,
    source_offset: Vec<f64>,
    target_offset: Vec<f64>,
    spine_ports: position::SpinePorts,
    chains: Vec<Vec<u32>>,
    label_vertex: Vec<Option<u32>>,
    inline_labels: Vec<label_place::InlineLabel>,
    direct: Vec<bool>,
    has_parallel_links: bool,
    has_local_parallel_links: bool,
    exterior_lanes: Vec<order::ExteriorLane>,
    separated_proxies: Vec<(u32, u32)>,
    pred: Csr,
    succ: Csr,
    constraint_succ: Csr,
    order_scratch: order::OrderScratch,
    position_scratch: position::PositionScratch,
    refine_scratch: refine::RefineScratch,
    routing_scratch: routing::RoutingScratch,
    hub_scratch: hub::HubScratch,
    pub(crate) component_cache: component_cache::ComponentCache,
}

struct Loop {
    edge: u32,
    node: u32,
    right: bool,
    /// Outer edge of this loop's reserved band, measured from the true node face.
    reach: f64,
}

#[derive(Default)]
struct Component {
    ids: Vec<u32>,
    nodes: Vec<NodeSpec>,
    links: Vec<Link>,
    constraints: Vec<Constraint>,
    loops: Vec<Loop>,
    margin_left: Vec<f64>,
    margin_right: Vec<f64>,
    boundaries: bool,
    pinned: bool,
    group_proxies: bool,
}

fn canonical_size(dir: Direction, size: Size) -> Size {
    match dir {
        Direction::Down | Direction::Up => size,
        Direction::Right | Direction::Left => Size {
            width: size.height,
            height: size.width,
        },
    }
}

fn contour_inset(node: NodeSpec, dir: Direction, side: Side, offset: f64) -> f64 {
    let flip = side.axis() == Axis::Horizontal && matches!(dir, Direction::Up | Direction::Left);
    node.contour.inset_at(
        node.size,
        physical_side(dir, side),
        if flip { -offset } else { offset },
    )
}

fn diamond_offset(contour: crate::ShapeContourHint, direction: Direction) -> Option<crate::Point> {
    use crate::ShapeContourHint;

    let (x, y) = match contour {
        ShapeContourHint::Diamond => return Some(crate::Point::default()),
        ShapeContourHint::OffsetDiamond { x, y } => (x, y),
        _ => return None,
    };
    // Invert the drawing transform on the physical displacement vector.
    let (x, y) = match direction {
        Direction::Down => (x, y),
        Direction::Up => (x, -y),
        Direction::Right => (y, x),
        Direction::Left => (y, -x),
    };
    Some(crate::Point { x, y })
}

#[cfg(test)]
mod tests;

/// Footprint of owned allocations, including the individual paths and ranks.
impl Expanded {
    pub(crate) fn empty_rank_slots(
        &self,
        a: u32,
        b: u32,
        work: &mut Work<'_>,
    ) -> LayoutResult<u64> {
        let (lo, hi) = (a.min(b), a.max(b));
        let logical_distance = self.logical_rank[hi as usize] - self.logical_rank[lo as usize];
        if logical_distance <= 1 || self.inserted_ranks.is_empty() {
            return Ok(logical_distance.saturating_sub(1));
        }
        work.visit(2 * (self.inserted_ranks.len().ilog2() as usize + 1))?;
        let first = self.inserted_ranks.partition_point(|&rank| rank <= lo);
        let last = self.inserted_ranks.partition_point(|&rank| rank < hi);
        Ok(logical_distance - 1 - (last - first) as u64)
    }

    fn separate_ports(&self, ends: (u32, u32), work: &mut Work<'_>) -> LayoutResult<bool> {
        if self.separated_proxies.is_empty() {
            return Ok(false);
        }
        work.visit(self.separated_proxies.len().ilog2() as usize + 1)?;
        Ok(self.separated_proxies.binary_search(&ends).is_ok())
    }

    pub(crate) fn order_ranks(&self) -> &[u32] {
        &self.rank
    }

    pub(crate) fn order_chains(&self) -> &[Vec<u32>] {
        &self.chains
    }

    pub(crate) fn retain_empty_rows(&mut self, max_bytes: usize) {
        let headers = capacity_bytes(&self.layers).saturating_add(capacity_bytes(&self.chains));
        // Check the row headers first so cleanup only scans rows that could fit the idle cap.
        let fits = max_bytes.checked_sub(headers).is_some_and(|remaining| {
            self.layers
                .iter()
                .chain(&self.chains)
                .try_fold(remaining, |left, row| left.checked_sub(capacity_bytes(row)))
                .is_some()
        });
        if !fits {
            *self = Self::default();
            return;
        }
        for row in self.layers.iter_mut().chain(&mut self.chains) {
            row.clear();
        }
        *self = Self {
            layers: std::mem::take(&mut self.layers),
            chains: std::mem::take(&mut self.chains),
            ..Self::default()
        };
    }

    pub(super) fn discard_stage_scratch(&mut self) -> usize {
        let bytes = self.refine_scratch.retained_bytes()
            + self.routing_scratch.retained_bytes()
            + self.hub_scratch.retained_bytes();
        self.refine_scratch = refine::RefineScratch::default();
        self.routing_scratch = routing::RoutingScratch::default();
        self.hub_scratch = hub::HubScratch::default();
        bytes
    }

    pub(super) fn retained_bytes(&self) -> usize {
        fn bytes<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        let nested = |v: &Vec<Vec<u32>>| bytes(v) + v.iter().map(bytes).sum::<usize>();
        let csr = |c: &Csr| bytes(&c.start) + bytes(&c.entries);
        bytes(&self.rank)
            + bytes(&self.logical_rank)
            + bytes(&self.inserted_ranks)
            + nested(&self.layers)
            + bytes(&self.width)
            + bytes(&self.height)
            + bytes(&self.kind)
            + bytes(&self.keep)
            + bytes(&self.from)
            + bytes(&self.to)
            + bytes(&self.weight)
            + bytes(&self.source_offset)
            + bytes(&self.target_offset)
            + self.spine_ports.retained_bytes()
            + nested(&self.chains)
            + bytes(&self.label_vertex)
            + bytes(&self.inline_labels)
            + bytes(&self.direct)
            + bytes(&self.exterior_lanes)
            + bytes(&self.separated_proxies)
            + csr(&self.pred)
            + csr(&self.succ)
            + csr(&self.constraint_succ)
            + self.order_scratch.retained_bytes()
            + self.position_scratch.retained_bytes()
            + self.refine_scratch.retained_bytes()
            + self.routing_scratch.retained_bytes()
            + self.hub_scratch.retained_bytes()
    }
}

fn expand_component(
    c: &Component,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
    expanded: &mut Expanded,
) -> LayoutResult<acyclic::Orientation> {
    let ranking = expand::Ranking::new(c, options, work)?;
    expand::build(c, &ranking, graph, options, (&[], &[]), work, expanded)?;
    Ok(ranking.orientation)
}

fn prepare_component(
    c: &Component,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
    expanded: &mut Expanded,
) -> LayoutResult<(acyclic::Orientation, u64)> {
    let orientation = expand_component(c, graph, options, work, expanded)?;
    let crossings = order_component(expanded, c, &orientation, graph, options, None, work)?;
    Ok((orientation, crossings))
}

fn order_component(
    expanded: &mut Expanded,
    c: &Component,
    orientation: &acyclic::Orientation,
    graph: &Graph,
    options: &Options,
    caption_retry: Option<&mut Option<order::CaptionOrder>>,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    expanded.exterior_lanes.clear();
    if options.cycle_policy == crate::CyclePolicy::HybridAdaptive
        && let Some(crossings) = order::compound_corridors(expanded, c, orientation, graph, work)?
    {
        return Ok(crossings);
    }
    let crossings = if c.boundaries || c.pinned {
        order::constrained(expanded, c, None, options, work)?
    } else {
        order::reduce(expanded, &c.nodes, options, work)?
    };
    order_exterior(
        expanded,
        c,
        orientation,
        options,
        crossings,
        caption_retry,
        work,
    )
}

fn order_exterior(
    expanded: &mut Expanded,
    c: &Component,
    orientation: &acyclic::Orientation,
    options: &Options,
    crossings: u64,
    caption_retry: Option<&mut Option<order::CaptionOrder>>,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    if options.cycle_policy == crate::CyclePolicy::HybridAdaptive
        && !c.boundaries
        && !c.pinned
        && !c.group_proxies
    {
        return order::reserve_exterior_lanes(
            expanded,
            c,
            orientation,
            crossings,
            caption_retry,
            work,
        );
    }
    Ok(crossings)
}

pub(crate) fn compound_order(
    graph: &Graph,
    groups: &[Option<crate::GroupId>],
    parents: &[Option<crate::GroupId>],
    options: &Options,
    ordinal: bool,
    expanded: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<(Vec<f64>, u64)> {
    if groups.len() != graph.nodes.len() {
        return Err(LayoutError::InvalidInput(
            "incomplete order group membership",
        ));
    }
    let c = validate::collect(graph, options, true, work)?
        .pop()
        .unwrap_or_default();
    if !c.loops.is_empty() {
        return Err(LayoutError::InvalidInput(
            "order proxy requires loop-free edges",
        ));
    }
    let mut topology_options = *options;
    topology_options.inline_labels = false;
    expand_component(&c, graph, &topology_options, work, expanded)?;
    expanded.exterior_lanes.clear();
    let crossings = order::constrained(expanded, &c, Some((groups, parents)), options, work)?;
    if !ordinal {
        let x = position::assign(expanded, &c, None, graph, options, work)?;
        return Ok((x, crossings));
    }
    // The proxy supplies order keys. All physical extents and exact contacts are solved
    // by their owning frames, so a second four-way coordinate solve is unnecessary here.
    work.charge(expanded.rank.len())?;
    let mut x = filled(expanded.rank.len(), 0.0)?;
    for row in &expanded.layers {
        work.visit(row.len())?;
        let middle = row.len().saturating_sub(1) as f64 * 0.5;
        for (slot, &vertex) in row.iter().enumerate() {
            x[vertex as usize] = slot as f64 - middle;
        }
    }
    Ok((x, crossings))
}

/// Signed logical spans in physical edge order, including zero for physical self-loops.
pub(crate) fn rank_spans_with_constraints(
    nodes: &[NodeSpec],
    edges: &[(usize, usize)],
    constraints: &[RankConstraint],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<i64>> {
    u32::try_from(nodes.len()).map_err(|_| WorkError::ArithmeticOverflow)?;
    let total = validate::rank_link_count(edges.len(), constraints.len())?;
    work.charge(nodes.len())?;
    let boundaries = nodes.iter().any(|n| n.boundary.is_some());
    work.charge(total)?;
    let mut links = crate::work::reserved(total)?;
    for (edge, &(from, to)) in edges.iter().enumerate() {
        work.visit(1)?;
        if from >= nodes.len() || to >= nodes.len() {
            return Err(LayoutError::InvalidInput("invalid orientation endpoint"));
        }
        if from != to {
            links.push(Link {
                from: from as u32,
                to: to as u32,
                edge: edge as u32,
                span: 1,
                weight: 1.,
            });
        }
    }
    let physical = links.len();
    for (i, constraint) in constraints.iter().enumerate() {
        work.visit(1)?;
        let (from, to) = validate::constraint_endpoints(constraint, nodes.len())?;
        if from != to {
            links.push(
                Constraint {
                    from,
                    to,
                    span: constraint.min_rank_span,
                }
                .rank_link((edges.len() + i) as u32),
            );
        }
    }
    let direction = boundary::orient(nodes, &links, boundaries, options, work)?;
    let arcs = expand::oriented(Cow::Borrowed(&links), &direction.reversed, work)?;
    let ranks = rank::assign(
        nodes.len(),
        &arcs,
        &direction.topo,
        options.rank_policy,
        boundaries.then_some(nodes),
        work,
    )?;
    work.charge(edges.len())?;
    let mut spans = filled(edges.len(), 0)?;
    for link in &links[..physical] {
        work.visit(1)?;
        let from = ranks[link.from as usize];
        let to = ranks[link.to as usize];
        let distance = to.abs_diff(from).min(i64::MAX as u64) as i64;
        spans[link.edge as usize] = if from <= to { distance } else { -distance };
    }
    Ok(spans)
}

use crate::{EdgeGeometry, LayoutOutput, LayoutStats, PortSideHint, Rect, Side};

#[derive(Default)]
struct Drawing {
    nodes: Vec<Rect>,
    edges: Vec<(u32, EdgeGeometry)>,
}

fn physical_side(dir: Direction, side: Side) -> Side {
    use Side::*;
    match dir {
        Direction::Down => side,
        Direction::Up => match side {
            Top => Bottom,
            Bottom => Top,
            other => other,
        },
        Direction::Right => match side {
            Top => Left,
            Bottom => Right,
            Left => Top,
            Right => Bottom,
        },
        Direction::Left => match side {
            Top => Right,
            Bottom => Left,
            Left => Top,
            Right => Bottom,
        },
    }
}

pub(super) fn to_canonical_port(dir: Direction, hint: PortSideHint) -> PortSideHint {
    let (side, offset) = match hint {
        PortSideHint::Auto => return hint,
        PortSideHint::Side(s) => (s, None),
        PortSideHint::FixedOffset { side, offset } => (side, Some(offset)),
    };
    let canonical = match dir {
        Direction::Left => match side {
            Side::Right => Side::Top,
            Side::Left => Side::Bottom,
            Side::Top => Side::Left,
            Side::Bottom => Side::Right,
        },
        _ => physical_side(dir, side),
    };
    if let Some(offset) = offset {
        // An offset grows along the physical face. Only a reversed longitudinal axis flips it.
        let reverse = matches!(canonical, Side::Left | Side::Right)
            && matches!(dir, Direction::Up | Direction::Left);
        PortSideHint::FixedOffset {
            side: canonical,
            offset: if reverse { -offset } else { offset },
        }
    } else {
        PortSideHint::Side(canonical)
    }
}

#[cfg(test)]
pub(crate) fn run(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    run_with_detail(graph, options, g, crate::LayoutDetail::Full, work)
}

pub(crate) fn run_with_detail(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    detail: crate::LayoutDetail,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    run_packed(graph, options, g, detail, None, work).map(|(drawing, _)| drawing)
}

pub(crate) fn longitudinal_width_floor(
    graph: &Graph,
    options: &Options,
    target: f64,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    if !graph.rank_constraints.is_empty() || graph.nodes.len() < 2 {
        return Ok(0.0);
    }
    work.visit(graph.nodes.len())?;
    if graph.nodes.iter().map(|node| node.size.width).sum::<f64>() <= target {
        return Ok(0.0);
    }
    let (components, _) = validate::partition(graph, options, false, work)?;
    let mut floor = 0.0_f64;
    for component in components {
        let nodes = &component.nodes;
        let links = &component.links;
        let orientation = boundary::orient(nodes, links, component.boundaries, options, work)?;
        let oriented = |i: usize| {
            let link = links[i];
            if orientation.reversed[i] {
                link.flipped()
            } else {
                link
            }
        };
        let outgoing = Csr::new(
            nodes.len(),
            (0..links.len()).map(|i| oriented(i).from),
            work,
        )?;
        work.charge(nodes.len())?;
        let mut depth = crate::work::filled(nodes.len(), 0.0_f64)?;
        // Every oriented edge separates its two real bands. Flat rank compaction
        // can shorten a straight run but cannot reverse a predecessor/successor pair.
        // A chain's bodies alone therefore bound the width for either spacing trial.
        for vertex in orientation.topo {
            work.visit(1)?;
            let i = vertex as usize;
            let width = nodes[i].size.width;
            let end = (depth[i] + width).next_down().max(width);
            floor = floor.max(end);
            for &edge in outgoing.at(vertex) {
                work.visit(1)?;
                let next = oriented(edge as usize).to as usize;
                depth[next] = depth[next].max(end);
            }
        }
    }
    Ok(floor)
}

pub(crate) fn fold(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    max_width: f64,
    detail: crate::LayoutDetail,
    work: &mut Work<'_>,
) -> LayoutResult<Option<LayoutOutput>> {
    if !graph.groups.is_empty()
        || !matches!(graph.direction, Direction::Down | Direction::Up)
        || !fan::may_fold(graph, work)?
    {
        return Ok(None);
    }
    run_packed(graph, options, g, detail, Some(max_width), work)
        .map(|(drawing, folded)| folded.then_some(drawing))
}

fn draw_component(
    g: &mut Expanded,
    c: &Component,
    orientation: &acyclic::Orientation,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Drawing> {
    draw_with_label_gaps(g, c, orientation, graph, options, work).map(|(drawing, _)| drawing)
}

fn draw_with_label_gaps(
    g: &mut Expanded,
    c: &Component,
    orientation: &acyclic::Orientation,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>)> {
    let x = position_component(g, c, orientation, graph, options, work)?;
    route_positioned(g, c, orientation, graph, options, x, work)
}

fn position_component(
    g: &mut Expanded,
    c: &Component,
    orientation: &acyclic::Orientation,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<f64>> {
    let mut x = position::assign(g, c, Some(orientation), graph, options, work)?;
    refine::refine(g, c, orientation, graph, options, &mut x, work)?;
    position::straighten_exterior_lanes(g, c, options, &mut x, work)?;
    Ok(x)
}

fn route_positioned(
    g: &mut Expanded,
    c: &Component,
    orientation: &acyclic::Orientation,
    graph: &Graph,
    options: &Options,
    mut x: Vec<f64>,
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>)> {
    let (mut drawing, label_gaps) =
        routing::route_with_label_gaps(g, c, orientation, graph, options, &mut x, None, work)?;
    extras::finish(&mut drawing, g, c, graph, options, work)?;
    routing::decision::dock(&mut drawing, c, g, graph, options, work)?;
    Ok((drawing, label_gaps))
}

#[derive(Clone, Copy)]
struct SolveMode {
    fold_at: Option<f64>,
    measure_crossings: bool,
}

fn run_packed(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    detail: crate::LayoutDetail,
    fold_at: Option<f64>,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, bool)> {
    run_packed_with_order(graph, options, g, detail, fold_at, None, work)
}

fn run_packed_with_order(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    detail: crate::LayoutDetail,
    fold_at: Option<f64>,
    retained: Option<&mut Option<order::Prepared>>,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, bool)> {
    let (components, has_editor_hints) = validate::partition(graph, options, false, work)?;
    let mut retained = retained.filter(|_| components.len() == 1);
    // A hint in a later component can trigger a comparison of the entire drawing.
    let mode = SolveMode {
        fold_at,
        measure_crossings: detail == crate::LayoutDetail::Full || has_editor_hints,
    };
    let mut stats = LayoutStats {
        components: components.len(),
        ..Default::default()
    };
    let mut tiles = crate::work::reserved(components.len())?;
    let mut folded = false;
    for c in components {
        let mut local = *options;
        local.caps.max_dummies -= stats.dummy_nodes;
        local.inline_labels &= fold_at.is_none();
        let cache = fold_at.is_none() && g.component_cache.active_for(&c);
        let previous_choice = work.editor_choice;
        let cached = if cache {
            work.editor_choice = false;
            g.component_cache.reuse(&c, graph, local, work)?
        } else {
            None
        };
        let (solution, folded_component) = match cached {
            Some(solution) => (solution, false),
            None => solve_component(g, &c, graph, options, local, (mode, retained.take()), work)?,
        };
        if cache {
            g.component_cache
                .remember(&c, graph, local, &solution, work)?;
        }
        work.editor_choice = previous_choice || solution.editor_choice;
        folded |= folded_component;
        let component_cache::LocalLayout {
            drawing,
            ranks,
            stats: component,
            ..
        } = solution;
        stats.scc_cyclic_count += component.scc_cyclic_count;
        stats.dummy_nodes += component.dummy_nodes;
        stats.direct_fallback_edges += component.direct_fallback_edges;
        stats.reversed_edges += component.reversed_edges;
        stats.topological_crossings = stats
            .topological_crossings
            .checked_add(component.topological_crossings)
            .ok_or(WorkError::ArithmeticOverflow)?;
        stats.routed_crossings = stats
            .routed_crossings
            .checked_add(component.routed_crossings)
            .ok_or(WorkError::ArithmeticOverflow)?;
        tiles.push(pack::Tile::new(
            c.ids,
            ranks,
            drawing,
            graph,
            options.width_policy,
            work,
        )?);
    }
    Ok((pack::assemble(tiles, graph, options, stats, work)?, folded))
}

fn solve_component(
    g: &mut Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    mut local: Options,
    (mode, retained): (SolveMode, Option<&mut Option<order::Prepared>>),
    work: &mut Work<'_>,
) -> LayoutResult<(component_cache::LocalLayout, bool)> {
    let mut restored_labels = Vec::new();
    let mut prior_order: Option<order::CaptionOrder> = None;
    let mut slot = retained;
    let mut prepared = slot.as_deref_mut().and_then(Option::take);
    let mut ranking = if let Some(prepared) = &prepared {
        work.editor_choice |= prepared.rank_editor_choice;
        None
    } else {
        let (ranking, chosen) =
            work.capture_editor_choice(|work| expand::Ranking::new(c, &local, work))?;
        work.editor_choice |= chosen;
        Some((ranking, chosen))
    };
    // Ranking survives a caption retry. Discard only the abandoned ordering and placement.
    let editor_choice = work.editor_choice;
    loop {
        let positioned = prepared
            .as_mut()
            .and_then(|retained| retained.positioned.take());
        let orientation = if let Some((ranking, _)) = &ranking {
            expand::build(c, ranking, graph, &local, (&restored_labels, &[]), work, g)?;
            &ranking.orientation
        } else {
            &prepared.as_ref().unwrap().orientation
        };
        let mut before_exterior = None;
        let may_reuse_order = if restored_labels.is_empty()
            && !g.inline_labels.is_empty()
            && c.constraints.is_empty()
        {
            work.visit(c.nodes.len())?;
            c.nodes
                .iter()
                .all(|node| node.effective_cross_key().is_none())
        } else {
            false
        };
        let (crossings, order_choice) = if let Some(retained) = &prepared {
            (retained.crossings, retained.order_editor_choice)
        } else {
            work.capture_editor_choice(|work| {
                let seeded = match prior_order.take().filter(|_| !g.inline_labels.is_empty()) {
                    Some(prior) => prior.restore(g, c.nodes.len(), work)?,
                    None => None,
                };
                if let Some(seed) = seeded {
                    g.exterior_lanes.clear();
                    order_exterior(g, c, orientation, &local, seed, None, work)
                } else {
                    order_component(
                        g,
                        c,
                        orientation,
                        graph,
                        &local,
                        may_reuse_order.then_some(&mut before_exterior),
                        work,
                    )
                }
            })?
        };
        work.editor_choice |= order_choice;
        let reversed = orientation
            .reversed
            .iter()
            .filter(|&&flipped| flipped)
            .count();
        // Positioning constructs fresh offsets. Keep the authored offsets with the ranks so
        // a later pass can rerun ordering without using any physical port placements.
        let (offsets, positioned) = if let Some(positioned) = positioned {
            (Some(positioned.offsets), Some(positioned.x))
        } else {
            (
                slot.is_some().then(|| {
                    [
                        std::mem::take(&mut g.source_offset),
                        std::mem::take(&mut g.target_offset),
                    ]
                }),
                None,
            )
        };
        let dummies = g.rank.len() - c.nodes.len();
        let fallbacks = g.direct.iter().filter(|&&direct| direct).count();
        let ranks = if options.capture_node_ranks {
            work.charge(c.nodes.len())?;
            let mut ranks = crate::work::reserved(c.nodes.len())?;
            ranks.extend_from_slice(&g.rank[..c.nodes.len()]);
            ranks
        } else {
            Vec::new()
        };
        let candidate = if let Some(max_width) = mode.fold_at
            && c.constraints.is_empty()
        {
            fan::fold(g, c, graph, &local, max_width, work)?
        } else {
            None
        };
        let folded_component = candidate.is_some();
        let (mut drawing, label_gaps, dummies, fallbacks, reversed) = match candidate {
            Some(candidate) => (
                candidate.drawing,
                Vec::new(),
                candidate.dummies,
                candidate.fallbacks,
                candidate.reversed,
            ),
            None => {
                let (drawing, label_gaps) = if let Some(x) = positioned {
                    route_positioned(g, c, orientation, graph, options, x, work)?
                } else {
                    draw_with_label_gaps(g, c, orientation, graph, options, work)?
                };
                (drawing, label_gaps, dummies, fallbacks, reversed)
            }
        };
        if !folded_component {
            hub::spread_with_scratch(&mut drawing, c, graph, options, &mut g.hub_scratch, work)?;
        }
        let compress_shared =
            folded_component || bus::bundle(&mut drawing, c, graph, options, None, work)?;
        if !label_gaps.is_empty() {
            let placement = label_place::place(
                &mut drawing,
                &g.inline_labels,
                &label_gaps,
                graph,
                c,
                options,
                work,
            )?;
            match placement {
                label_place::Placement::Placed => {}
                retry => {
                    if let label_place::Placement::Restore(gaps) = retry
                        && restored_labels.is_empty()
                    {
                        if let Some(seed) = before_exterior {
                            prior_order = Some(seed);
                        } else if may_reuse_order && g.exterior_lanes.is_empty() {
                            prior_order =
                                order::CaptionOrder::capture(g, c.nodes.len(), crossings, work)?;
                        }
                        restored_labels = gaps;
                    } else {
                        // A full fallback must order the same graph as inline_labels: false.
                        local.inline_labels = false;
                    }
                    work.editor_choice = editor_choice;
                    continue;
                }
            }
        }
        if options.compact_ranks && !folded_component && c.constraints.is_empty() {
            routing::compact_ranks(&mut drawing, c, g, graph, options, work)?;
        }
        if !folded_component && g.routing_scratch.needs_label_clearance {
            routing::certify_final_clearance(&mut drawing, graph, work)?;
        }
        let stats = LayoutStats {
            scc_cyclic_count: orientation.cyclic_sccs,
            dummy_nodes: dummies,
            direct_fallback_edges: fallbacks,
            reversed_edges: reversed,
            topological_crossings: crossings,
            routed_crossings: if mode.measure_crossings {
                crossings::pairs(&drawing.edges, compress_shared, work)?
            } else {
                0
            },
            ..LayoutStats::default()
        };
        if let Some((slot, [source, target])) = slot.zip(offsets) {
            g.source_offset = source;
            g.target_offset = target;
            let (orientation, rank_editor_choice) = match ranking.take() {
                Some((ranking, choice)) => (ranking.orientation, choice),
                None => {
                    let retained = prepared.take().unwrap();
                    (retained.orientation, retained.rank_editor_choice)
                }
            };
            *slot = Some(order::Prepared {
                orientation,
                rank_editor_choice,
                crossings,
                order_editor_choice: order_choice,
                positioned: None,
            });
        }
        return Ok((
            component_cache::LocalLayout {
                drawing,
                ranks,
                stats,
                editor_choice: work.editor_choice,
            },
            folded_component,
        ));
    }
}
