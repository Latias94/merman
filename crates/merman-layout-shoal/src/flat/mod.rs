//! Component-local topology and geometry in the canonical top-to-bottom coordinate space.

mod acyclic;
mod bus;
mod component_cache;
#[cfg(feature = "orthogonal-refinement")]
pub(crate) use component_cache::ComponentCache;
mod corridor;
mod crossings;
mod expand;
mod extras;
mod fan;
mod hub;
#[cfg(feature = "lanes")]
pub(crate) mod lanes;

#[derive(Clone, Copy)]
pub(crate) struct Columns<'a> {
    pub(crate) owners: &'a [usize],
    pub(crate) content: &'a [[f64; 2]],
}
pub(crate) mod simple;
#[cfg(feature = "compound")]
pub(crate) use corridor::route_corridor as corridor;
#[cfg(feature = "lanes")]
pub(crate) use extras::BoundaryRoutes;
pub(crate) mod curve;
mod label_place;
mod loops;
mod order;
pub(crate) use order::FlatOrder;
#[cfg(feature = "compound")]
pub(crate) use order::cache::LevelOrder;
mod pack;
mod ports;
mod position;
mod rank;
mod refine;
mod route_scene;
pub(crate) use route_scene::node_envelope;
mod routing;
mod validate;

use crate::scratch::{capacity_bytes as bytes, retention_weights};
use crate::work::{LayoutResult, Work, filled};
use crate::{
    Axis, Direction, Graph, LayoutError, NodeSpec, Options, RankConstraint, Size, WorkError,
};
#[cfg(any(feature = "compound", test))]
use std::borrow::Cow;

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

retention_weights! {
    Kind => 1,
    EdgeChain => 24,
    label_place::InlineLabel => 16,
    order::ExteriorLane => 16,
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

#[derive(Debug)]
pub(crate) enum EdgeChain {
    Pair([u32; 2]),
    Long(Vec<u32>),
}

impl Default for EdgeChain {
    fn default() -> Self {
        Self::Long(Vec::new())
    }
}

impl std::ops::Deref for EdgeChain {
    type Target = [u32];

    fn deref(&self) -> &[u32] {
        match self {
            Self::Pair(ends) => ends,
            Self::Long(vertices) => vertices,
        }
    }
}

impl EdgeChain {
    fn retained_bytes(&self) -> usize {
        match self {
            Self::Pair(_) => 0,
            Self::Long(vertices) => bytes(vertices),
        }
    }
}

#[cfg(test)]
impl From<Vec<u32>> for EdgeChain {
    fn from(vertices: Vec<u32>) -> Self {
        Self::Long(vertices)
    }
}

#[cfg(test)]
impl<T: AsRef<[u32]>> PartialEq<T> for EdgeChain {
    fn eq(&self, other: &T) -> bool {
        &**self == other.as_ref()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Expanded {
    rank_order: Vec<usize>,
    occupied: Vec<u64>,
    split_ranks: Vec<bool>,
    real_ranks: Vec<u32>,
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
    spine_ports: ports::SpinePorts,
    chains: Vec<EdgeChain>,
    chain_edges: Vec<u32>,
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
    routing_scratch: Vec<routing::RoutingScratch>,
    hub_scratch: hub::HubScratch,
    simple_incidence: Vec<simple::Incident>,
    pub(crate) component_cache: component_cache::ComponentCache,
    generation: u64,
}

struct Loop {
    edge: u32,
    node: u32,
    side: Side,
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
    margin_top: Vec<f64>,
    margin_bottom: Vec<f64>,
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
    #[cfg(feature = "lanes")]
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

    #[cfg(any(feature = "compound", test))]
    pub(crate) fn order_ranks(&self) -> &[u32] {
        &self.rank
    }

    #[cfg(any(feature = "compound", test))]
    pub(crate) fn order_chains(&self) -> &[EdgeChain] {
        &self.chains
    }

    pub(crate) fn retain_empty_rows(&mut self, max_bytes: usize) {
        self.simple_incidence.clear();
        let headers = bytes(&self.layers)
            .saturating_add(bytes(&self.chains))
            .saturating_add(bytes(&self.simple_incidence));
        // Check the row headers first so cleanup only scans rows that could fit the idle cap.
        let fits = max_bytes.checked_sub(headers).is_some_and(|remaining| {
            self.layers
                .iter()
                .map(bytes)
                .chain(self.chains.iter().map(EdgeChain::retained_bytes))
                .try_fold(remaining, usize::checked_sub)
                .is_some()
        });
        if !fits {
            *self = Self::default();
            return;
        }
        for row in &mut self.layers {
            row.clear();
        }
        for chain in &mut self.chains {
            match chain {
                EdgeChain::Long(vertices) => vertices.clear(),
                EdgeChain::Pair(_) => *chain = EdgeChain::default(),
            }
        }
        *self = Self {
            layers: std::mem::take(&mut self.layers),
            chains: std::mem::take(&mut self.chains),
            simple_incidence: std::mem::take(&mut self.simple_incidence),
            ..Self::default()
        };
    }

    fn routing_bytes(&self) -> usize {
        bytes(&self.routing_scratch)
            + self
                .routing_scratch
                .first()
                .map_or(0, routing::RoutingScratch::retained_bytes)
    }

    pub(super) fn discard_stage_scratch(&mut self) -> usize {
        let bytes = self.refine_scratch.retained_bytes()
            + self.routing_bytes()
            + self.hub_scratch.retained_bytes();
        self.refine_scratch = refine::RefineScratch::default();
        self.routing_scratch = Vec::new();
        self.hub_scratch = hub::HubScratch::default();
        bytes
    }

    #[cfg(feature = "lanes")]
    pub(crate) fn node_ranks(&self, count: usize) -> &[u32] {
        &self.rank[..count.min(self.rank.len())]
    }

    #[cfg(feature = "lanes")]
    pub(crate) fn chain_edges(&self) -> &[u32] {
        &self.chain_edges
    }

    #[cfg(feature = "lanes")]
    pub(crate) fn direct_chains(&self) -> &[bool] {
        &self.direct
    }

    pub(super) fn retained_bytes(&self) -> usize {
        let nested = |v: &Vec<Vec<u32>>| bytes(v) + v.iter().map(bytes).sum::<usize>();
        let csr = |c: &Csr| bytes(&c.start) + bytes(&c.entries);
        bytes(&self.rank)
            + bytes(&self.rank_order)
            + bytes(&self.occupied)
            + bytes(&self.real_ranks)
            + bytes(&self.split_ranks)
            + bytes(&self.simple_incidence)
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
            + bytes(&self.chains)
            + self
                .chains
                .iter()
                .map(EdgeChain::retained_bytes)
                .sum::<usize>()
            + bytes(&self.chain_edges)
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
            + self.routing_bytes()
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

#[cfg(any(feature = "compound", test))]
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

/// Weighted, span-bearing edge input for standalone level ranking.
#[cfg(any(feature = "compound", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct RankEdge {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) weight: f32,
    pub(crate) min_rank_span: u32,
}

/// Signed logical spans in physical edge order, including zero for physical self-loops.
#[cfg(feature = "compound")]
pub(crate) fn rank_edge_spans_with_constraints(
    nodes: &[NodeSpec],
    edges: &[RankEdge],
    constraints: &[RankConstraint],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<i64>> {
    rank_spans_inner(
        nodes,
        edges.len(),
        edges.iter().copied(),
        constraints,
        options,
        work,
    )
}

/// Signed logical spans in physical edge order, including zero for physical self-loops.
#[cfg(test)]
pub(crate) fn rank_spans_with_constraints(
    nodes: &[NodeSpec],
    edges: &[(usize, usize)],
    constraints: &[RankConstraint],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<i64>> {
    rank_spans_inner(
        nodes,
        edges.len(),
        edges.iter().map(|&(from, to)| RankEdge {
            from,
            to,
            weight: 1.0,
            min_rank_span: 1,
        }),
        constraints,
        options,
        work,
    )
}

#[cfg(any(feature = "compound", test))]
fn rank_spans_inner(
    nodes: &[NodeSpec],
    edge_count: usize,
    edges: impl Iterator<Item = RankEdge>,
    constraints: &[RankConstraint],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<i64>> {
    u32::try_from(nodes.len()).map_err(|_| WorkError::ArithmeticOverflow)?;
    let total = validate::rank_link_count(edge_count, constraints.len())?;
    work.charge(nodes.len())?;
    let boundaries = nodes.iter().any(|n| n.solver.boundary.is_some());
    work.charge(total)?;
    let mut links = crate::work::reserved(total)?;
    for (edge, spec) in edges.enumerate() {
        work.visit(1)?;
        if spec.from >= nodes.len()
            || spec.to >= nodes.len()
            || !spec.weight.is_finite()
            || spec.weight <= 0.0
        {
            return Err(LayoutError::InvalidInput("invalid orientation endpoint"));
        }
        if spec.from != spec.to {
            links.push(Link {
                from: spec.from as u32,
                to: spec.to as u32,
                edge: edge as u32,
                span: spec.min_rank_span.max(1),
                weight: spec.weight,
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
                .rank_link((edge_count + i) as u32),
            );
        }
    }
    let direction = rank::orient(nodes, &links, boundaries, options, work)?;
    let arcs = expand::oriented(Cow::Borrowed(&links), &direction.reversed, work)?;
    let ranks = rank::assign(
        nodes.len(),
        &arcs,
        &direction.topo,
        options.rank_policy,
        Some(nodes),
        boundaries,
        work,
    )?;
    work.charge(edge_count)?;
    let mut spans = filled(edge_count, 0)?;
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

#[cfg(feature = "adaptive")]
fn from_canonical_port(dir: Direction, hint: PortSideHint) -> PortSideHint {
    let (canonical, offset) = match hint {
        PortSideHint::Auto => return hint,
        PortSideHint::Side(s) => (s, None),
        PortSideHint::FixedOffset { side, offset } => (side, Some(offset)),
    };
    let side = physical_side(dir, canonical);
    if let Some(offset) = offset {
        let reverse = matches!(canonical, Side::Left | Side::Right)
            && matches!(dir, Direction::Up | Direction::Left);
        PortSideHint::FixedOffset {
            side,
            offset: if reverse { -offset } else { offset },
        }
    } else {
        PortSideHint::Side(side)
    }
}

#[cfg(feature = "adaptive")]
pub(crate) fn turn_port(from: Direction, to: Direction, hint: PortSideHint) -> PortSideHint {
    if from == to {
        return hint;
    }
    from_canonical_port(to, to_canonical_port(from, hint))
}

/// Proven lower bound on the longitudinal span of a single-component horizontal graph's
/// longest oriented chain (`sum(node.width) + gaps * spacing.rank`).
#[cfg(feature = "lanes")]
pub(crate) fn longitudinal_chain_floor(
    nodes: &[NodeSpec],
    edges: &[RankEdge],
    constraints: &[RankConstraint],
    direction: Direction,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    if nodes.is_empty() {
        return Ok(0.0);
    }
    u32::try_from(nodes.len()).map_err(|_| WorkError::ArithmeticOverflow)?;
    let total = validate::rank_link_count(edges.len(), constraints.len())?;
    work.charge(nodes.len())?;
    let boundaries = nodes.iter().any(|n| n.solver.boundary.is_some());
    work.charge(total)?;
    let mut links = crate::work::reserved(total)?;
    for (edge, spec) in edges.iter().enumerate() {
        work.visit(1)?;
        if spec.from >= nodes.len()
            || spec.to >= nodes.len()
            || !spec.weight.is_finite()
            || spec.weight <= 0.0
        {
            return Ok(0.0);
        }
        if spec.from != spec.to {
            links.push(Link {
                from: spec.from as u32,
                to: spec.to as u32,
                edge: edge as u32,
                span: spec.min_rank_span.max(1),
                weight: spec.weight,
            });
        }
    }
    for (i, constraint) in constraints.iter().enumerate() {
        work.visit(1)?;
        let (crate::Endpoint::Node(from), crate::Endpoint::Node(to)) =
            (constraint.source, constraint.target)
        else {
            return Ok(0.0);
        };
        let (from, to) = (from.0, to.0);
        if from as usize >= nodes.len() || to as usize >= nodes.len() {
            return Ok(0.0);
        }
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
    let orientation = rank::orient(nodes, &links, boundaries, options, work)?;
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
    let mut floor = 0.0_f64;
    let aligned_width = |mut node: NodeSpec| {
        node.align_flow(direction);
        node.size.width
    };
    for vertex in orientation.topo {
        work.visit(1)?;
        let i = vertex as usize;
        let width = aligned_width(nodes[i]);
        let end = (depth[i] + width).next_down().max(width);
        floor = floor.max(end);
        for &edge in outgoing.at(vertex) {
            work.visit(1)?;
            let arc = oriented(edge as usize);
            if arc.span == 0 {
                continue;
            }
            let next = arc.to as usize;
            let start = (end + options.spacing.rank).next_down().max(end);
            depth[next] = depth[next].max(start);
        }
    }
    Ok(floor)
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

#[cfg(feature = "compound")]
pub(crate) fn run_with_order(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    detail: crate::LayoutDetail,
    order: &mut Option<FlatOrder>,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    run_packed_with_order(
        graph,
        options,
        g,
        detail,
        None,
        OrderSlot::Flat(order),
        work,
    )
    .map(|(drawing, _)| drawing)
}

pub(crate) fn routed_crossings(
    output: &LayoutOutput,
    limit: u64,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    crossings::pairs_output(&output.edges, limit, work)
}

#[cfg(feature = "adaptive")]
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
    // Flat placement takes the measured boxes as supplied. Only a turned candidate
    // transposes a flow-relative box, so the natural lower bound uses these same boxes.
    if graph.nodes.iter().map(|node| node.size.width).sum::<f64>() <= target {
        return Ok(0.0);
    }
    let (components, _) = validate::partition(graph, options, false, work)?;
    let mut floor = 0.0_f64;
    for component in components {
        let nodes = &component.nodes;
        let links = &component.links;
        let orientation = rank::orient(nodes, links, component.boundaries, options, work)?;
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

#[cfg(feature = "compound")]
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

enum OrderSlot<'a> {
    None,
    #[allow(dead_code, reason = "The compound solver uses the cached leaf order.")]
    Leaf(&'a mut Option<order::Prepared>),
    Validated(validate::ValidatedInput),
    #[allow(
        dead_code,
        reason = "The compound and adaptive solvers reuse the flat order."
    )]
    Flat(&'a mut Option<FlatOrder>),
}

enum ComponentSlot<'a> {
    None,
    Leaf(&'a mut Option<order::Prepared>),
    FlatReuse(&'a mut order::ComponentOrder),
    FlatCapture(&'a mut Vec<order::ComponentOrder>, bool),
}

fn inline_labels_active(c: &Component, graph: &Graph, options: &Options) -> bool {
    options.inline_labels
        && graph.groups.is_empty()
        && !c.boundaries
        && !c.pinned
        && !c.group_proxies
        && c.links
            .iter()
            .any(|link| graph.edges[link.edge as usize].label.is_some())
}

fn can_reuse_caption_order(g: &Expanded, c: &Component, work: &mut Work<'_>) -> LayoutResult<bool> {
    if g.inline_labels.is_empty() || !c.constraints.is_empty() {
        return Ok(false);
    }
    work.visit(c.nodes.len())?;
    Ok(c.nodes
        .iter()
        .all(|node| node.effective_cross_key().is_none()))
}

fn inline_admission_matches(
    c: &Component,
    orientation: &acyclic::Orientation,
    graph: &Graph,
    cached_spacing: crate::Spacing,
    current_spacing: crate::Spacing,
    routing: crate::RoutingStyle,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    if cached_spacing.rank == current_spacing.rank && cached_spacing.edge == current_spacing.edge {
        return Ok(true);
    }
    let old_policy = label_place::GapPolicy {
        spacing: cached_spacing,
        restored: &[],
        nodes: &c.nodes,
        reversed: &orientation.reversed,
        routing,
    };
    let new_policy = label_place::GapPolicy {
        spacing: current_spacing,
        restored: &[],
        nodes: &c.nodes,
        reversed: &orientation.reversed,
        routing,
    };
    for (index, link) in c.links.iter().enumerate() {
        work.visit(1)?;
        let spec = &graph.edges[link.edge as usize];
        if let Some(size) = spec.label
            && old_policy.admits(size, spec, graph.direction, index, link.from)
                != new_policy.admits(size, spec, graph.direction, index, link.from)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn run_packed(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    detail: crate::LayoutDetail,
    fold_at: Option<f64>,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, bool)> {
    run_packed_with_order(graph, options, g, detail, fold_at, OrderSlot::None, work)
}

fn run_packed_with_order(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    detail: crate::LayoutDetail,
    fold_at: Option<f64>,
    order_slot: OrderSlot<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, bool)> {
    let (components, order_slot) = match order_slot {
        OrderSlot::Validated(input) => (
            validate::partition_validated(graph, options, false, input, work)?.0,
            OrderSlot::None,
        ),
        slot => (validate::partition(graph, options, false, work)?.0, slot),
    };
    let single_component = components.len() == 1;
    let mode = SolveMode {
        fold_at,
        measure_crossings: detail == crate::LayoutDetail::Full,
    };
    let (mut leaf_slot, flat_slot, mut flat_reuse, mut flat_capture) = match order_slot {
        OrderSlot::None | OrderSlot::Validated(_) => (None, None, None, None),
        OrderSlot::Leaf(slot) => (single_component.then_some(slot), None, None, None),
        OrderSlot::Flat(slot) if fold_at.is_none() => {
            let hash = order::graph_hash(graph, work)?;
            let matched = slot
                .as_ref()
                .is_some_and(|cached| cached.matches(graph, options, hash, components.len()));
            if matched {
                let cached = slot.take();
                (None, Some(slot), cached, None)
            } else {
                let fresh = FlatOrder::new(graph, options, hash, components.len())?;
                (None, Some(slot), None, Some(fresh))
            }
        }
        OrderSlot::Flat(_) => (None, None, None, None),
    };
    let mut stats = LayoutStats {
        components: crate::work::count_u32(components.len())?,
        ..Default::default()
    };
    let mut tiles = crate::work::reserved(components.len())?;
    let mut folded = false;
    for (comp_index, mut c) in components.into_iter().enumerate() {
        let mut local = *options;
        local.caps.max_dummies -= stats.dummy_nodes as usize;
        local.inline_labels &= fold_at.is_none();
        let cache = fold_at.is_none() && g.component_cache.active_for(&c);
        let accepted_measured = cache && !g.component_cache.accepted_unmeasured();
        let previous_choice = work.editor_choice;
        let cached = if cache && (!mode.measure_crossings || accepted_measured) {
            work.editor_choice = false;
            g.component_cache.reuse(&c, graph, local, work)?
        } else {
            None
        };
        let (tile, component, editor_choice, folded_component) = match cached {
            Some(reused) => {
                let geometry = g.component_cache.geometry(reused.geometry);
                let stats = geometry.stats;
                let editor_choice = geometry.editor_choice;
                let bounds = geometry.bounds;
                g.component_cache.remember_reused(
                    &c.ids,
                    reused.geometry,
                    accepted_measured,
                    work,
                )?;
                (
                    pack::Tile::reused(c.ids, reused, bounds),
                    stats,
                    editor_choice,
                    false,
                )
            }
            None => {
                let slot = if let Some(leaf) = leaf_slot.take() {
                    ComponentSlot::Leaf(leaf)
                } else if let Some(cached_flat) = flat_reuse.as_mut() {
                    ComponentSlot::FlatReuse(&mut cached_flat.components[comp_index])
                } else if let Some(capturing) = flat_capture.as_mut() {
                    ComponentSlot::FlatCapture(&mut capturing.components, single_component)
                } else {
                    ComponentSlot::None
                };
                let (solution, folded) =
                    solve_component(g, &c, graph, options, local, (mode, slot), work)?;
                let component_cache::LocalLayout {
                    drawing,
                    ranks,
                    stats,
                    editor_choice,
                } = solution;
                let tile = pack::Tile::new(
                    std::mem::take(&mut c.ids),
                    ranks,
                    drawing,
                    graph,
                    options.width_policy,
                    work,
                )?;
                if cache {
                    g.component_cache.remember(
                        &c,
                        graph,
                        local,
                        (&tile, stats, editor_choice),
                        mode.measure_crossings,
                        work,
                    )?;
                }
                (tile, stats, editor_choice, folded)
            }
        };
        work.editor_choice = previous_choice || editor_choice;
        folded |= folded_component;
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
        tiles.push(tile);
    }
    if let Some(slot) = flat_slot {
        if let Some(reused) = flat_reuse {
            *slot = Some(reused);
        } else if let Some(captured) = flat_capture
            && captured.components.len() == stats.components as usize
        {
            *slot = Some(captured);
        }
    }
    Ok((
        pack::assemble(tiles, graph, options, stats, Some(&g.component_cache), work)?,
        folded,
    ))
}

fn solve_component(
    g: &mut Expanded,
    c: &Component,
    graph: &Graph,
    options: &Options,
    mut local: Options,
    (mode, mut component_slot): (SolveMode, ComponentSlot<'_>),
    work: &mut Work<'_>,
) -> LayoutResult<(component_cache::LocalLayout, bool)> {
    let mut restored_labels = Vec::new();
    let mut prior_order: Option<order::CaptionOrder> = None;
    let mut leaf_prepared = match &mut component_slot {
        ComponentSlot::Leaf(slot) => slot.take(),
        _ => None,
    };
    let mut flat_reused_order = false;
    let mut flat_hot_expanded = false;
    let mut flat_cached_crossings = 0u64;
    let mut flat_cached_order_choice = false;
    let mut flat_saved_before_exterior: Option<order::CaptionOrder> = None;
    let mut ranking = match &mut component_slot {
        ComponentSlot::Leaf(_) if leaf_prepared.is_some() => {
            work.editor_choice |= leaf_prepared.as_ref().unwrap().rank_editor_choice;
            None
        }
        ComponentSlot::FlatReuse(cached) if cached.ranking.is_some() => {
            let saved = cached.ranking.take().unwrap();
            let ranking = saved.into_ranking(c);
            work.editor_choice |= cached.rank_editor_choice;
            let dummy_ok = cached.dummy_cap == local.caps.max_dummies
                || (!cached.has_direct && cached.dummies <= local.caps.max_dummies);
            let inline_active = inline_labels_active(c, graph, &local);
            let inline_ok = match (cached.inline_spacing, inline_active) {
                (None, false) => true,
                (Some(old_spacing), true) => inline_admission_matches(
                    c,
                    &ranking.orientation,
                    graph,
                    old_spacing,
                    local.spacing,
                    local.routing,
                    work,
                )?,
                _ => false,
            };
            if dummy_ok && inline_ok {
                flat_reused_order = true;
                flat_hot_expanded =
                    g.generation != 0 && cached.expanded_generation == Some(g.generation);
                flat_cached_crossings = cached.crossings;
                flat_cached_order_choice = cached.order_editor_choice;
                flat_saved_before_exterior = cached
                    .before_exterior
                    .as_ref()
                    .map(|seed| seed.try_clone(work))
                    .transpose()?;
            }
            Some((ranking, cached.rank_editor_choice))
        }
        _ => {
            let (ranking, chosen) =
                work.capture_editor_choice(|work| expand::Ranking::new(c, &local, work))?;
            work.editor_choice |= chosen;
            Some((ranking, chosen))
        }
    };
    let mut flat_capture_data: Option<order::ComponentOrder> = None;
    let mut attempt = 0usize;
    // Ranking survives a caption retry. Discard only the abandoned ordering and placement.
    let editor_choice = work.editor_choice;
    loop {
        let positioned = leaf_prepared
            .as_mut()
            .and_then(|retained| retained.positioned.take());
        let mut before_exterior = None;
        let reused_this_iter = attempt == 0 && flat_reused_order;
        let (crossings, order_choice) = if reused_this_iter {
            let (ranking_ref, _) = ranking.as_ref().unwrap();
            let restored = if flat_hot_expanded {
                true
            } else {
                expand::build(c, ranking_ref, graph, &local, (&[], &[]), work, g)?;
                match &component_slot {
                    ComponentSlot::FlatReuse(cached) => cached.restore_layers(g, work)?,
                    _ => false,
                }
            };
            if restored {
                before_exterior = flat_saved_before_exterior.take();
                (flat_cached_crossings, flat_cached_order_choice)
            } else {
                let orientation = &ranking.as_ref().unwrap().0.orientation;
                let may_reuse_order = can_reuse_caption_order(g, c, work)?;
                work.capture_editor_choice(|work| {
                    order_component(
                        g,
                        c,
                        orientation,
                        graph,
                        &local,
                        may_reuse_order.then_some(&mut before_exterior),
                        work,
                    )
                })?
            }
        } else {
            let orientation = if let Some((ranking, _)) = &ranking {
                expand::build(c, ranking, graph, &local, (&restored_labels, &[]), work, g)?;
                &ranking.orientation
            } else {
                &leaf_prepared.as_ref().unwrap().orientation
            };
            let may_reuse_order =
                restored_labels.is_empty() && can_reuse_caption_order(g, c, work)?;
            if let Some(retained) = &leaf_prepared {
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
            }
        };
        if attempt == 0
            && let ComponentSlot::FlatCapture(_, single_component) = component_slot
        {
            let inline_spacing = inline_labels_active(c, graph, &local).then_some(local.spacing);
            let dummies = g.rank.len() - c.nodes.len();
            let has_direct = g.direct.contains(&true);
            let layers = order::ComponentOrder::capture_layers(g, work)?;
            let captured_before_exterior = before_exterior
                .as_ref()
                .map(|seed| seed.try_clone(work))
                .transpose()?;
            flat_capture_data = Some(order::ComponentOrder {
                ranking: None,
                rank_editor_choice: false,
                order_editor_choice: order_choice,
                crossings,
                inline_spacing,
                dummy_cap: local.caps.max_dummies,
                dummies,
                has_direct,
                expanded_generation: single_component.then_some(g.generation),
                ordered_vertices: layers.ordered_vertices,
                layer_lens: layers.layer_lens,
                exterior_lanes: layers.exterior_lanes,
                before_exterior: captured_before_exterior,
            });
        }
        attempt += 1;
        let orientation = if let Some((ranking, _)) = &ranking {
            &ranking.orientation
        } else {
            &leaf_prepared.as_ref().unwrap().orientation
        };
        work.editor_choice |= order_choice;
        let reversed = orientation
            .reversed
            .iter()
            .filter(|&&flipped| flipped)
            .count();
        // Positioning constructs fresh offsets. Keep the authored offsets with the ranks so
        // a later pass can rerun ordering without using any physical port placements.
        let is_leaf_slot = matches!(component_slot, ComponentSlot::Leaf(_));
        let (offsets, positioned) = if let Some(positioned) = positioned {
            (Some(positioned.offsets), Some(positioned.x))
        } else {
            (
                is_leaf_slot.then(|| {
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
        if !folded_component {
            bus::bundle(&mut drawing, c, graph, options, None, work)?;
        }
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
                        let may_reuse_order = can_reuse_caption_order(g, c, work)?;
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
        if !folded_component
            && g.routing_scratch
                .first()
                .is_some_and(|s| s.needs_final_clearance)
        {
            route_scene::certify_final_clearance(&mut drawing, graph, c, work)?;
        }
        let stats = LayoutStats {
            scc_cyclic_count: crate::work::count_u32(orientation.cyclic_sccs)?,
            dummy_nodes: crate::work::count_u32(dummies)?,
            direct_fallback_edges: crate::work::count_u32(fallbacks)?,
            reversed_edges: crate::work::count_u32(reversed)?,
            topological_crossings: crossings,
            routed_crossings: if mode.measure_crossings {
                crossings::pairs(&drawing.edges, work)?
            } else {
                0
            },
            ..LayoutStats::default()
        };
        match component_slot {
            ComponentSlot::Leaf(slot) => {
                if let Some([source, target]) = offsets {
                    g.source_offset = source;
                    g.target_offset = target;
                    let (orientation, rank_editor_choice) = match ranking.take() {
                        Some((ranking, choice)) => (ranking.orientation, choice),
                        None => {
                            let retained = leaf_prepared.take().unwrap();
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
            }
            ComponentSlot::FlatReuse(cached) => {
                if let Some((ranking, _)) = ranking.take() {
                    cached.ranking = Some(order::SavedRanking::from_ranking(ranking));
                }
                if attempt == 1 && flat_reused_order && cached.expanded_generation.is_some() {
                    cached.expanded_generation = Some(g.generation);
                }
            }
            ComponentSlot::FlatCapture(sink, _) => {
                if let (Some((ranking, rank_editor_choice)), Some(mut captured)) =
                    (ranking.take(), flat_capture_data.take())
                {
                    captured.ranking = Some(order::SavedRanking::from_ranking(ranking));
                    captured.rank_editor_choice = rank_editor_choice;
                    captured.expanded_generation = captured
                        .expanded_generation
                        .filter(|&epoch| epoch == g.generation);
                    sink.push(captured);
                }
            }
            ComponentSlot::None => {}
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
