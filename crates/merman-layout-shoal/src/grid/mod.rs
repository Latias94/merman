//! Four-sided grid placement and orthogonal routing for measured Architecture graphs.

mod place;
pub(crate) mod route;
#[cfg(test)]
mod tests;

use crate::validate;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, Endpoint, Graph, GroupId, LayoutError, LayoutGeometry, LayoutOutput, NodeId,
    Options, Point, PortSideHint, Side, Size, WorkControl, WorkError,
};

/// Two nodes in a declared row (horizontal) or column (vertical), in authored order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Alignment {
    pub first: NodeId,
    pub next: NodeId,
    pub axis: Axis,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PlacementHints<'a> {
    pub alignments: &'a [Alignment],
    /// Junction links are processed after declared alignments and spine links.
    pub junctions: &'a [NodeId],
}

/// The authored child behind a group endpoint. A junction also keeps its interior wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupPortAnchor {
    Service(NodeId),
    Junction(NodeId),
}

impl GroupPortAnchor {
    fn node(self) -> NodeId {
        match self {
            Self::Service(node) | Self::Junction(node) => node,
        }
    }
}

/// An edge's interior junction wires in source-to-target order. An absent wire is empty.
#[derive(Debug)]
pub struct JunctionWires {
    pub edge: crate::EdgeId,
    pub points: [Vec<crate::RoutePoint>; 2],
}

#[derive(Debug)]
pub struct GroupPortLayout {
    pub geometry: LayoutGeometry,
    /// Only edges with an interior junction wire, in input order and in the geometry's coordinates.
    pub junction_wires: Vec<JunctionWires>,
}

/// Lays out measured nodes and nested groups on an integer grid and routes their physical ports.
/// Declared alignments take precedence over edge placement preferences. An occupied cell or a
/// conflicting preference may turn an edge, while both of its declared contact sides stay fixed.
/// Fit-width placement can stack linked sibling groups in an overwide scope.
/// Geometry is returned in input order, using drawing units. Captured ranks are local grid indices.
pub fn layout_with_control(
    graph: &Graph,
    alignments: &[Alignment],
    options: &Options,
    control: &mut impl WorkControl,
) -> Result<LayoutGeometry, LayoutError> {
    layout_with_placement_hints(
        graph,
        PlacementHints {
            alignments,
            ..Default::default()
        },
        options,
        control,
    )
}

/// Lays out a four-sided grid with authored alignments and explicit junction identities.
/// Fit-width row folds can turn the center contacts of consecutive point junctions.
pub fn layout_with_placement_hints(
    graph: &Graph,
    hints: PlacementHints<'_>,
    options: &Options,
    control: &mut impl WorkControl,
) -> Result<LayoutGeometry, LayoutError> {
    Ok(layout_with_group_port_anchors(graph, hints, &[], options, control)?.geometry)
}

/// Lays out the same group endpoints, using their authored children's rows and columns when
/// seating contacts. Anchors must be direct children and are supplied in edge and endpoint order.
/// An empty slice leaves all ports unanchored. Interior wires share the corresponding group
/// contact, so the edge geometry still starts and ends at the marker contacts.
pub fn layout_with_group_port_anchors(
    graph: &Graph,
    hints: PlacementHints<'_>,
    group_ports: &[[Option<GroupPortAnchor>; 2]],
    options: &Options,
    control: &mut impl WorkControl,
) -> Result<GroupPortLayout, LayoutError> {
    let mut work = Work::new(control);
    work.check()?;
    validate::options(options)?;
    if !graph.lane_order.is_empty() {
        return Err(LayoutError::Unsupported(
            "swimlane placement on an Architecture grid",
        ));
    }
    let mut hierarchy = Hierarchy::new(graph, &mut work)?;
    let mut metrics = Metrics::new(options);
    let projections = hierarchy.edges(graph, &mut metrics, &mut work)?;
    if !group_ports.is_empty() && group_ports.len() != graph.edges.len() {
        return Err(LayoutError::InvalidInput(
            "grid group port count does not match edges",
        ));
    }
    for (edge, anchors) in graph.edges.iter().zip(group_ports) {
        work.visit(1)?;
        for (endpoint, anchor) in [edge.source, edge.target].into_iter().zip(anchors) {
            if let Some(anchor) = anchor
                && !matches!(endpoint, Endpoint::Group(group) if graph.nodes.get(anchor.node().0 as usize).is_some_and(|node| node.parent == Some(group)))
            {
                return Err(LayoutError::InvalidInput(
                    "grid group port anchor must be a direct child",
                ));
            }
        }
    }
    let mut edges = reserved(graph.edges.len())?;
    work.charge(hints.alignments.len())?;
    for &Alignment { first, next, axis } in hints.alignments {
        work.visit(1)?;
        let ends = [Endpoint::Node(first), Endpoint::Node(next)];
        let projection = hierarchy.project(ends, &mut work)?;
        let sides = match axis {
            Axis::Horizontal => [Side::Right, Side::Left],
            Axis::Vertical => [Side::Bottom, Side::Top],
        };
        hierarchy.link(projection, sides, None)?;
    }
    let [outward, inward] = match graph.direction {
        Direction::Down => [Side::Bottom, Side::Top],
        Direction::Up => [Side::Top, Side::Bottom],
        Direction::Right => [Side::Right, Side::Left],
        Direction::Left => [Side::Left, Side::Right],
    };
    for (edge, projection) in graph.edges.iter().zip(projections) {
        work.visit(1)?;
        let sides = [
            port_side(edge.source_port, outward),
            port_side(edge.target_port, inward),
        ];
        edges.push((projection, sides));
    }
    if !group_ports.is_empty() {
        hierarchy.reserve_group_faces(graph, group_ports, &edges, metrics, options, &mut work)?;
    }
    // Same-side edges carry less placement information than facing or perpendicular ports.
    for alike in [false, true] {
        for (edge, &(projection, sides)) in edges.iter().enumerate() {
            work.visit(1)?;
            if alike == (sides[0] == sides[1]) {
                hierarchy.link(projection, sides, Some(edge))?;
            }
        }
    }
    let draw = |placement: &mut place::PlacedGrid, work: &mut Work<'_>| -> LayoutResult<_> {
        let (mut drawing, tracks) =
            place::materialize(placement, graph, &hierarchy, metrics, options, work)?;
        let folded_edges = folded_junction_ports(
            graph,
            &edges,
            hints.junctions,
            group_ports,
            &hierarchy,
            placement,
            work,
        )?;
        let junction_wires = route::draw(
            graph,
            &hierarchy,
            folded_edges.as_deref().unwrap_or(&edges),
            metrics,
            options,
            &mut drawing,
            route::Gutters::Architecture(&tracks, group_ports),
            work,
        )?;
        work.finish()?;
        Ok(GroupPortLayout {
            geometry: drawing.into(),
            junction_wires,
        })
    };
    place::fit(
        graph,
        &hierarchy,
        hints.junctions,
        metrics,
        options,
        draw,
        &mut work,
    )
}

type ProjectedPorts = (Projection, [Side; 2]);

fn folded_junction_ports(
    graph: &Graph,
    edges: &[ProjectedPorts],
    junctions: &[NodeId],
    group_ports: &[[Option<GroupPortAnchor>; 2]],
    hierarchy: &Hierarchy,
    placement: &place::PlacedGrid,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<ProjectedPorts>>> {
    if placement.folded_rows.is_empty() {
        return Ok(None);
    }
    work.charge(graph.nodes.len())?;
    let mut peers = filled(graph.nodes.len(), None::<[Option<usize>; 2]>)?;
    for &NodeId(id) in junctions {
        work.visit(1)?;
        let item = id as usize;
        if graph.nodes[item].size == Size::default()
            && placement.folded_rows.get(hierarchy.parent[item]) == Some(&true)
        {
            peers[item] = Some([None; 2]);
        }
    }
    for &port in group_ports.iter().flatten().flatten() {
        work.visit(1)?;
        peers[port.node().0 as usize] = None;
    }
    // Inspect authored incidence, including edges that do not participate in placement.
    for (spec, &(edge, sides)) in graph.edges.iter().zip(edges) {
        work.visit(1)?;
        let local = edge.items == edge.ends.map(Some)
            && edge.ends[0] != edge.ends[1]
            && edge.ends.into_iter().all(|end| end < graph.nodes.len());
        let horizontal = matches!(sides, [Side::Left, Side::Right] | [Side::Right, Side::Left]);
        for (end, marker) in [spec.start_marker, spec.end_marker].into_iter().enumerate() {
            let Some(candidate) = peers.get_mut(edge.ends[end]) else {
                continue;
            };
            let Some(neighbors) = candidate else {
                continue;
            };
            let face = usize::from(sides[end] == Side::Right);
            if local && horizontal && marker == Default::default() && neighbors[face].is_none() {
                neighbors[face] = Some(edge.ends[1 - end]);
            } else {
                *candidate = None;
            }
        }
    }
    for &NodeId(id) in junctions {
        work.visit(1)?;
        let item = id as usize;
        if !matches!(peers[item], Some([Some(left), Some(right)])
            if placement.faces_follow_folded_rows(left, item, right))
        {
            peers[item] = None;
        }
    }
    let through = |item: usize| match peers.get(item).copied().flatten()? {
        [Some(left), Some(right)] if left != right => Some([left, right]),
        _ => None,
    };
    let mut routed: Option<Vec<ProjectedPorts>> = None;
    // Resolve both contacts from the final rows, including edges skipped by placement traversal.
    for (index, &(edge, sides)) in edges.iter().enumerate() {
        work.visit(1)?;
        let folded_sides = std::array::from_fn(|end| {
            let side = sides[end];
            if through(edge.ends[end])
                .is_some_and(|peers| peers.into_iter().any(|id| through(id).is_some()))
            {
                // A point junction keeps its zero offset when its face turns with the rows.
                if side == Side::Right {
                    Side::Bottom
                } else {
                    Side::Top
                }
            } else {
                side
            }
        });
        if folded_sides == sides {
            continue;
        }
        if let Some(copy) = &mut routed {
            copy[index].1 = folded_sides;
        } else {
            work.charge(edges.len())?;
            let mut copy = reserved(edges.len())?;
            copy.extend_from_slice(edges);
            copy[index].1 = folded_sides;
            routed = Some(copy);
        }
    }
    Ok(routed)
}

const BAD_ENDPOINT: LayoutError =
    LayoutError::InvalidInput("grid endpoint is outside its input array");
const PRECISION: LayoutError =
    LayoutError::InvalidInput("grid coordinates exceed finite precision");

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    separation: f64,
    marker: f64,
    label_clearance: f64,
    loop_gap: f64,
}

impl Metrics {
    pub(crate) fn new(options: &Options) -> Self {
        Self {
            separation: options.spacing.edge.max(1.0),
            marker: 0.0,
            label_clearance: options.spacing.end_label_across,
            loop_gap: options.spacing.loop_gap,
        }
    }

    pub(crate) fn margin(self) -> f64 {
        ((self.marker + self.separation) * 2.0).max(self.loop_gap)
    }

    pub(crate) fn label_clearance(self) -> f64 {
        self.label_clearance
    }

    fn fan_caption_run(self, span: f64) -> f64 {
        span + self.separation
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Projection {
    pub(crate) scope: usize,
    pub(crate) ends: [usize; 2],
    pub(crate) items: [Option<usize>; 2],
}

#[derive(Clone, Copy)]
struct Link {
    ends: [usize; 2],
    items: [usize; 2],
    sides: [Side; 2],
    edge: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Scope {
    pub(crate) items: Vec<usize>,
    links: Vec<Link>,
    depth: usize,
    pub(crate) caption: Size,
    pub(crate) port_minimum: Size,
}

pub(crate) struct Hierarchy {
    pub(crate) scopes: Vec<Scope>,
    pub(crate) parent: Vec<usize>,
    pub(crate) order: Vec<usize>,
    pub(crate) node_count: usize,
}

impl Hierarchy {
    fn reserve_group_faces(
        &mut self,
        graph: &Graph,
        anchors: &[[Option<GroupPortAnchor>; 2]],
        sides: &[(Projection, [Side; 2])],
        metrics: Metrics,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.charge(graph.groups.len())?;
        let mut demand = filled(graph.groups.len(), [(0_usize, 0.0_f64); 4])?;
        for ((edge, anchors), (_, sides)) in graph.edges.iter().zip(anchors).zip(sides) {
            work.visit(1)?;
            for (end, endpoint) in [edge.source, edge.target].into_iter().enumerate() {
                let Endpoint::Group(id) = endpoint else {
                    continue;
                };
                if anchors[end].is_none() {
                    continue;
                }
                let (count, width) = &mut demand[id.0 as usize][sides[end] as usize];
                *count = count.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
                let marker = [edge.start_marker, edge.end_marker][end];
                *width = width.max(marker.width);
            }
        }
        let clearance = options.spacing.corner_clearance.max(metrics.separation);
        for ((faces, group), scope) in demand.into_iter().zip(&graph.groups).zip(&mut self.scopes) {
            work.visit(1)?;
            for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
                let (count, marker) = faces[side as usize];
                if count < 2 || marker == 0.0 {
                    continue;
                }
                let pitch = marker.max(options.spacing.port_pitch);
                let contact_span = 2.0 * clearance.max(marker / 2.0) + (count - 1) as f64 * pitch;
                let title = group.title.unwrap_or_default();
                let (minimum, extra) = match side {
                    Side::Top | Side::Bottom => {
                        let title_span = if group.title.is_some()
                            && place::is_top(group.title_position) == (side == Side::Top)
                        {
                            title.width + 2.0 * clearance
                        } else {
                            0.0
                        };
                        (&mut scope.port_minimum.width, title_span)
                    }
                    Side::Left | Side::Right if group.title.is_some() => {
                        let padding = if place::is_top(group.title_position) {
                            group.padding.top
                        } else {
                            group.padding.bottom
                        };
                        (
                            &mut scope.port_minimum.height,
                            title.height + padding.max(metrics.margin()) + metrics.separation,
                        )
                    }
                    Side::Left | Side::Right => (&mut scope.port_minimum.height, 0.0),
                };
                let extent = contact_span + extra;
                if !extent.is_finite() {
                    return Err(WorkError::ArithmeticOverflow.into());
                }
                *minimum = minimum.max(extent);
            }
        }
        Ok(())
    }

    pub(crate) fn new(graph: &Graph, work: &mut Work<'_>) -> LayoutResult<Self> {
        if !graph.rank_constraints.is_empty() {
            return Err(LayoutError::Unsupported(
                "layered rank constraints on a grid",
            ));
        }
        let root = graph.groups.len();
        let node_count = graph.nodes.len();
        for count in [root, node_count, graph.edges.len()] {
            u32::try_from(count).map_err(|_| WorkError::ArithmeticOverflow)?;
        }
        let scopes_len = root.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        let item_count = node_count
            .checked_add(root)
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(
            item_count
                .checked_add(scopes_len)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        let mut scopes = reserved(scopes_len)?;
        scopes.resize_with(scopes_len, Scope::default);
        let mut parent = reserved(item_count)?;
        let mut add = |owner: Option<GroupId>| -> LayoutResult<()> {
            let owner = match owner {
                None => root,
                Some(id) if (id.0 as usize) < root => id.0 as usize,
                _ => {
                    return Err(LayoutError::InvalidInput(
                        "invalid Architecture grid parent",
                    ));
                }
            };
            push(&mut scopes[owner].items, parent.len())?;
            parent.push(owner);
            Ok(())
        };
        let mut has_hints = false;
        for node in &graph.nodes {
            work.visit(1)?;
            validate::node(node)?;
            has_hints |= node.order_hint.is_some();
            add(node.parent)?;
        }
        for group in &graph.groups {
            work.visit(1)?;
            if !validate::measured_group(group) {
                return Err(LayoutError::InvalidInput(
                    "invalid Architecture grid group measurements",
                ));
            }
            add(group.parent)?;
        }
        let mut order = reserved(scopes_len)?;
        order.push(root);
        let mut cursor = 0;
        while let Some(&scope) = order.get(cursor) {
            work.visit(scopes[scope].items.len() + 1)?;
            let first_child = order.len();
            for &item in &scopes[scope].items {
                if item >= node_count {
                    order.push(item - node_count);
                }
            }
            let depth = scopes[scope].depth + 1;
            for &child in &order[first_child..] {
                scopes[child].depth = depth;
            }
            cursor += 1;
        }
        if order.len() != scopes_len {
            return Err(LayoutError::InvalidInput("cyclic Architecture grid groups"));
        }
        let mut seq = reserved(item_count)?;
        seq.extend(graph.nodes.iter().map(|node| node.seq));
        seq.extend(graph.groups.iter().map(|group| group.seq));
        let mut hinted_slots = Vec::new();
        let mut survivors = Vec::new();
        for &scope in order.iter().rev() {
            let items = &mut scopes[scope].items;
            work.charge_sort(items.len())?;
            items.sort_unstable_by_key(|&item| (seq[item], item));
            if scope != root
                && let Some(&first) = items.first()
            {
                seq[node_count + scope] = seq[first];
            }
            if !has_hints {
                continue;
            }
            let direction = graph
                .groups
                .get(scope)
                .and_then(|group| group.direction)
                .unwrap_or(graph.direction);
            let hint = |item: usize| {
                graph
                    .nodes
                    .get(item)
                    .and_then(|node| node.order_hint_in(direction))
            };
            hinted_slots.clear();
            survivors.clear();
            for (slot, &item) in items.iter().enumerate() {
                work.visit(1)?;
                if let Some(hint) = hint(item) {
                    let rank = f64::from(hint.rank);
                    let key = if direction.axis() == Axis::Vertical {
                        [rank, hint.cross_key]
                    } else {
                        [hint.cross_key, rank]
                    };
                    push(&mut hinted_slots, slot)?;
                    push(&mut survivors, (item, key))?;
                }
            }
            if survivors.len() > 1 {
                // Reorder the surviving nodes in their current slots. New nodes and nested
                // groups keep their authored slots, and hard alignments still drive grid links.
                work.charge_sort(survivors.len())?;
                survivors.sort_unstable_by(|(a, ak), (b, bk)| {
                    ak[0]
                        .total_cmp(&bk[0])
                        .then_with(|| ak[1].total_cmp(&bk[1]))
                        .then_with(|| seq[*a].cmp(&seq[*b]))
                        .then_with(|| a.cmp(b))
                });
                work.visit(survivors.len())?;
                for (&slot, &(item, _)) in hinted_slots.iter().zip(&survivors) {
                    items[slot] = item;
                }
            }
        }
        Ok(Self {
            scopes,
            parent,
            order,
            node_count,
        })
    }

    pub(crate) fn root(&self) -> usize {
        self.scopes.len() - 1
    }

    fn endpoint(&self, item: usize) -> Endpoint {
        if item < self.node_count {
            NodeId(item as u32).into()
        } else {
            GroupId((item - self.node_count) as u32).into()
        }
    }

    pub(crate) fn project(
        &self,
        [first, next]: [Endpoint; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Projection> {
        let item = |end| match end {
            Endpoint::Node(id) if (id.0 as usize) < self.node_count => Ok(id.0 as usize),
            Endpoint::Group(id) if (id.0 as usize) < self.root() => {
                Ok(self.node_count + id.0 as usize)
            }
            _ => Err(BAD_ENDPOINT),
        };
        let ends = [item(first)?, item(next)?];
        let container = |item: usize| {
            item.checked_sub(self.node_count)
                .unwrap_or(self.parent[item])
        };
        let [mut left, mut right] = ends.map(container);
        if first == next {
            left = self.parent[ends[0]];
            right = left;
        }
        while left != right {
            work.visit(1)?;
            if self.scopes[left].depth >= self.scopes[right].depth {
                left = self.parent[self.node_count + left];
            } else {
                right = self.parent[self.node_count + right];
            }
        }
        let mut items = [None; 2];
        for (slot, mut item) in items.iter_mut().zip(ends) {
            if item == self.node_count + left {
                continue;
            }
            while self.parent[item] != left {
                work.visit(1)?;
                item = self.node_count + self.parent[item];
            }
            *slot = Some(item);
        }
        Ok(Projection {
            scope: left,
            ends,
            items,
        })
    }

    pub(crate) fn edges(
        &mut self,
        graph: &Graph,
        metrics: &mut Metrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Projection>> {
        let mut edges = reserved(graph.edges.len())?;
        work.charge(graph.edges.len())?;
        for edge in &graph.edges {
            work.visit(1)?;
            validate::edge(edge)?;
            let ends = [edge.source, edge.target];
            for (end, hint) in ends.into_iter().zip([edge.source_port, edge.target_port]) {
                if let Endpoint::Node(id) = end {
                    validate::port(
                        graph.nodes.get(id.0 as usize).ok_or(BAD_ENDPOINT)?.size,
                        hint,
                    )?;
                } else if matches!(hint, PortSideHint::FixedOffset { offset, .. } if !offset.is_finite())
                {
                    return Err(LayoutError::InvalidInput(
                        "non-finite grid group port offset",
                    ));
                }
            }
            let projection = self.project(ends, work)?;
            let caption = &mut self.scopes[projection.scope].caption;
            let clearance = metrics.label_clearance * 2.0;
            for size in [edge.label, edge.start_label, edge.end_label]
                .into_iter()
                .flatten()
            {
                caption.width = caption.width.max(size.width + clearance);
                caption.height = caption.height.max(size.height + clearance);
            }
            metrics.marker = metrics
                .marker
                .max(edge.start_marker.length)
                .max(edge.end_marker.length);
            edges.push(projection);
        }
        Ok(edges)
    }

    fn link(
        &mut self,
        projection: Projection,
        sides: [Side; 2],
        edge: Option<usize>,
    ) -> LayoutResult<()> {
        if let [Some(first), Some(next)] = projection.items
            && first != next
        {
            push(
                &mut self.scopes[projection.scope].links,
                Link {
                    ends: projection.ends,
                    items: [first, next],
                    sides,
                    edge,
                },
            )?;
        }
        Ok(())
    }
}

fn port_side(hint: PortSideHint, fallback: Side) -> Side {
    match hint {
        PortSideHint::Auto => fallback,
        PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => side,
    }
}

// Axis index and sign in drawing coordinates.
fn normal(side: Side) -> (usize, i64) {
    match side {
        Side::Top => (1, -1),
        Side::Right => (0, 1),
        Side::Bottom => (1, 1),
        Side::Left => (0, -1),
    }
}

fn point([x, y]: [f64; 2]) -> Point {
    Point { x, y }
}

pub(crate) fn rect(drawing: &LayoutOutput, item: usize) -> crate::Rect {
    if let Some(&node) = drawing.nodes.get(item) {
        node
    } else {
        drawing.groups[item - drawing.nodes.len()].rect
    }
}
