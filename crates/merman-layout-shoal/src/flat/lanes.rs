//! Place all visible lane contents on one set of flat ranks.

use super::{
    Columns, Constraint, Drawing, Expanded, Link, bus, expand, extras, hub, order, pack,
    physical_side, position, refine, routing, validate,
};
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, Endpoint, Graph, LayoutError, LayoutOutput, LayoutStats,
    Options, Point, Rect, Side, Size, WidthPolicy, WorkError,
};
use std::borrow::Cow;

const PRECISION: LayoutError = LayoutError::Precision("layout exceeds coordinate precision");

#[derive(Clone, Copy)]
pub(crate) struct Column {
    pub(crate) min_width: f64,
    pub(crate) padding: [f64; 2],
}

/// Column slots with a physical span, excluding shells that only carry boundary ports.
pub(crate) struct ColumnOrder {
    active: Vec<usize>,
    ordinal: Vec<usize>,
}

impl ColumnOrder {
    pub(crate) fn new(
        columns: &[Column],
        owners: &[usize],
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.charge(columns.len())?;
        for &owner in owners {
            work.visit(1)?;
            if columns[owner].min_width == 0.0 {
                return Err(LayoutError::InvalidInput(
                    "a boundary-only swimlane cannot have items",
                ));
            }
        }
        let mut active = reserved(columns.len())?;
        let mut ordinal = reserved(columns.len())?;
        for (index, column) in columns.iter().enumerate() {
            work.visit(1)?;
            ordinal.push(active.len());
            if column.min_width > 0.0 {
                active.push(index);
            }
        }
        Ok(Self { active, ordinal })
    }

    pub(crate) fn neighbor(&self, column: usize, after: bool) -> Option<usize> {
        let index = self.ordinal[column];
        let neighbor = if after {
            index + usize::from(self.active.get(index) == Some(&column))
        } else {
            index.checked_sub(1)?
        };
        self.active.get(neighbor).copied()
    }
}

fn expanded_owners(
    g: &Expanded,
    items: &[usize],
    order: &ColumnOrder,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<usize>> {
    work.charge(g.rank.len())?;
    let mut owners = reserved(g.rank.len())?;
    owners.extend_from_slice(items);
    owners.resize(g.rank.len(), 0);
    for chain in &g.chains {
        work.visit(chain.len())?;
        let [first, inside @ .., last] = &**chain else {
            continue;
        };
        let (a, b) = (
            order.ordinal[owners[*first as usize]],
            order.ordinal[owners[*last as usize]],
        );
        let steps = (inside.len() + 1) as u64;
        for (i, &v) in inside.iter().enumerate() {
            // Ordinals and expanded vertex indices are bounded by u32. Interpolate by
            // logical rank so that an omitted or empty rank does not move a separator.
            let r0 = g.logical_rank[g.rank[*first as usize] as usize];
            let r1 = g.logical_rank[g.rank[*last as usize] as usize];
            let r = g.logical_rank[g.rank[v as usize] as usize];
            let portion = if r0 < r1 {
                (r - r0) as f64 / (r1 - r0) as f64
            } else {
                (i + 1) as f64 / steps as f64
            };
            let column = (a as f64 + (b as f64 - a as f64) * portion).round() as usize;
            owners[v as usize] = order.active[column];
        }
    }
    Ok(owners)
}

struct Placement {
    shells: Vec<[f64; 2]>,
    content: Vec<[f64; 2]>,
    shifts: Vec<f64>,
    span: f64,
}

pub(crate) struct LanePlacement<'a> {
    centers: &'a [f64],
    placement: &'a Placement,
    links: &'a [Link],
    reversed: &'a [bool],
    deferred: &'a [bool],
}

// These are the inputs consumed by the constrained rank-order pass, before any column
// insets or coordinates are assigned. Compare them exactly before reusing an order.
#[derive(PartialEq)]
struct OrderInput {
    nodes: Vec<(u32, Option<f64>, i8)>,
    ranks: Vec<u32>,
    layer_count: usize,
    widths: Vec<f64>,
    segments: Vec<(u32, u32, f32, f64, f64)>,
    constraints: Vec<(u32, u32)>,
    owners: Vec<usize>,
    caps: (u32, usize),
}

impl OrderInput {
    fn capture(
        g: &Expanded,
        c: &super::Component,
        owners: &[usize],
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let counts = [
            c.nodes.len(),
            g.rank.len(),
            g.from.len(),
            c.constraints.len(),
        ];
        let [nodes, vertices, edges, constraints] = counts;
        for count in counts {
            work.charge(count)?;
        }
        let mut input = Self {
            nodes: reserved(nodes)?,
            ranks: reserved(vertices)?,
            layer_count: g.layers.len(),
            widths: reserved(vertices)?,
            segments: reserved(edges)?,
            constraints: reserved(constraints)?,
            owners: reserved(vertices)?,
            caps: (options.caps.max_sweeps, options.caps.max_transpose_nodes),
        };
        input.nodes.extend(
            c.nodes
                .iter()
                .map(|node| (node.seq, node.effective_cross_key(), node.solver.pin)),
        );
        // Expansion inserts vertices in index order in each rank, including empty ranks.
        input.ranks.extend_from_slice(&g.rank);
        input.widths.extend_from_slice(&g.width);
        for i in 0..edges {
            input.segments.push((
                g.from[i],
                g.to[i],
                g.weight[i],
                g.source_offset[i],
                g.target_offset[i],
            ));
        }
        input
            .constraints
            .extend(c.constraints.iter().map(|c| (c.from, c.to)));
        input.owners.extend_from_slice(owners);
        Ok(input)
    }
}

/// Reuses a small, stateless root order between spacing trials of a single topology.
#[derive(Default)]
pub(crate) struct OrderCache {
    entry: Option<(OrderInput, Vec<u32>, u64)>,
}

impl OrderCache {
    fn order(
        &mut self,
        g: &mut Expanded,
        c: &super::Component,
        owners: &[usize],
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<u64> {
        const MAX_VERTICES: usize = 512;
        if g.rank.len() > MAX_VERTICES
            || g.from.len() > 4 * MAX_VERTICES
            || c.constraints.len() > 4 * MAX_VERTICES
        {
            return order::constrained_lanes(g, c, owners, options, work);
        }
        work.charge(c.nodes.len())?;
        if c.nodes
            .iter()
            .any(|node| node.editor_order_hint().is_some())
        {
            return order::constrained_lanes(g, c, owners, options, work);
        }
        let input = OrderInput::capture(g, c, owners, options, work)?;
        if let Some((previous, vertices, crossings)) = &self.entry {
            work.charge(previous.nodes.len())?;
            work.charge(previous.ranks.len())?;
            work.charge(previous.segments.len())?;
            work.charge(previous.constraints.len())?;
            if input == *previous {
                work.charge(vertices.len())?;
                let mut rest = vertices.as_slice();
                for row in &mut g.layers {
                    let (rank, tail) = rest.split_at(row.len());
                    row.copy_from_slice(rank);
                    rest = tail;
                }
                return Ok(*crossings);
            }
        }
        let crossings = order::constrained_lanes(g, c, owners, options, work)?;
        work.charge(g.rank.len())?;
        let mut vertices = reserved(g.rank.len())?;
        vertices.extend(g.layers.iter().flatten().copied());
        self.entry = Some((input, vertices, crossings));
        Ok(crossings)
    }
}

pub(crate) enum OrderSource<'a> {
    Fresh,
    Cached(&'a mut OrderCache),
    Retained(&'a RetainedOrder),
    RetainedOrCached(&'a RetainedOrder, &'a mut OrderCache),
}

/// Order of a completed lane drawing, addressed by real item and by edge waypoint rank.
pub(crate) struct RetainedOrder {
    nodes: usize,
    vertices: Vec<(usize, u32)>,
    chains: Vec<(u32, usize, usize)>,
}

impl RetainedOrder {
    fn ranks(g: &Expanded, nodes: usize, work: &mut Work<'_>) -> LayoutResult<Vec<usize>> {
        work.charge(g.layers.len())?;
        let mut ranks = reserved(g.layers.len())?;
        let mut real_rank = 0_usize;
        for row in &g.layers {
            work.visit(row.len() + 1)?;
            let real = row.iter().any(|&v| (v as usize) < nodes);
            if real {
                real_rank = real_rank
                    .checked_add(2)
                    .ok_or(WorkError::ArithmeticOverflow)?;
            }
            // Expansion leaves at most one synthetic tier between occupied ranks. Its
            // logical coordinate can shift when an earlier gap loses an inserted tier.
            ranks.push(real_rank + usize::from(!real));
        }
        Ok(ranks)
    }

    pub(crate) fn capture(g: &Expanded, nodes: usize, work: &mut Work<'_>) -> LayoutResult<Self> {
        let ranks = Self::ranks(g, nodes, work)?;
        work.charge(g.rank.len())?;
        let mut vertices = filled(g.rank.len(), (0, 0))?;
        for (row, rank) in g.layers.iter().zip(ranks) {
            work.visit(row.len())?;
            for (slot, &vertex) in row.iter().enumerate() {
                vertices[vertex as usize] = (rank, slot as u32);
            }
        }
        work.charge(g.chains.len())?;
        let mut chains = reserved(g.chains.len())?;
        let mut next = nodes;
        for (i, chain) in g.chains.iter().enumerate() {
            work.visit(1)?;
            let start = next;
            next += chain.len().saturating_sub(2);
            let edge = g.chain_edges.get(i).copied().unwrap_or(i as u32);
            chains.push((edge, start, next));
        }
        Ok(Self {
            nodes,
            vertices,
            chains,
        })
    }

    fn apply(
        &self,
        g: &mut Expanded,
        c: &super::Component,
        owners: &[usize],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let nodes = c.nodes.len();
        if self.nodes != nodes || g.chains.len() > self.chains.len() {
            return Ok(false);
        }
        let ranks = Self::ranks(g, nodes, work)?;
        let rank_of = |vertex: usize| ranks[g.rank[vertex] as usize];
        work.charge(g.rank.len())?;
        let mut positions = filled(g.rank.len(), 0_u32)?;
        for (v, &(rank, slot)) in self.vertices[..nodes].iter().enumerate() {
            work.visit(1)?;
            if rank != rank_of(v) {
                return Ok(false);
            }
            positions[v] = slot;
        }
        let mut cursor = 0usize;
        for (i, chain) in g.chains.iter().enumerate() {
            work.visit(1)?;
            let edge = g.chain_edges.get(i).copied().unwrap_or(i as u32);
            while cursor < self.chains.len() && self.chains[cursor].0 < edge {
                work.visit(1)?;
                cursor += 1;
            }
            let Some(&(captured_edge, start, end)) = self.chains.get(cursor) else {
                return Ok(false);
            };
            if captured_edge != edge {
                return Ok(false);
            }
            cursor += 1;
            let [_, interior @ .., _] = &**chain else {
                continue;
            };
            let mut prior = self.vertices[start..end].iter().peekable();
            for &vertex in interior {
                work.visit(1)?;
                let vertex = vertex as usize;
                let wanted = rank_of(vertex);
                while prior.next_if(|&&(rank, _)| rank < wanted).is_some() {
                    work.visit(1)?;
                }
                let Some(&(rank, slot)) = prior.next() else {
                    return Ok(false);
                };
                if rank != wanted {
                    return Ok(false);
                }
                positions[vertex] = slot;
            }
        }
        for row in &mut g.layers {
            work.charge_sort(row.len())?;
            row.sort_unstable_by_key(|&vertex| {
                let v = vertex as usize;
                let pin = c.nodes.get(v).map_or(0, |node| node.solver.pin);
                (owners[v], pin, positions[v])
            });
        }
        Ok(true)
    }
}

impl LanePlacement<'_> {
    pub(crate) fn reversed_edges(&self) -> impl Iterator<Item = usize> + '_ {
        let mut cursor = 0usize;
        let mut skipped = 0usize;
        self.links
            .iter()
            .zip(self.reversed)
            .filter_map(move |(link, &reversed)| {
                let edge = link.edge as usize;
                while cursor < edge {
                    if self.deferred.get(cursor).copied().unwrap_or(false) {
                        skipped += 1;
                    }
                    cursor += 1;
                }
                reversed.then_some(edge - skipped)
            })
    }

    pub(crate) fn nearer_after(&self, lane: usize, [from, to]: [usize; 2]) -> bool {
        let [low, high] = self.placement.shells[lane];
        let shift = self.placement.shifts[lane];
        (self.centers[from] + shift).midpoint(self.centers[to] + shift) > low.midpoint(high)
    }
}

fn place(columns: &[Column], spans: &[[f64; 2]], work: &mut Work<'_>) -> LayoutResult<Placement> {
    work.charge(columns.len())?;
    let mut result = Placement {
        shells: reserved(columns.len())?,
        content: reserved(columns.len())?,
        shifts: reserved(columns.len())?,
        span: 0.0,
    };
    for (column, &[left, right]) in columns.iter().zip(spans) {
        work.visit(1)?;
        let natural = right - left;
        let [before, after] = column.padding;
        let width = (before + natural + after).max(column.min_width);
        let first = result.span;
        result.span += width;
        if !result.span.is_finite() || (width != 0.0 && result.span <= first) {
            return Err(LayoutError::Precision(
                "swimlane width exceeds coordinate precision",
            ));
        }
        result.shells.push([first, result.span]);
        result.content.push([first + before, result.span - after]);
        let shift = first + before + (width - before - after - natural).max(0.0) / 2.0 - left;
        if !shift.is_finite() {
            return Err(WorkError::ArithmeticOverflow.into());
        }
        result.shifts.push(shift);
    }
    Ok(result)
}

fn place_with_feedback<T>(
    columns: &mut [Column],
    spans: &[[f64; 2]],
    (centers, links, reversed, deferred): (&[f64], &[Link], &[bool], &[bool]),
    reserve_feedback: impl FnOnce(
        LanePlacement<'_>,
        &mut [Column],
        &mut Work<'_>,
    ) -> LayoutResult<(T, bool)>,
    work: &mut Work<'_>,
) -> LayoutResult<(Placement, T)> {
    let mut placement = place(columns, spans, work)?;
    let (feedback, widened) = reserve_feedback(
        LanePlacement {
            centers,
            placement: &placement,
            links,
            reversed,
            deferred,
        },
        columns,
        work,
    )?;
    if widened {
        placement = place(columns, spans, work)?;
    }
    Ok((placement, feedback))
}

fn transform_drawing(drawing: &mut Drawing, direction: Direction, origin: Point) {
    let point = |x: f64, y: f64| {
        let (x, y) = match direction {
            Direction::Down => (x, y),
            Direction::Up => (x, -y),
            Direction::Right => (y, x),
            Direction::Left => (-y, x),
        };
        Point {
            x: x - origin.x,
            y: y - origin.y,
        }
    };
    let swap_axes = matches!(direction, Direction::Right | Direction::Left);
    for rect in &mut drawing.nodes {
        let far = point(rect.x + rect.width, rect.y + rect.height);
        let near = point(rect.x, rect.y);
        rect.x = near.x.min(far.x);
        rect.y = near.y.min(far.y);
        if swap_axes {
            std::mem::swap(&mut rect.width, &mut rect.height);
        }
    }
    for (_, e) in &mut drawing.edges {
        e.ports = (
            physical_side(direction, e.ports.0),
            physical_side(direction, e.ports.1),
        );
        for p in &mut e.points {
            let q = point(p.x, p.y);
            (p.x, p.y) = (q.x, q.y);
            if swap_axes {
                p.axis = match p.axis {
                    Axis::Vertical => Axis::Horizontal,
                    Axis::Horizontal => Axis::Vertical,
                };
            }
        }
        for p in [
            &mut e.label_center,
            &mut e.start_label_center,
            &mut e.end_label_center,
        ]
        .into_iter()
        .flatten()
        {
            *p = point(p.x, p.y);
        }
    }
}

fn snap_to_faces(edge: &mut EdgeGeometry, source: Rect, target: Rect) -> LayoutResult<()> {
    let [first, .., last] = edge.points.as_mut_slice() else {
        return Err(LayoutError::InvalidInput("missing route endpoints"));
    };
    for (p, side, r) in [(first, edge.ports.0, source), (last, edge.ports.1, target)] {
        match side {
            Side::Top | Side::Bottom => {
                p.x = p.x.clamp(r.x, r.x + r.width);
                p.y = if side == Side::Top {
                    r.y
                } else {
                    r.y + r.height
                };
            }
            Side::Left | Side::Right => {
                p.y = p.y.clamp(r.y, r.y + r.height);
                p.x = if side == Side::Left {
                    r.x
                } else {
                    r.x + r.width
                };
            }
        }
        p.axis = side.axis();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn assemble_deferred(
    ids: Vec<u32>,
    ranks: Vec<u32>,
    mut drawing: Drawing,
    placement: &mut Placement,
    graph: &Graph,
    options: &Options,
    deferred: &[bool],
    edge_reversed: &[bool],
    stats: LayoutStats,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    transform_drawing(&mut drawing, graph.direction, Point::default());
    let include_markers = matches!(options.width_policy, WidthPolicy::FitWidth(_));
    let mut box_ = Bounds {
        x: [f64::INFINITY, f64::NEG_INFINITY],
        y: [f64::INFINITY, f64::NEG_INFINITY],
    };
    let mut include = |b: Bounds| -> LayoutResult<()> {
        if !b.finite() {
            return Err(PRECISION);
        }
        box_ = box_.union(b);
        Ok(())
    };
    for &r in &drawing.nodes {
        work.visit(1)?;
        include(Bounds::of(r))?;
    }
    for (id, geom) in &drawing.edges {
        let e = &graph.edges[*id as usize];
        for (center, size) in [
            (geom.label_center, e.label),
            (geom.start_label_center, e.start_label),
            (geom.end_label_center, e.end_label),
        ] {
            match (center, size) {
                (Some(p), Some(s)) => {
                    work.visit(1)?;
                    include(Bounds::centered(p, s))?;
                }
                (None, None) => {}
                _ => {
                    return Err(LayoutError::InvalidInput(
                        "missing or unexpected label geometry",
                    ));
                }
            }
        }
        for p in &geom.points {
            work.visit(1)?;
            include(Bounds {
                x: [p.x; 2],
                y: [p.y; 2],
            })?;
        }
        if include_markers {
            for (contact, side, marker) in [
                (geom.points.first(), geom.ports.0, e.start_marker),
                (geom.points.last(), geom.ports.1, e.end_marker),
            ] {
                if marker.length == 0.0 || marker.width == 0.0 {
                    continue;
                }
                work.visit(1)?;
                let contact = contact.ok_or(PRECISION)?;
                if let Some(m) = Bounds::marker_footprint(
                    Point {
                        x: contact.x,
                        y: contact.y,
                    },
                    side,
                    marker,
                ) {
                    include(m)?;
                }
            }
        }
    }
    let (width, height) = (box_.x[1] - box_.x[0], box_.y[1] - box_.y[0]);
    if !width.is_finite() || !height.is_finite() {
        return Err(PRECISION);
    }
    let mut bounds = Rect {
        x: box_.x[0],
        y: box_.y[0],
        width,
        height,
    };
    let (start, length) = match graph.direction.axis() {
        Axis::Vertical => (&mut bounds.x, &mut bounds.width),
        Axis::Horizontal => (&mut bounds.y, &mut bounds.height),
    };
    let end = (*start + *length).max(placement.span);
    *start = start.min(0.0);
    *length = end - *start;
    if !length.is_finite() {
        return Err(PRECISION);
    }
    let shift = -*start;
    work.visit(placement.shells.len())?;
    for column in &mut placement.shells {
        column[0] += shift;
        column[1] += shift;
    }
    transform_drawing(
        &mut drawing,
        Direction::Down,
        Point {
            x: bounds.x,
            y: bounds.y,
        },
    );
    work.charge(graph.nodes.len())?;
    let mut nodes = filled(graph.nodes.len(), Rect::default())?;
    let mut node_ranks = if options.capture_node_ranks {
        work.charge(graph.nodes.len())?;
        filled(graph.nodes.len(), 0)?
    } else {
        Vec::new()
    };
    for (&id, rank) in ids.iter().zip(ranks) {
        work.visit(1)?;
        node_ranks[id as usize] = rank;
    }
    for (id, r) in ids.into_iter().zip(drawing.nodes) {
        work.visit(1)?;
        if (r.width > 0.0 && r.x + r.width <= r.x) || (r.height > 0.0 && r.y + r.height <= r.y) {
            return Err(PRECISION);
        }
        nodes[id as usize] = r;
    }
    work.charge(graph.edges.len())?;
    let mut slots = filled(graph.edges.len(), None)?;
    for (id, e) in drawing.edges {
        work.visit(e.points.len() + 1)?;
        slots[id as usize] = Some(e);
    }
    work.charge(graph.edges.len())?;
    let mut routes = reserved(graph.edges.len())?;
    for (idx, (pending, spec)) in slots.into_iter().zip(&graph.edges).enumerate() {
        work.visit(1)?;
        if let Some(mut route) = pending {
            let (Endpoint::Node(from), Endpoint::Node(to)) = (spec.source, spec.target) else {
                return Err(LayoutError::Unsupported("subgraphs"));
            };
            snap_to_faces(&mut route, nodes[from.0 as usize], nodes[to.0 as usize])?;
            routes.push(route);
        } else if expand::is_deferred(deferred, idx as u32) {
            routes.push(EdgeGeometry {
                points: Vec::new(),
                ports: (Side::Top, Side::Top),
                label_center: None,
                start_label_center: None,
                end_label_center: None,
                corridor_clearance: 0.0,
                shared_bus: false,
                reversed_for_ranking: edge_reversed[idx],
            });
        } else {
            return Err(LayoutError::InvalidInput("missing edge occurrence"));
        }
    }
    Ok(LayoutOutput {
        geometry: crate::LayoutGeometry {
            nodes,
            node_ranks,
            groups: Vec::new(),
            edges: routes,
            truncated_routes: Vec::new(),
            border_stitches: Vec::new(),
            direction: graph.direction,
            bounds: Size {
                width: bounds.width,
                height: bounds.height,
            },
        },
        stats,
    })
}

pub(crate) fn run<T>(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    items: &[usize],
    (columns, order, deferred, order_source): (
        &mut [Column],
        &ColumnOrder,
        &[bool],
        OrderSource<'_>,
    ),
    reserve_feedback: impl FnOnce(
        LanePlacement<'_>,
        &mut [Column],
        &mut Work<'_>,
    ) -> LayoutResult<(T, bool)>,
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, Vec<[f64; 2]>, T)> {
    debug_assert_eq!(items.len(), graph.nodes.len());
    let mut options = *options;
    options.inline_labels = false;
    work.charge(columns.len())?;
    let mut spans = filled(columns.len(), [f64::INFINITY, f64::NEG_INFINITY])?;
    let Some(mut c) = validate::collect(graph, &options, true, work)?.pop() else {
        spans.fill([0.0, 0.0]);
        let (placement, feedback) = place_with_feedback(
            columns,
            &spans,
            (&[], &[], &[], &[]),
            reserve_feedback,
            work,
        )?;
        let bounds = match graph.direction.axis() {
            Axis::Vertical => Size {
                width: placement.span,
                height: 0.0,
            },
            Axis::Horizontal => Size {
                width: 0.0,
                height: placement.span,
            },
        };
        return Ok((
            LayoutOutput {
                geometry: crate::LayoutGeometry {
                    bounds,
                    direction: graph.direction,
                    ..Default::default()
                },
                ..Default::default()
            },
            placement.shells,
            feedback,
        ));
    };
    let options = &options;
    let ranking = expand::Ranking::new(&c, options, work)?;
    let total_reversed_edges = ranking.orientation.reversed.iter().filter(|&&r| r).count();
    let cyclic_sccs = ranking.orientation.cyclic_sccs;
    work.charge(graph.edges.len())?;
    let mut edge_reversed = filled(graph.edges.len(), false)?;
    let mut has_deferred = false;
    for (link, &rev) in c.links.iter().zip(&ranking.orientation.reversed) {
        work.visit(1)?;
        edge_reversed[link.edge as usize] = rev;
        has_deferred |= expand::is_deferred(deferred, link.edge);
    }
    let orientation = if has_deferred {
        // Deferred edges participated in `Ranking::new` with their exact original declaration
        // index, weight, and min_rank_span. Move their oriented arcs into `constraints` so
        // downstream dummy expansion, flat routing, and extras skip them while rank precedence
        // and `OrderInput` remain intact.
        let orig_m = c.links.len();
        let orig_c = c.constraints.len();
        let total_arcs = orig_m
            .checked_add(orig_c)
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(
            total_arcs
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let mut active_links = reserved(orig_m)?;
        let mut active_rev = reserved(orig_m)?;
        let mut active_arcs = reserved(orig_m)?;
        let mut deferred_arcs = reserved(orig_m)?;
        let mut extra_constraints = reserved(orig_m)?;
        let expand::Ranking {
            mut orientation,
            arcs,
            raw,
        } = ranking;
        let (link_arcs, constraint_arcs) = arcs.split_at(orig_m);
        for ((&link, &rev), &arc) in c.links.iter().zip(&orientation.reversed).zip(link_arcs) {
            work.visit(1)?;
            if expand::is_deferred(deferred, link.edge) {
                deferred_arcs.push(arc);
                extra_constraints.push(Constraint {
                    from: arc.from,
                    to: arc.to,
                    span: arc.span,
                });
            } else {
                active_links.push(link);
                active_rev.push(rev);
                active_arcs.push(arc);
            }
        }
        let new_len = active_arcs
            .len()
            .checked_add(constraint_arcs.len())
            .and_then(|v| v.checked_add(deferred_arcs.len()))
            .ok_or(WorkError::ArithmeticOverflow)?;
        let mut next_arcs = reserved(new_len)?;
        next_arcs.extend(active_arcs);
        next_arcs.extend_from_slice(constraint_arcs);
        next_arcs.extend(deferred_arcs);
        drop(arcs);
        c.constraints
            .try_reserve(extra_constraints.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        c.constraints.extend(extra_constraints);
        c.links = active_links;
        orientation.reversed = active_rev;
        let filtered = expand::Ranking {
            orientation,
            arcs: Cow::Owned(next_arcs),
            raw,
        };
        expand::build(&c, &filtered, graph, options, (&[], &[]), work, g)?;
        filtered.orientation
    } else {
        expand::build(&c, &ranking, graph, options, (&[], &[]), work, g)?;
        ranking.orientation
    };
    g.exterior_lanes.clear();
    let owners = expanded_owners(g, items, order, work)?;
    let topological_crossings = match order_source {
        OrderSource::Cached(cache) => cache.order(g, &c, &owners, options, work)?,
        OrderSource::Retained(order) if order.apply(g, &c, &owners, work)? => {
            order::count_ordered(g, work)?
        }
        OrderSource::RetainedOrCached(order, cache) => {
            if order.apply(g, &c, &owners, work)? {
                order::count_ordered(g, work)?
            } else {
                cache.order(g, &c, &owners, options, work)?
            }
        }
        _ => order::constrained_lanes(g, &c, &owners, options, work)?,
    };
    let mut x = position::assign_scoped(
        g,
        &c,
        Some(&orientation),
        (graph, options),
        Some((&owners, columns.len())),
        work,
    )?;
    for (v, (&x, &lane)) in x.iter().zip(&owners).enumerate() {
        work.visit(1)?;
        let (before, after) = position::extents(g, &c, options, v as u32);
        let [lo, hi] = &mut spans[lane];
        *lo = lo.min(x - before);
        *hi = hi.max(x + after);
    }
    work.visit(spans.len())?;
    for span in &mut spans {
        if span[0] == f64::INFINITY {
            *span = [0.0, 0.0];
        }
    }
    // Feedback rails depend on rank orientation and column positions. Reserve them before
    // final coordinates and ports so widening a shell never repeats the ranked solve.
    let (mut placement, feedback) = place_with_feedback(
        columns,
        &spans,
        (&x, &c.links, &orientation.reversed, deferred),
        reserve_feedback,
        work,
    )?;
    work.visit(x.len())?;
    for (x, &lane) in x.iter_mut().zip(&owners) {
        *x += placement.shifts[lane];
    }
    let columns = Columns {
        owners: &owners,
        content: &placement.content,
    };
    refine::refine_in_columns(
        g,
        &c,
        &orientation,
        graph,
        options,
        &mut x,
        Some(columns),
        work,
    )?;
    let (mut drawing, inline) = routing::route_with_label_gaps(
        g,
        &c,
        &orientation,
        graph,
        options,
        &mut x,
        Some(columns),
        work,
    )?;
    debug_assert!(inline.is_empty());
    extras::finish(&mut drawing, g, &c, graph, options, work)?;
    hub::spread_with_scratch(&mut drawing, &c, graph, options, &mut g.hub_scratch, work)?;
    // Compound assembly measures crossings once the lane contacts and nested legs are stitched.
    bus::bundle(&mut drawing, &c, graph, options, Some(items), work)?;
    let stats = LayoutStats {
        components: 1,
        scc_cyclic_count: crate::work::count_u32(cyclic_sccs)?,
        reversed_edges: crate::work::count_u32(total_reversed_edges)?,
        dummy_nodes: crate::work::count_u32(g.rank.len() - c.nodes.len())?,
        direct_fallback_edges: crate::work::count_u32(
            g.direct.iter().filter(|&&direct| direct).count(),
        )?,
        topological_crossings,
        ..Default::default()
    };
    let ranks = if options.capture_node_ranks {
        work.charge(c.nodes.len())?;
        let mut ranks = reserved(c.nodes.len())?;
        ranks.extend_from_slice(&g.rank[..c.nodes.len()]);
        ranks
    } else {
        Vec::new()
    };
    let drawing = if has_deferred {
        assemble_deferred(
            c.ids,
            ranks,
            drawing,
            &mut placement,
            graph,
            options,
            deferred,
            &edge_reversed,
            stats,
            work,
        )?
    } else {
        let mut tile = pack::Tile::new(c.ids, ranks, drawing, graph, options.width_policy, work)?;
        let shift = tile.cover_columns(placement.span, graph.direction)?;
        work.visit(placement.shells.len())?;
        for column in &mut placement.shells {
            column[0] += shift;
            column[1] += shift;
        }
        work.charge(1)?;
        let mut tiles = reserved(1)?;
        tiles.push(tile);
        pack::assemble(tiles, graph, options, stats, None, work)?
    };
    Ok((drawing, placement.shells, feedback))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeSpec, NodeId, NodeSpec, NoopWorkControl, RankConstraint, RankPolicy};

    #[test]
    fn retained_order_follows_waypoints_when_a_synthetic_tier_disappears() {
        let baseline = Expanded {
            layers: vec![
                vec![1, 0],
                vec![5, 8],
                vec![9, 6, 2],
                vec![7, 10],
                vec![4, 3],
            ],
            rank: vec![0, 0, 2, 4, 4, 1, 2, 3, 1, 2, 3],
            chains: [vec![0, 5, 6, 7, 3], vec![1, 8, 9, 10, 4]]
                .into_iter()
                .map(Into::into)
                .collect(),
            ..Expanded::default()
        };
        let mut candidate = Expanded {
            layers: vec![vec![0, 1], vec![2, 5], vec![6], vec![3, 4]],
            rank: vec![0, 0, 1, 3, 3, 1, 2],
            chains: [vec![0, 3], vec![1, 5, 6, 4]]
                .into_iter()
                .map(Into::into)
                .collect(),
            ..Expanded::default()
        };
        let component = super::super::Component {
            nodes: vec![NodeSpec::new(Size::default(), 0); 5],
            ..Default::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let retained = RetainedOrder::capture(&baseline, 5, &mut work).unwrap();
        assert!(
            retained
                .apply(&mut candidate, &component, &[0; 7], &mut work)
                .unwrap()
        );
        assert_eq!(
            candidate.layers,
            [vec![1, 0], vec![5, 2], vec![6], vec![4, 3]]
        );
    }

    #[test]
    fn retained_order_survives_removed_insertions_around_a_sparse_rank_gap() {
        let mut graph = Graph {
            nodes: (0..4)
                .map(|seq| NodeSpec::new(Size::default(), seq))
                .collect(),
            edges: [(0, 1), (1, 2), (2, 3), (0, 3), (0, 3)]
                .into_iter()
                .map(|(a, b)| EdgeSpec::new(NodeId(a).into(), NodeId(b).into()))
                .collect(),
            ..Graph::default()
        };
        graph.edges[1].min_rank_span = 4;
        for edge in &mut graph.edges[..3] {
            edge.label = Some(Size {
                width: 8.0,
                height: 4.0,
            });
        }
        let options = Options {
            inline_labels: false,
            rank_policy: RankPolicy::TightenedLongestPath,
            ..Options::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let component = validate::collect(&graph, &options, true, &mut work)
            .unwrap()
            .pop()
            .unwrap();
        let ranking = expand::Ranking::new(&component, &options, &mut work).unwrap();
        let mut build = |deferred: &[bool]| {
            let mut expanded = Expanded::default();
            expand::build(
                &component,
                &ranking,
                &graph,
                &options,
                (&[], deferred),
                &mut work,
                &mut expanded,
            )
            .unwrap();
            expanded
        };
        let mut baseline = build(&[]);
        let mut candidate = build(&[true, false, true, false, false]);
        assert_eq!(baseline.logical_rank, [0, 1, 2, 4, 6, 7, 8]);
        assert_eq!(baseline.inserted_ranks, [1, 5]);
        assert_eq!(candidate.logical_rank, [0, 1, 3, 5, 6]);
        assert!(candidate.inserted_ranks.is_empty());

        // Give retained waypoints the opposite order to the expansion's encounter order.
        for layer in &mut baseline.layers {
            layer.reverse();
        }
        let mut expected = candidate.layers.clone();
        for layer in &mut expected {
            layer.reverse();
        }
        let retained = RetainedOrder::capture(&baseline, graph.nodes.len(), &mut work).unwrap();
        let owners = vec![0; candidate.rank.len()];
        assert!(
            retained
                .apply(&mut candidate, &component, &owners, &mut work)
                .unwrap()
        );
        assert_eq!(candidate.layers, expected);
    }

    #[test]
    fn rank_constraints_span_columns_without_allocating_lane_routes() {
        let graph = Graph {
            nodes: (0..3)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 24.0,
                            height: 16.0,
                        },
                        seq,
                    )
                })
                .collect(),
            edges: vec![EdgeSpec::new(NodeId(1).into(), NodeId(2).into())],
            rank_constraints: vec![RankConstraint::new(NodeId(0).into(), NodeId(1).into(), 1)],
            ..Graph::default()
        };
        let mut columns = [Column {
            min_width: 60.0,
            padding: [10.0, 10.0],
        }; 2];
        let items = [1, 0, 0];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let order = ColumnOrder::new(&columns, &items, &mut work).unwrap();
        let options = Options {
            capture_node_ranks: true,
            ..Options::default()
        };
        let (drawing, _, ()) = run(
            &graph,
            &options,
            &mut Expanded::default(),
            &items,
            (&mut columns, &order, &[], OrderSource::Fresh),
            |_, _, _| Ok(((), false)),
            &mut work,
        )
        .unwrap();
        assert_eq!(drawing.node_ranks, [0, 1, 2]);
        assert!(drawing.nodes[1].x < drawing.nodes[0].x);
        assert_eq!(drawing.edges.len(), 1);
        assert_eq!(drawing.stats.dummy_nodes, 0);
        assert_eq!(drawing.stats.direct_fallback_edges, 0);
    }

    #[test]
    fn empty_columns_can_share_a_boundary_without_hiding_precision_loss() {
        let column = |min_width| Column {
            min_width,
            padding: [0.0, 0.0],
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let spans = [[0.0, 0.0]; 2];
        let placement = place(&[column(8.0), column(0.0)], &spans, &mut work).unwrap();
        assert_eq!(placement.shells, [[0.0, 8.0], [8.0, 8.0]]);
        assert_eq!(placement.content, placement.shells);
        assert!(matches!(
            place(&[column(2.0_f64.powi(54)), column(1.0)], &spans, &mut work),
            Err(LayoutError::Precision(_))
        ));
    }
}
