//! Shared local geometry of accepted editor components and packed orthogonal routes.

use super::{Component, Constraint, Drawing};
#[cfg(any(feature = "orthogonal-refinement", test))]
use crate::LayoutOutput;
#[cfg(feature = "orthogonal-refinement")]
use crate::orthogonal::Refinement;
use crate::scratch::{RetainedWeight, capacity_bytes, retention_weights};
use crate::work::{LayoutResult, Work, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, LayoutStats, NodeId, NodeSpec,
    Options, Point, PortSideHint, Rect, RoutePoint, Size,
};
use std::ops::Range;

const ENTRY_WEIGHT: usize = 96;
const GEOMETRY_WEIGHT: usize = 440;
const NODE_WEIGHT: usize = 296;
#[cfg(feature = "orthogonal-refinement")]
const EDGE_WEIGHT: usize = 296;
const CONSTRAINT_WEIGHT: usize = 12;
const ROUTE_POINT_WEIGHT: usize = 24;

retention_weights! {
    Entry => ENTRY_WEIGHT,
    LocalGeometry => GEOMETRY_WEIGHT,
    Node => NODE_WEIGHT,
    Witness => 32,
    LocalEdge => 312,
    Constraint => CONSTRAINT_WEIGHT,
    RoutePoint => ROUTE_POINT_WEIGHT,
    Rect => 32,
}

#[cfg(feature = "orthogonal-refinement")]
retention_weights! {
    Edge => EDGE_WEIGHT,
    Option<Vec<RoutePoint>> => 24,
}

#[derive(Default, Debug)]
pub(crate) struct ComponentCache {
    accepted: Entries,
    pending: Entries,
    pending_limit: usize,
    active: bool,
    #[cfg(feature = "orthogonal-refinement")]
    replayed_refinement: bool,
}

impl ComponentCache {
    pub(crate) fn begin(&mut self, limit: usize) {
        // The previous snapshot remains available until the current solve is accepted.
        self.discard_pending();
        self.pending_limit = limit.saturating_sub(self.accepted.bytes());
        self.active = limit > 0;
    }

    pub(crate) fn pause(&mut self) {
        self.active = false;
    }

    pub(crate) fn discard_pending(&mut self) {
        self.pause();
        self.pending = Entries::default();
        #[cfg(feature = "orthogonal-refinement")]
        {
            self.replayed_refinement = false;
        }
    }

    pub(super) fn accepted_unmeasured(&self) -> bool {
        self.accepted.unmeasured
    }

    pub(crate) fn commit(&mut self, nodes: &[Rect]) {
        for entry in &mut self.pending.rows {
            let direction = match &entry.geometry {
                Geometry::Owned(local) => local[0].direction,
                Geometry::Shared(index) => self.accepted.geometry(*index).direction,
            };
            entry.capture(nodes, direction);
        }
        self.pending.rows.sort_unstable_by_key(|entry| entry.key);
        for (index, entry) in self.pending.rows.iter_mut().enumerate() {
            if let Geometry::Shared(old_index) = entry.geometry {
                let old = &mut self.accepted.rows[old_index].geometry;
                entry.geometry = match old {
                    Geometry::Owned(_) => std::mem::replace(old, Geometry::Shared(index)),
                    Geometry::Shared(owner) => Geometry::Shared(*owner),
                };
            }
        }
        #[cfg(feature = "orthogonal-refinement")]
        if self.replayed_refinement {
            self.pending.refinement = self.accepted.refinement.take();
        }
        self.accepted = std::mem::take(&mut self.pending);
        self.pause();
    }

    #[cfg(feature = "orthogonal-refinement")]
    pub(crate) fn replay_refinement(
        &mut self,
        graph: &Graph,
        output: &LayoutOutput,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Refinement>> {
        let Some(snapshot) = &self.accepted.refinement else {
            return Ok(None);
        };
        let replay = work
            .compare(|work| optional_allocation(snapshot.replay(graph, output, options, work)))?
            .flatten();
        self.replayed_refinement = replay.is_some();
        Ok(replay)
    }

    #[cfg(feature = "orthogonal-refinement")]
    pub(crate) fn remember_refinement(
        &mut self,
        graph: &Graph,
        output: &LayoutOutput,
        options: &Options,
        refinement: &Refinement,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let available = self.pending_limit.saturating_sub(self.pending.bytes());
        if !self.pending.rows.is_empty() && available > 0 {
            self.pending.refinement = work
                .compare(|work| {
                    optional_allocation(RefinementSnapshot::new(
                        graph, output, options, refinement, available, work,
                    ))
                })?
                .flatten();
        }
        Ok(())
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.accepted.bytes()
    }

    pub(crate) fn trim(&mut self, limit: usize) {
        if capacity_bytes(&self.accepted.rows) > limit {
            self.accepted = Entries::default();
        }
        #[cfg(feature = "orthogonal-refinement")]
        if self.accepted.bytes() > limit {
            self.accepted.refinement = None;
        }
        while self.accepted.bytes() > limit {
            self.accepted.remove_last();
        }
        if self.accepted.rows.is_empty() {
            self.accepted = Entries::default();
        }
    }

    pub(super) fn active_for(&self, component: &Component) -> bool {
        self.active
            && !component.boundaries
            && !component.pinned
            && !component.group_proxies
            && (!component.links.is_empty()
                || !component.loops.is_empty()
                || !component.constraints.is_empty())
    }

    pub(super) fn reuse(
        &self,
        component: &Component,
        graph: &Graph,
        options: Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<ReusedLayout>> {
        let entries = &self.accepted.rows;
        let Some(first) = component.nodes.first().filter(|_| !entries.is_empty()) else {
            return Ok(None);
        };
        let (Some(hint), Some(order)) = (first.position_hint, first.order_hint) else {
            return Ok(None);
        };
        let key = Key::new(order.cross_key, hint.center, component);
        work.compare(|work| {
            work.visit(entries.len().ilog2() as usize + 1)?;
            let Ok(index) = entries.binary_search_by_key(&key, |entry| entry.key) else {
                return Ok(None);
            };
            if index > 0 && entries[index - 1].key == key
                || entries.get(index + 1).is_some_and(|entry| entry.key == key)
            {
                // An ambiguous first witness has no unique candidate.
                return Ok(None);
            }
            let owner = self.accepted.geometry_owner(index);
            optional_allocation(entries[index].reuse(
                owner,
                self.accepted.geometry(owner),
                component,
                graph,
                options,
                work,
            ))
        })
        .map(Option::flatten)
    }

    pub(super) fn geometry(&self, index: usize) -> &LocalGeometry {
        self.accepted.geometry(index)
    }

    pub(super) fn remember(
        &mut self,
        component: &Component,
        graph: &Graph,
        options: Options,
        (tile, stats, editor_choice): (&super::pack::Tile, LayoutStats, bool),
        measured: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        if !options.capture_node_ranks {
            return Ok(());
        }
        let left = self.pending_limit.saturating_sub(self.pending.bytes());
        let Some(left) = left.checked_sub(ENTRY_WEIGHT + GEOMETRY_WEIGHT) else {
            return Ok(());
        };
        // Prepay the publication sort and witness update. Publication follows the final work check.
        let sort_cost = (self.pending_limit / ENTRY_WEIGHT).ilog2() as usize + 1;
        let entry = work.compare(|work| {
            work.visit(sort_cost)?;
            optional_allocation(Entry::new(
                component,
                graph,
                options,
                (tile, stats, editor_choice),
                left,
                work,
            ))
        })?;
        if let Some(Some(entry)) = entry {
            self.pending.push(entry, measured, self.pending_limit);
        }
        Ok(())
    }

    pub(super) fn remember_reused(
        &mut self,
        ids: &[u32],
        index: usize,
        measured: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let available = self.pending_limit.saturating_sub(self.pending.bytes());
        let geometry = self.accepted.geometry(index);
        let required = geometry
            .bytes
            .saturating_add(ids.len().saturating_mul(Witness::WEIGHT))
            .saturating_add(ENTRY_WEIGHT);
        if required > available {
            return Ok(());
        }
        let sort_cost = (self.pending_limit / ENTRY_WEIGHT).ilog2() as usize + 1;
        let entry = work.compare(|work| {
            work.visit(sort_cost)?;
            optional_allocation(
                Entry::with_geometry(ids, Geometry::Shared(index), geometry, work).map(Some),
            )
        })?;
        if let Some(Some(entry)) = entry {
            self.pending.push(entry, measured, self.pending_limit);
        }
        Ok(())
    }
}

fn optional_allocation<T>(result: LayoutResult<Option<T>>) -> LayoutResult<Option<T>> {
    match result {
        Err(LayoutError::AllocationLimit) => Ok(None),
        result => result,
    }
}

#[derive(Default, Debug)]
struct Entries {
    rows: Vec<Entry>,
    bytes: usize,
    unmeasured: bool,
    #[cfg(feature = "orthogonal-refinement")]
    refinement: Option<RefinementSnapshot>,
}

impl Entries {
    fn geometry_owner(&self, index: usize) -> usize {
        match self.rows[index].geometry {
            Geometry::Owned(_) => index,
            Geometry::Shared(owner) => owner,
        }
    }

    fn geometry(&self, index: usize) -> &LocalGeometry {
        let Geometry::Owned(local) = &self.rows[self.geometry_owner(index)].geometry else {
            unreachable!("a shared snapshot refers directly to its owner");
        };
        &local[0]
    }

    fn bytes(&self) -> usize {
        let bytes = capacity_bytes(&self.rows).saturating_add(self.bytes);
        #[cfg(feature = "orthogonal-refinement")]
        let bytes = bytes.saturating_add(self.refinement.as_ref().map_or(0, |scene| scene.bytes));
        bytes
    }

    fn remove_last(&mut self) {
        self.bytes -= self.rows.pop().unwrap().bytes();
    }

    fn push(&mut self, entry: Entry, measured: bool, limit: usize) {
        let available = limit.saturating_sub(self.bytes.saturating_add(entry.bytes()));
        let slots = available / ENTRY_WEIGHT;
        let len = self.rows.len();
        if self.rows.capacity() > slots || len == slots {
            return;
        }
        if len == self.rows.capacity() {
            let capacity = len.max(2).saturating_mul(2).min(slots);
            if self.rows.try_reserve_exact(capacity - len).is_err() {
                return;
            }
        }
        if self.rows.capacity() <= slots {
            self.bytes += entry.bytes();
            self.unmeasured |= !measured;
            self.rows.push(entry);
        }
    }
}

pub(super) struct LocalLayout {
    pub(super) drawing: Drawing,
    pub(super) ranks: Vec<u32>,
    pub(super) stats: LayoutStats,
    pub(super) editor_choice: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    absolute_cross: u64,
    relative: (u64, u64),
    nodes: usize,
    edges: usize,
}

impl Key {
    fn new(cross: f64, relative: Point, component: &Component) -> Self {
        Self {
            absolute_cross: cross.to_bits(),
            relative: (relative.x.to_bits(), relative.y.to_bits()),
            nodes: component.nodes.len(),
            edges: component.links.len() + component.loops.len(),
        }
    }
}

#[derive(Debug)]
struct Entry {
    key: Key,
    witnesses: Vec<Witness>,
    geometry: Geometry,
    geometry_bytes: usize,
}

#[derive(Debug)]
enum Geometry {
    Owned(Vec<LocalGeometry>),
    Shared(usize),
}

#[derive(Debug)]
pub(super) struct LocalGeometry {
    direction: Direction,
    options: Options,
    pub(super) nodes: Vec<Node>,
    pub(super) edges: Vec<LocalEdge>,
    pub(super) points: Vec<RoutePoint>,
    constraints: Vec<Constraint>,
    pub(super) stats: LayoutStats,
    pub(super) editor_choice: bool,
    pub(super) bounds: Rect,
    bytes: usize,
}

#[derive(Debug)]
struct Witness {
    output_id: usize,
    relative: Point,
    absolute_cross: f64,
}

#[derive(Debug)]
pub(super) struct Node {
    spec: NodeSpec,
    pub(super) rect: Rect,
    pub(super) rank: u32,
    incident_signature: u64,
}

#[derive(Debug)]
pub(super) struct LocalEdge {
    spec: EdgeSpec,
    pub(super) geometry: EdgeGeometry,
    pub(super) points: Range<usize>,
}

pub(super) struct ReusedLayout {
    pub(super) geometry: usize,
    pub(super) edges: Vec<(u32, Vec<RoutePoint>)>,
}

#[cfg(feature = "orthogonal-refinement")]
#[derive(Debug)]
struct Edge {
    spec: EdgeSpec,
    geometry: EdgeGeometry,
}

/// Global routing shares obstacles and prior routes across packed components. Replay requires
/// the same packed scene, and the local routes remain available for packing and edited scenes.
#[cfg(feature = "orthogonal-refinement")]
#[derive(Debug)]
struct RefinementSnapshot {
    bounds: Size,
    nodes: Vec<Rect>,
    edges: Vec<Edge>,
    spacing: f64,
    grid_limit: usize,
    refined: Refinement,
    bytes: usize,
}

#[cfg(feature = "orthogonal-refinement")]
impl RefinementSnapshot {
    fn new(
        graph: &Graph,
        output: &LayoutOutput,
        options: &Options,
        refinement: &Refinement,
        limit: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        let mut bytes = output
            .nodes
            .len()
            .saturating_mul(Rect::WEIGHT)
            .saturating_add(output.edges.len().saturating_mul(EDGE_WEIGHT))
            .saturating_add(
                refinement
                    .changes
                    .len()
                    .saturating_mul(Option::<Vec<RoutePoint>>::WEIGHT),
            );
        for points in output
            .edges
            .iter()
            .map(|edge| &edge.points)
            .chain(refinement.changes.iter().flatten())
        {
            work.visit(1)?;
            bytes = bytes.saturating_add(points.len().saturating_mul(ROUTE_POINT_WEIGHT));
            if bytes > limit {
                return Ok(None);
            }
        }

        work.charge(output.nodes.len() + output.edges.len())?;
        let mut nodes = reserved(output.nodes.len())?;
        nodes.extend_from_slice(&output.nodes);
        let mut edges = reserved(output.edges.len())?;
        for (&spec, geometry) in graph.edges.iter().zip(&output.edges) {
            edges.push(Edge {
                spec,
                geometry: copy_edge(geometry, work)?,
            });
        }
        let refined = copy_refinement(refinement, work)?;
        let mut bytes =
            capacity_bytes(&nodes) + capacity_bytes(&edges) + capacity_bytes(&refined.changes);
        for points in edges
            .iter()
            .map(|edge| &edge.geometry.points)
            .chain(refined.changes.iter().flatten())
        {
            bytes = bytes.saturating_add(capacity_bytes(points));
        }
        Ok((bytes <= limit).then_some(Self {
            bounds: output.bounds,
            nodes,
            edges,
            spacing: options.spacing.edge,
            grid_limit: options.caps.max_ortho_grid_nodes,
            refined,
            bytes,
        }))
    }

    fn replay(
        &self,
        graph: &Graph,
        output: &LayoutOutput,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Refinement>> {
        if self.spacing.to_bits() != options.spacing.edge.to_bits()
            || self.grid_limit != options.caps.max_ortho_grid_nodes
            || size_bits(self.bounds) != size_bits(output.bounds)
            || self.nodes.len() != output.nodes.len()
            || self.edges.len() != output.edges.len()
        {
            return Ok(None);
        }
        for (a, b) in self.nodes.iter().zip(&output.nodes) {
            work.visit(1)?;
            let bits = |r: &Rect| [r.x, r.y, r.width, r.height].map(f64::to_bits);
            if bits(a) != bits(b) {
                return Ok(None);
            }
        }
        for ((saved, spec), geometry) in self.edges.iter().zip(&graph.edges).zip(&output.edges) {
            work.visit(1)?;
            if !same_edge(saved.spec, *spec) || !same_route(&saved.geometry, geometry, work)? {
                return Ok(None);
            }
        }
        copy_refinement(&self.refined, work).map(Some)
    }
}

impl Entry {
    fn new(
        c: &Component,
        graph: &Graph,
        options: Options,
        (tile, stats, editor_choice): (&super::pack::Tile, LayoutStats, bool),
        limit: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        let (drawing, ranks) = tile.owned();
        let n = c.nodes.len();
        let m = drawing.edges.len();
        let constraints_len = c.constraints.len();
        let mut bytes = n
            .saturating_mul(NODE_WEIGHT + Witness::WEIGHT)
            .saturating_add(m.saturating_mul(LocalEdge::WEIGHT))
            .saturating_add(constraints_len.saturating_mul(CONSTRAINT_WEIGHT));
        if bytes > limit {
            return Ok(None);
        }
        let mut point_count = 0usize;
        for (_, route) in &drawing.edges {
            work.visit(1)?;
            bytes = bytes.saturating_add(route.points.len().saturating_mul(ROUTE_POINT_WEIGHT));
            if bytes > limit {
                return Ok(None);
            }
            point_count = point_count
                .checked_add(route.points.len())
                .ok_or(crate::WorkError::ArithmeticOverflow)?;
        }

        work.charge(
            n.checked_add(m)
                .and_then(|len| len.checked_add(constraints_len))
                .ok_or(crate::WorkError::ArithmeticOverflow)?,
        )?;
        let mut nodes = reserved(n)?;
        for ((&spec, &rect), &rank) in c.nodes.iter().zip(&drawing.nodes).zip(ranks) {
            work.visit(1)?;
            let Some(incident_signature) = spec.solver.current_incident_signature else {
                return Ok(None);
            };
            nodes.push(Node {
                spec: node_spec(spec),
                rect,
                rank,
                incident_signature,
            });
        }
        let mut edges = reserved(m)?;
        work.charge(point_count)?;
        let mut points = reserved(point_count)?;
        for ((id, geometry), (from, to, occurrence)) in drawing.edges.iter().zip(occurrences(c)) {
            work.visit(1)?;
            if *id != occurrence {
                return Ok(None);
            }
            let start = points.len();
            for chunk in geometry.points.chunks(128) {
                work.check()?;
                points.extend_from_slice(chunk);
            }
            edges.push(LocalEdge {
                spec: edge_spec(graph, from, to, occurrence),
                geometry: EdgeGeometry {
                    points: Vec::new(),
                    ..*geometry
                },
                points: start..points.len(),
            });
        }
        if edges.len() != m || m != c.links.len() + c.loops.len() {
            return Ok(None);
        }
        let mut constraints = reserved(constraints_len)?;
        for &constraint in &c.constraints {
            work.visit(1)?;
            constraints.push(constraint);
        }
        let bytes = GEOMETRY_WEIGHT
            .saturating_add(capacity_bytes(&nodes))
            .saturating_add(capacity_bytes(&edges))
            .saturating_add(capacity_bytes(&constraints))
            .saturating_add(capacity_bytes(&points));
        work.visit(1)?;
        let mut snapshot = reserved(1)?;
        snapshot.push(LocalGeometry {
            direction: graph.direction,
            options: cache_options(options),
            nodes,
            edges,
            points,
            constraints,
            stats,
            editor_choice,
            bounds: tile.bounds(),
            bytes,
        });
        let local = &snapshot[0];
        let (key, witnesses) = Self::witnesses(tile.ids(), local, work)?;
        Ok(Some(Self {
            key,
            witnesses,
            geometry: Geometry::Owned(snapshot),
            geometry_bytes: bytes,
        }))
    }

    fn with_geometry(
        ids: &[u32],
        geometry: Geometry,
        local: &LocalGeometry,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let (key, witnesses) = Self::witnesses(ids, local, work)?;
        Ok(Self {
            key,
            witnesses,
            geometry,
            geometry_bytes: local.bytes,
        })
    }

    fn witnesses(
        ids: &[u32],
        local: &LocalGeometry,
        work: &mut Work<'_>,
    ) -> LayoutResult<(Key, Vec<Witness>)> {
        work.charge(ids.len())?;
        let mut witnesses = reserved(ids.len())?;
        for &id in ids {
            work.visit(3)?;
            witnesses.push(Witness {
                output_id: id as usize,
                relative: Point::default(),
                absolute_cross: 0.0,
            });
        }
        Ok((
            Key {
                nodes: local.nodes.len(),
                edges: local.edges.len(),
                ..Key::default()
            },
            witnesses,
        ))
    }

    fn bytes(&self) -> usize {
        self.geometry_bytes
            .saturating_add(capacity_bytes(&self.witnesses))
    }

    fn capture(&mut self, nodes: &[Rect], direction: Direction) {
        let origin = self.witnesses.iter().fold(
            Point {
                x: f64::INFINITY,
                y: f64::INFINITY,
            },
            |origin, node| {
                let rect = nodes[node.output_id];
                Point {
                    x: origin.x.min(rect.x),
                    y: origin.y.min(rect.y),
                }
            },
        );
        for node in &mut self.witnesses {
            let center = nodes[node.output_id].center();
            node.relative = Point {
                x: center.x - origin.x,
                y: center.y - origin.y,
            };
            node.absolute_cross = match direction.axis() {
                Axis::Vertical => center.x,
                Axis::Horizontal => center.y,
            };
        }
        let first = &self.witnesses[0];
        self.key.absolute_cross = first.absolute_cross.to_bits();
        self.key.relative = (first.relative.x.to_bits(), first.relative.y.to_bits());
    }

    fn reuse(
        &self,
        owner: usize,
        local: &LocalGeometry,
        c: &Component,
        graph: &Graph,
        options: Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<ReusedLayout>> {
        let options_key = cache_options(options);
        if local.direction != graph.direction
            || local.options != options_key
            || spacing_bits(local.options) != spacing_bits(options_key)
            || local.constraints.len() != c.constraints.len()
        {
            return Ok(None);
        }
        for (current, old) in c.constraints.iter().zip(&local.constraints) {
            work.visit(1)?;
            if current != old {
                return Ok(None);
            }
        }
        for (i, ((node, old), witness)) in c
            .nodes
            .iter()
            .zip(&local.nodes)
            .zip(&self.witnesses)
            .enumerate()
        {
            work.visit(1)?;
            let (Some(position), Some(order)) = (node.position_hint, node.order_hint) else {
                return Ok(None);
            };
            // The flat solvers use declaration order and its ties. Dense NodeIds and the
            // absolute sequence values may shift when another component is edited.
            let same_declaration = (i == 0
                || c.nodes[i - 1].seq.cmp(&node.seq)
                    == local.nodes[i - 1].spec.seq.cmp(&old.spec.seq))
                && (node.seq == u32::MAX) == (old.spec.seq == u32::MAX);
            let mut spec = node_spec(*node);
            spec.seq = old.spec.seq;
            if !same_declaration
                || spec != old.spec
                || spec.solver != old.spec.solver
                || node_bits(spec) != node_bits(old.spec)
                || node.solver.current_incident_signature != Some(old.incident_signature)
                || !node
                    .position_hint_in(local.direction, old.rank)
                    .is_some_and(|(_, unchanged)| unchanged)
                || position.center != witness.relative
                || order.cross_key != witness.absolute_cross
            {
                return Ok(None);
            }
        }
        work.charge(local.edges.len())?;
        let mut edges = reserved(local.edges.len())?;
        for ((from, to, id), old) in occurrences(c).zip(&local.edges) {
            work.visit(1)?;
            if !same_edge(edge_spec(graph, from, to, id), old.spec) {
                return Ok(None);
            }
            edges.push((id, reserved(old.points.len())?));
        }
        Ok(Some(ReusedLayout {
            geometry: owner,
            edges,
        }))
    }
}

fn cache_options(mut options: Options) -> Options {
    options.capture_node_ranks = false;
    options
}

fn spacing_bits(options: Options) -> [u64; 11] {
    let s = options.spacing;
    [
        s.node,
        s.rank,
        s.component,
        s.edge,
        s.loop_gap,
        s.corner_clearance,
        s.port_pitch,
        s.min_port_pitch,
        s.end_label_across,
        s.end_label_along,
        s.port_sep,
    ]
    .map(f64::to_bits)
}

fn node_spec(mut spec: NodeSpec) -> NodeSpec {
    spec.order_hint = None;
    spec.order_hint_direction = None;
    spec.position_hint = None;
    spec.solver.current_incident_signature = None;
    spec
}

fn size_bits(size: Size) -> [u64; 2] {
    [size.width.to_bits(), size.height.to_bits()]
}

fn node_bits(node: NodeSpec) -> ([u64; 2], [Option<u64>; 4]) {
    (
        size_bits(node.size),
        [
            node.port_span,
            node.perpendicular_port_span,
            node.anchor_y,
            node.solver.internal_cross_key,
        ]
        .map(|v| v.map(f64::to_bits)),
    )
}

fn occurrences(c: &Component) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
    c.links
        .iter()
        .map(|edge| (edge.from, edge.to, edge.edge))
        .chain(c.loops.iter().map(|edge| (edge.node, edge.node, edge.edge)))
}

fn edge_spec(graph: &Graph, from: u32, to: u32, occurrence: u32) -> EdgeSpec {
    let mut spec = graph.edges[occurrence as usize];
    spec.source = NodeId(from).into();
    spec.target = NodeId(to).into();
    spec
}

fn same_edge(a: EdgeSpec, b: EdgeSpec) -> bool {
    let labels = |e: EdgeSpec| [e.label, e.start_label, e.end_label].map(|s| s.map(size_bits));
    let markers = |e: EdgeSpec| {
        [
            e.start_marker.width,
            e.start_marker.length,
            e.end_marker.width,
            e.end_marker.length,
        ]
        .map(f64::to_bits)
    };
    let offset = |port| match port {
        PortSideHint::FixedOffset { offset, .. } => Some(offset.to_bits()),
        _ => None,
    };
    a == b
        && labels(a) == labels(b)
        && markers(a) == markers(b)
        && a.shaft_width.to_bits() == b.shaft_width.to_bits()
        && a.raw_marker_runways().map(f64::to_bits) == b.raw_marker_runways().map(f64::to_bits)
        && a.weight.to_bits() == b.weight.to_bits()
        && offset(a.source_port) == offset(b.source_port)
        && offset(a.target_port) == offset(b.target_port)
}

#[cfg(feature = "orthogonal-refinement")]
fn same_route(a: &EdgeGeometry, b: &EdgeGeometry, work: &mut Work<'_>) -> LayoutResult<bool> {
    let labels = |e: &EdgeGeometry| {
        [e.label_center, e.start_label_center, e.end_label_center]
            .map(|p| p.map(|p| [p.x.to_bits(), p.y.to_bits()]))
    };
    if a.ports != b.ports
        || a.shared_bus != b.shared_bus
        || labels(a) != labels(b)
        || a.points.len() != b.points.len()
    {
        return Ok(false);
    }
    work.charge(a.points.len())?;
    Ok(a.points.iter().zip(&b.points).all(|(a, b)| {
        a.axis == b.axis
            && a.kind == b.kind
            && a.x.to_bits() == b.x.to_bits()
            && a.y.to_bits() == b.y.to_bits()
    }))
}

#[cfg(feature = "orthogonal-refinement")]
fn copy_refinement(refinement: &Refinement, work: &mut Work<'_>) -> LayoutResult<Refinement> {
    work.charge(refinement.changes.len())?;
    let mut changes = reserved(refinement.changes.len())?;
    for change in &refinement.changes {
        let points = change.as_ref().map(|p| copy_points(p, work)).transpose()?;
        changes.push(points);
    }
    Ok(Refinement {
        changes,
        crossings: refinement.crossings,
    })
}

#[cfg(feature = "orthogonal-refinement")]
fn copy_points(route: &[RoutePoint], work: &mut Work<'_>) -> LayoutResult<Vec<RoutePoint>> {
    work.charge(route.len())?;
    let mut points = reserved(route.len())?;
    for chunk in route.chunks(128) {
        work.check()?;
        points.extend_from_slice(chunk);
    }
    Ok(points)
}

#[cfg(feature = "orthogonal-refinement")]
fn copy_edge(edge: &EdgeGeometry, work: &mut Work<'_>) -> LayoutResult<EdgeGeometry> {
    Ok(EdgeGeometry {
        points: copy_points(&edge.points, work)?,
        ..*edge
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LayoutScratch, NoopWorkControl, OrderHint, PositionHint, RankConstraint, WorkControl,
        WorkError, layout, layout_geometry_with_control, layout_with_control,
    };

    #[derive(Default)]
    struct Meter(u64);

    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.0 += units;
            Ok(())
        }

        fn try_charge_optional(&mut self, units: u64, _: u64) -> Result<bool, WorkError> {
            self.charge(units)?;
            Ok(true)
        }
    }

    fn edge(from: u32, to: u32) -> EdgeSpec {
        EdgeSpec::new(NodeId(from).into(), NodeId(to).into())
    }

    fn measured_graph(direction: Direction) -> Graph {
        let mut graph = Graph {
            direction,
            edges: vec![
                edge(0, 1),
                edge(2, 3),
                edge(2, 3),
                edge(3, 4),
                edge(2, 4),
                edge(4, 4),
            ],
            ..Graph::default()
        };
        graph.nodes = (0..5)
            .map(|id| {
                let mut node = NodeSpec::new(
                    Size {
                        width: 40. + f64::from(id),
                        height: 30.,
                    },
                    id,
                );
                node.set_current_incident_signature(Some(u64::from(80 + id)));
                node
            })
            .collect();
        graph.edges[1].label = Some(Size {
            width: 20.,
            height: 10.,
        });
        graph.edges[4].end_marker.length = 10.;
        graph.edges[4].end_marker.width = 8.;
        graph.edges[5].label = Some(Size {
            width: 18.,
            height: 12.,
        });
        graph
    }

    fn options() -> Options {
        Options {
            capture_node_ranks: true,
            reuse_unchanged_components: true,
            inline_labels: true,
            ..Options::default()
        }
    }

    fn restore(graph: &mut Graph, previous: &LayoutOutput, nodes: &[usize], offset: usize) {
        let origin = nodes.iter().fold(
            Point {
                x: f64::INFINITY,
                y: f64::INFINITY,
            },
            |origin, &i| Point {
                x: origin.x.min(previous.nodes[i].x),
                y: origin.y.min(previous.nodes[i].y),
            },
        );
        for &i in nodes {
            let node = &mut graph.nodes[i + offset];
            let bounds = previous.nodes[i];
            let center = bounds.center();
            node.order_hint_direction = Some(graph.direction);
            node.order_hint = Some(OrderHint {
                rank: previous.node_ranks[i] as i32,
                cross_key: match graph.direction.axis() {
                    Axis::Vertical => center.x,
                    Axis::Horizontal => center.y,
                },
            });
            let sig = node.solver.current_incident_signature;
            node.set_position_hint(
                PositionHint {
                    center: Point {
                        x: center.x - origin.x,
                        y: center.y - origin.y,
                    },
                    size: Size {
                        width: bounds.width,
                        height: bounds.height,
                    },
                    incident_signature: sig,
                },
                sig,
            );
        }
    }

    #[cfg(feature = "orthogonal-refinement")]
    #[test]
    fn unchanged_orthogonal_scene_replays_the_accepted_routes() {
        let mut graph = measured_graph(Direction::Down);
        let options = Options {
            routing: crate::RoutingStyle::Orthogonal,
            ..options()
        };
        let mut scratch = LayoutScratch::default();
        let refined =
            layout_with_control(&graph, &options, &mut scratch, &mut Meter::default()).unwrap();
        let mut layered = options;
        layered.caps.max_ortho_grid_nodes = 0;
        assert_ne!(refined.edges, layout(&graph, &layered).unwrap().edges);
        assert!(
            scratch
                .frame()
                .expanded
                .component_cache
                .accepted
                .refinement
                .is_some()
        );
        restore(&mut graph, &refined, &[0, 1], 0);
        restore(&mut graph, &refined, &[2, 3, 4], 0);

        let mut replay_work = Meter::default();
        let replay = layout_with_control(&graph, &options, &mut scratch, &mut replay_work).unwrap();
        assert_eq!(replay, refined);
        let snapshot = scratch
            .frame()
            .expanded
            .component_cache
            .accepted
            .refinement
            .take()
            .unwrap();
        let mut reroute_work = Meter::default();
        let rerouted =
            layout_with_control(&graph, &options, &mut scratch, &mut reroute_work).unwrap();
        assert_eq!(rerouted, layout(&graph, &layered).unwrap());
        assert!(replay_work.0 < reroute_work.0);

        // Added bodies can disable the global pass while the original components still match.
        scratch.frame().expanded.component_cache.accepted.refinement = Some(snapshot);
        graph.nodes.resize(513, NodeSpec::new(Size::default(), 5));
        let over_limit =
            layout_with_control(&graph, &options, &mut scratch, &mut Meter::default()).unwrap();
        assert_eq!(over_limit, layout(&graph, &layered).unwrap());
        assert!(
            scratch
                .frame()
                .expanded
                .component_cache
                .accepted
                .refinement
                .is_none()
        );
    }

    #[test]
    fn accepted_component_reuses_geometry_and_statistics_after_occurrences_shift() {
        for direction in [
            Direction::Down,
            Direction::Up,
            Direction::Right,
            Direction::Left,
        ] {
            let mut graph = measured_graph(direction);
            graph.edges.remove(0);
            graph.rank_constraints = [(0, 1), (2, 4)]
                .map(|(from, to)| RankConstraint::new(NodeId(from).into(), NodeId(to).into(), 1))
                .to_vec();
            let options = options();
            let mut scratch = LayoutScratch::default();
            let before =
                layout_with_control(&graph, &options, &mut scratch, &mut Meter::default()).unwrap();
            assert_eq!(
                scratch.frame().expanded.component_cache.accepted.rows.len(),
                2
            );

            for node in &mut graph.nodes {
                node.seq += 10;
            }
            graph.nodes.insert(
                0,
                NodeSpec::new(
                    Size {
                        width: 55.,
                        height: 26.,
                    },
                    0,
                ),
            );
            let shift = |endpoint| match endpoint {
                crate::Endpoint::Node(NodeId(id)) => NodeId(id + 1).into(),
                crate::Endpoint::Group(_) => unreachable!(),
            };
            for spec in &mut graph.edges {
                spec.source = shift(spec.source);
                spec.target = shift(spec.target);
            }
            for constraint in &mut graph.rank_constraints {
                constraint.source = shift(constraint.source);
                constraint.target = shift(constraint.target);
            }
            graph.edges.insert(0, edge(0, 0));
            graph.nodes[2].size.width += 25.;
            restore(&mut graph, &before, &[2, 3, 4], 1);

            let (mut warm, mut cold) = (Meter::default(), Meter::default());
            let reused = layout_with_control(&graph, &options, &mut scratch, &mut warm).unwrap();
            let solved =
                layout_with_control(&graph, &options, &mut LayoutScratch::default(), &mut cold)
                    .unwrap();
            assert_eq!(reused, solved);
            assert!(warm.0 < cold.0, "{direction:?}: {} >= {}", warm.0, cold.0);
            assert!(scratch.retained_bytes() <= 2 * 1024 * 1024);
            println!(
                "{direction:?}: component replay {} → {} work units",
                cold.0, warm.0
            );
        }
    }

    #[test]
    fn cache_requires_every_witness_and_exact_local_specification() {
        let mut graph = measured_graph(Direction::Down);
        graph.rank_constraints = [(2, 3), (3, 4)]
            .map(|(from, to)| RankConstraint::new(NodeId(from).into(), NodeId(to).into(), 1))
            .to_vec();
        let options = options();
        let mut scratch = LayoutScratch::default();
        let before =
            layout_with_control(&graph, &options, &mut scratch, &mut NoopWorkControl).unwrap();
        restore(&mut graph, &before, &[2, 3, 4], 0);

        let entry_matches = |graph: &Graph, options: Options, scratch: &mut LayoutScratch| {
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            work.charge(1000).unwrap();
            let components =
                super::super::validate::components(graph, &options, &mut work).unwrap();
            scratch
                .frame()
                .expanded
                .component_cache
                .reuse(&components[1], graph, options, &mut work)
                .unwrap()
                .is_some()
        };
        assert!(entry_matches(&graph, options, &mut scratch));
        for change in [
            |g: &mut Graph| g.nodes[3].position_hint.as_mut().unwrap().center.y += 1.,
            |g: &mut Graph| g.nodes[3].order_hint.as_mut().unwrap().cross_key += 1.,
            |g: &mut Graph| g.nodes[3].order_hint.as_mut().unwrap().rank += 1,
            |g: &mut Graph| g.nodes[3].order_hint = None,
            |g: &mut Graph| g.nodes[3].order_hint_direction = Some(Direction::Right),
            |g: &mut Graph| g.nodes[3].position_hint = None,
            |g: &mut Graph| g.nodes[3].seq = g.nodes[2].seq,
            |g: &mut Graph| (g.nodes[2].seq, g.nodes[3].seq) = (g.nodes[3].seq, g.nodes[2].seq),
            |g: &mut Graph| g.nodes[3].set_current_incident_signature(Some(0)),
            |g: &mut Graph| {
                let node = &mut g.nodes[3];
                node.position_hint.as_mut().unwrap().incident_signature = Some(0);
                node.set_current_incident_signature(Some(0));
            },
            |g: &mut Graph| g.nodes[3].port_span = Some(1.),
            |g: &mut Graph| g.nodes[3].split_incoming_ports = true,
            |g: &mut Graph| g.edges[1].label.as_mut().unwrap().height += 1.,
            |g: &mut Graph| g.edges.swap(1, 2),
            |g: &mut Graph| g.rank_constraints[0].min_rank_span += 1,
            |g: &mut Graph| g.rank_constraints.swap(0, 1),
            |g: &mut Graph| g.rank_constraints.push(g.rank_constraints[0]),
            |g: &mut Graph| {
                g.rank_constraints.pop();
            },
            |g: &mut Graph| {
                let constraint = g.rank_constraints.pop().unwrap();
                g.edges
                    .push(EdgeSpec::new(constraint.source, constraint.target));
            },
        ] {
            let mut changed = graph.clone();
            change(&mut changed);
            assert!(!entry_matches(&changed, options, &mut scratch));
        }
        let mut capped = options;
        capped.caps.max_dummies -= 1;
        assert!(!entry_matches(&graph, capped, &mut scratch));
        let mut explicitly_replayed = options;
        explicitly_replayed.capture_node_ranks = false;
        assert!(entry_matches(&graph, explicitly_replayed, &mut scratch));

        // The public solve skips the cache even when a rankless key matches.
        let mut uncached = explicitly_replayed;
        uncached.reuse_unchanged_components = false;
        let (mut requested, mut disabled) = (Meter::default(), Meter::default());
        let rankless =
            layout_with_control(&graph, &explicitly_replayed, &mut scratch, &mut requested)
                .unwrap();
        assert!(rankless.node_ranks.is_empty());
        assert_eq!(
            rankless,
            layout_with_control(&graph, &uncached, &mut scratch, &mut disabled).unwrap()
        );
        assert_eq!(requested.0, disabled.0);

        graph.rank_constraints[0].min_rank_span += 1;
        let edited =
            layout_with_control(&graph, &options, &mut scratch, &mut NoopWorkControl).unwrap();
        assert_eq!(edited, layout(&graph, &options).unwrap());
    }

    #[test]
    fn inactive_uncommitted_and_over_cap_frames_preserve_the_accepted_cache() {
        let graph = measured_graph(Direction::Down);
        let options = options();
        let mut scratch = LayoutScratch::default();
        let first =
            layout_with_control(&graph, &options, &mut scratch, &mut NoopWorkControl).unwrap();
        let cached = scratch.frame().expanded.component_cache.retained_bytes();
        assert!(cached > 0);
        {
            let mut frame = scratch.frame();
            frame.begin_components();
            let mut unknown = measured_graph(Direction::Right);
            unknown.nodes[3].size.width += 11.;
            super::super::run(
                &unknown,
                &options,
                frame.expanded,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap();
            assert!(!frame.expanded.component_cache.pending.rows.is_empty());
            frame.pause_components();
            super::super::run(
                &graph,
                &options,
                frame.expanded,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap();
        }
        assert_eq!(
            scratch.frame().expanded.component_cache.retained_bytes(),
            cached
        );
        let mut inactive = options;
        inactive.reuse_unchanged_components = false;
        let (mut reused, mut fresh) = (Meter::default(), Meter::default());
        assert_eq!(
            layout_with_control(&graph, &inactive, &mut scratch, &mut reused).unwrap(),
            first
        );
        assert_eq!(
            layout_with_control(&graph, &inactive, &mut LayoutScratch::default(), &mut fresh)
                .unwrap(),
            first
        );
        assert_eq!(reused.0, fresh.0);
        let mut small = LayoutScratch::with_max_retained_bytes(cached - 1);
        assert_eq!(
            layout_with_control(&graph, &options, &mut small, &mut NoopWorkControl).unwrap(),
            layout(&graph, &options).unwrap()
        );
        assert!(small.retained_bytes() < cached);
        let mut zero = LayoutScratch::with_max_retained_bytes(0);
        assert_eq!(
            layout_with_control(&graph, &options, &mut zero, &mut NoopWorkControl).unwrap(),
            first
        );
        assert_eq!(zero.retained_bytes(), 0);
    }

    #[test]
    fn pending_snapshots_share_the_budget_with_the_accepted_snapshot() {
        let graph = measured_graph(Direction::Down);
        let options = options();
        let mut unrestricted = LayoutScratch::default();
        layout_with_control(&graph, &options, &mut unrestricted, &mut NoopWorkControl).unwrap();
        let capacity = unrestricted
            .frame()
            .expanded
            .component_cache
            .accepted
            .bytes();
        assert!(capacity > 0);

        let mut scratch = LayoutScratch::with_max_retained_bytes(capacity);
        layout_with_control(&graph, &options, &mut scratch, &mut NoopWorkControl).unwrap();
        let mut frame = scratch.frame();
        let accepted = frame.expanded.component_cache.accepted.bytes();
        assert!(accepted > 0);
        frame.begin_components();
        super::super::run(
            &graph,
            &options,
            frame.expanded,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        let cache = &frame.expanded.component_cache;
        assert_eq!(cache.accepted.bytes(), accepted);
        assert!(cache.pending.bytes() + accepted <= capacity);
    }

    fn crossing_graph() -> Graph {
        // Component 0: K_{3,3} with incident signatures (cached, always has routed crossings > 0).
        // Component 1: a larger uncached chain without incident signatures so `Expanded`'s core
        // workspace exceeds a tight retention limit while Component 0's cached snapshot still fits.
        let mut graph = Graph {
            direction: Direction::Down,
            nodes: (0..6)
                .map(|id| {
                    let mut node = NodeSpec::new(
                        Size {
                            width: 48.0,
                            height: 28.0,
                        },
                        id,
                    );
                    node.set_current_incident_signature(Some(u64::from(200 + id)));
                    node
                })
                .collect(),
            edges: Vec::new(),
            ..Graph::default()
        };
        for u in 0..3 {
            for v in 3..6 {
                graph.edges.push(edge(u, v));
            }
        }
        for id in 6..46u32 {
            graph.nodes.push(NodeSpec::new(
                Size {
                    width: 48.0,
                    height: 28.0,
                },
                id,
            ));
            if id > 6 {
                graph.edges.push(edge(id - 1, id));
            }
        }
        graph
    }

    #[test]
    fn geometry_eviction_does_not_corrupt_crossings_and_full_restores_reuse() {
        let base = crossing_graph();
        let options = options();
        let expected = layout(&base, &options).unwrap();
        assert!(expected.stats.routed_crossings > 0);

        // Measure the accepted snapshot size and the core Expanded size (after discarding stage
        // scratch) so we pick a limit that keeps `component_cache.accepted` while forcing
        // `Frame::drop` to reset `Expanded` (`used > limit`).
        let mut probe = LayoutScratch::default();
        layout_geometry_with_control(&base, &options, &mut probe, &mut NoopWorkControl).unwrap();
        let (accepted_bytes, core_bytes) = {
            let frame = probe.frame();
            let accepted = frame.expanded.component_cache.retained_bytes();
            let core = frame.expanded.retained_bytes() - frame.expanded.discard_stage_scratch();
            (accepted, core)
        };
        assert!(
            accepted_bytes > 0 && core_bytes > accepted_bytes,
            "expected core_bytes ({core_bytes}) > accepted_bytes ({accepted_bytes})"
        );

        let limit = accepted_bytes + (core_bytes - accepted_bytes) / 2;
        let mut scratch = LayoutScratch::with_max_retained_bytes(limit);
        let geom =
            layout_geometry_with_control(&base, &options, &mut scratch, &mut NoopWorkControl)
                .unwrap();
        assert_eq!(geom.nodes, expected.nodes);
        {
            let frame = scratch.frame();
            assert_eq!(frame.expanded.component_cache.accepted.rows.len(), 1);
            assert!(frame.expanded.component_cache.accepted_unmeasured());
            assert_eq!(frame.expanded.retained_bytes(), 0);
        }

        // Restore matching editor hints so the cache entry would hit if `unmeasured` were lost.
        let mut hinted = base.clone();
        restore(&mut hinted, &expected, &(0..6).collect::<Vec<_>>(), 0);

        // Scenario 1 (P0-4): Full solve after Geometry + Expanded eviction MUST recompute exact
        // routed_crossings instead of reusing the unmeasured `0`.
        let full =
            layout_with_control(&hinted, &options, &mut scratch, &mut NoopWorkControl).unwrap();
        assert_eq!(
            full.stats.routed_crossings, expected.stats.routed_crossings,
            "Full solve must not reuse unmeasured routed_crossings == 0 after scratch eviction"
        );
        assert!(
            !scratch
                .frame()
                .expanded
                .component_cache
                .accepted_unmeasured()
        );

        // Scenario 2 (P1-1): Once a Full solve commits measured entries, reuse is NOT latched off.
        let mut warm_scratch = LayoutScratch::default();
        layout_geometry_with_control(&base, &options, &mut warm_scratch, &mut NoopWorkControl)
            .unwrap();
        assert!(
            warm_scratch
                .frame()
                .expanded
                .component_cache
                .accepted_unmeasured()
        );
        let first_full =
            layout_with_control(&hinted, &options, &mut warm_scratch, &mut NoopWorkControl)
                .unwrap();
        assert_eq!(
            first_full.stats.routed_crossings,
            expected.stats.routed_crossings
        );
        assert!(
            !warm_scratch
                .frame()
                .expanded
                .component_cache
                .accepted_unmeasured()
        );

        // An interrupted Geometry solve must discard its unmeasured pending state without
        // tainting the accepted measured snapshot.
        struct FailAfter(u64);
        impl WorkControl for FailAfter {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                if units >= self.0 {
                    self.0 = 0;
                    return Err(WorkError::Interrupted);
                }
                self.0 -= units;
                Ok(())
            }
        }
        let mut interrupted = base.clone();
        interrupted.nodes[0].size.width += 7.0;
        let mut probe_geom = Meter::default();
        layout_geometry_with_control(
            &interrupted,
            &options,
            &mut LayoutScratch::default(),
            &mut probe_geom,
        )
        .unwrap();
        assert!(matches!(
            layout_geometry_with_control(
                &interrupted,
                &options,
                &mut warm_scratch,
                &mut FailAfter(probe_geom.0 / 2),
            ),
            Err(LayoutError::Work(WorkError::Interrupted))
        ));
        assert!(
            !warm_scratch
                .frame()
                .expanded
                .component_cache
                .accepted_unmeasured()
        );

        let (mut warm, mut cold) = (Meter::default(), Meter::default());
        let reused = layout_with_control(&hinted, &options, &mut warm_scratch, &mut warm).unwrap();
        let fresh =
            layout_with_control(&hinted, &options, &mut LayoutScratch::default(), &mut cold)
                .unwrap();
        assert_eq!(reused, fresh);
        assert_eq!(
            reused.stats.routed_crossings,
            expected.stats.routed_crossings
        );
        assert!(
            warm.0 < cold.0,
            "Full solve should reuse measured cache after earlier Geometry runs: {} >= {}",
            warm.0,
            cold.0
        );
    }
}
