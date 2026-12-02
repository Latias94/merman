//! Four-sided grid placement and orthogonal routing for measured Architecture graphs.

mod place;
pub(crate) mod route;
#[cfg(test)]
mod tests;

use crate::card_grid::CardGridGeometryProfile;
use crate::validate;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, Endpoint, Graph, GroupId, GroupSpec, Insets, LayoutError, LayoutGeometry,
    LayoutOutput, NodeId, Options, Point, PortSideHint, Rect, Side, Size, TitlePosition,
    WorkControl, WorkError,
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
            Self::Service(n) | Self::Junction(n) => n,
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
    layout_grid(graph, hints, group_ports, options, true, None, control)
}

/// Tries natural and compact track spacing without folding the grid. The drawing can exceed
/// the target width, allowing callers to try tighter measurements before enabling folds.
pub fn layout_unfolded_with_group_port_anchors(
    graph: &Graph,
    hints: PlacementHints<'_>,
    group_ports: &[[Option<GroupPortAnchor>; 2]],
    options: &Options,
    control: &mut impl WorkControl,
) -> Result<GroupPortLayout, LayoutError> {
    layout_grid(graph, hints, group_ports, options, false, None, control)
}

/// Fits the painted width of an Architecture grid, including any ink beyond its routed geometry.
/// The measurement must return a finite width at least as large as the geometry's width and
/// may visit each node, group, edge and route point once. This work is admitted before calling
/// the measurement. The width policy excludes any fixed viewport padding.
#[doc(hidden)]
pub fn layout_with_painted_width(
    graph: &Graph,
    hints: PlacementHints<'_>,
    group_ports: &[[Option<GroupPortAnchor>; 2]],
    options: &Options,
    allow_folds: bool,
    painted_width: impl Fn(&LayoutGeometry) -> f64,
    control: &mut impl WorkControl,
) -> Result<GroupPortLayout, LayoutError> {
    layout_grid(
        graph,
        hints,
        group_ports,
        options,
        allow_folds,
        Some(&painted_width),
        control,
    )
}

fn layout_grid(
    graph: &Graph,
    hints: PlacementHints<'_>,
    group_ports: &[[Option<GroupPortAnchor>; 2]],
    options: &Options,
    allow_folds: bool,
    painted_width: Option<&dyn Fn(&LayoutGeometry) -> f64>,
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
    let borders = route::BorderPlan::new(&hierarchy, &projections, options, &mut work)?;
    if !group_ports.is_empty() && group_ports.len() != graph.edges.len() {
        return Err(LayoutError::InvalidInput(
            "grid group port count does not match edges",
        ));
    }
    for (edge, anchors) in graph.edges.iter().zip(group_ports) {
        work.visit(1)?;
        for (ep, anchor) in [edge.source, edge.target].into_iter().zip(anchors) {
            if let Some(a) = anchor
                && !matches!(ep, Endpoint::Group(g) if graph.nodes.get(a.node().0 as usize).is_some_and(|n| n.parent == Some(g)))
            {
                return Err(LayoutError::InvalidInput(
                    "grid group port anchor must be a direct child",
                ));
            }
        }
    }
    let mut edges = reserve_batch(graph.edges.len(), &mut work)?;
    work.charge(hints.alignments.len())?;
    for &Alignment { first, next, axis } in hints.alignments {
        work.visit(1)?;
        if first == next {
            return Err(LayoutError::InvalidInput(
                "grid alignment endpoints must be distinct",
            ));
        }
        let proj = hierarchy.project([Endpoint::Node(first), Endpoint::Node(next)], &mut work)?;
        let sides = match axis {
            Axis::Horizontal => [Side::Right, Side::Left],
            Axis::Vertical => [Side::Bottom, Side::Top],
        };
        hierarchy.link(proj, sides, None)?;
    }
    let [outward, inward] = match graph.direction {
        Direction::Down => [Side::Bottom, Side::Top],
        Direction::Up => [Side::Top, Side::Bottom],
        Direction::Right => [Side::Right, Side::Left],
        Direction::Left => [Side::Left, Side::Right],
    };
    for (edge, proj) in graph.edges.iter().zip(projections) {
        work.visit(1)?;
        let hints = [edge.source_port, edge.target_port];
        let sides = [port_side(hints[0], outward), port_side(hints[1], inward)];
        if proj.scope != hierarchy.root()
            && let Some(height) = [edge.label, edge.start_label, edge.end_label]
                .into_iter()
                .flatten()
                .map(|label| label.height)
                .reduce(f64::max)
        {
            push(
                &mut hierarchy.scopes[proj.scope].caption_edges,
                CaptionEdge {
                    ends: proj.ends,
                    ports: [(sides[0], hints[0]), (sides[1], hints[1])],
                    height,
                },
            )?;
        }
        edges.push((proj, sides));
    }
    if !group_ports.is_empty() {
        hierarchy.reserve_group_faces(graph, group_ports, &edges, metrics, options, &mut work)?;
    }
    for alike in [false, true] {
        for (edge, &(proj, sides)) in edges.iter().enumerate() {
            work.visit(1)?;
            if alike == (sides[0] == sides[1]) {
                hierarchy.link(proj, sides, Some(edge))?;
                hierarchy.reserve_border_lanes(
                    proj,
                    sides,
                    &graph.edges[edge],
                    metrics,
                    &mut work,
                )?;
            }
        }
    }
    let draw = |placement: &mut place::PlacedGrid, work: &mut Work<'_>| -> LayoutResult<_> {
        let (mut drawing, tracks) =
            place::materialize(placement, graph, &hierarchy, metrics, options, work)?;
        let folded = folded_junction_ports(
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
            folded.as_deref().unwrap_or(&edges),
            &borders,
            metrics,
            options,
            &mut drawing,
            route::Gutters::Architecture(&tracks, group_ports),
            work,
        )?;
        Ok(GroupPortLayout {
            geometry: drawing.into(),
            junction_wires,
        })
    };
    let layout = place::fit(
        graph,
        &hierarchy,
        hints.junctions,
        metrics,
        options,
        allow_folds,
        painted_width,
        draw,
        &mut work,
    )?;
    work.finish()?;
    Ok(layout)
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
    for (spec, &(edge, sides)) in graph.edges.iter().zip(edges) {
        work.visit(1)?;
        let local = edge.items == edge.ends.map(Some)
            && edge.ends[0] != edge.ends[1]
            && edge.ends.into_iter().all(|e| e < graph.nodes.len());
        let horizontal = matches!(sides, [Side::Left, Side::Right] | [Side::Right, Side::Left]);
        for (end, marker) in [spec.start_marker, spec.end_marker].into_iter().enumerate() {
            let Some(cand) = peers.get_mut(edge.ends[end]) else {
                continue;
            };
            let Some(neighbors) = cand else { continue };
            let face = usize::from(sides[end] == Side::Right);
            if local && horizontal && marker == Default::default() && neighbors[face].is_none() {
                neighbors[face] = Some(edge.ends[1 - end]);
            } else {
                *cand = None;
            }
        }
    }
    for &NodeId(id) in junctions {
        work.visit(1)?;
        let item = id as usize;
        if !matches!(peers[item], Some([Some(l), Some(r)]) if placement.faces_follow_folded_rows(l, item, r))
        {
            peers[item] = None;
        }
    }
    let through = |item: usize| match peers.get(item).copied().flatten()? {
        [Some(l), Some(r)] if l != r => Some([l, r]),
        _ => None,
    };
    let mut routed: Option<Vec<ProjectedPorts>> = None;
    for (index, &(edge, sides)) in edges.iter().enumerate() {
        work.visit(1)?;
        let folded_sides = std::array::from_fn(|end| {
            if through(edge.ends[end])
                .is_some_and(|p| p.into_iter().any(|id| through(id).is_some()))
            {
                if sides[end] == Side::Right {
                    Side::Bottom
                } else {
                    Side::Top
                }
            } else {
                sides[end]
            }
        });
        if folded_sides == sides {
            continue;
        }
        let copy = match &mut routed {
            Some(c) => c,
            None => {
                let mut c = reserve_batch(edges.len(), work)?;
                c.extend_from_slice(edges);
                routed.insert(c)
            }
        };
        copy[index].1 = folded_sides;
    }
    Ok(routed)
}

const BAD_ENDPOINT: LayoutError =
    LayoutError::InvalidInput("grid endpoint is outside its input array");
const PRECISION: LayoutError = LayoutError::Precision("grid coordinates exceed finite precision");

pub(crate) fn reserve_batch<T>(len: usize, work: &mut Work<'_>) -> LayoutResult<Vec<T>> {
    std::alloc::Layout::array::<T>(len).map_err(|_| WorkError::ArithmeticOverflow)?;
    work.charge(len)?;
    reserved(len)
}

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    separation: f64,
    marker: f64,
    label_clearance: f64,
    loop_gap: f64,
    loop_step: f64,
}

impl Metrics {
    pub(crate) fn new(options: &Options) -> Self {
        Self {
            separation: options.spacing.edge.max(1.0),
            marker: 0.0,
            label_clearance: options.spacing.end_label_across,
            loop_gap: options.spacing.loop_gap,
            loop_step: (2.0 * options.spacing.edge.max(1.0))
                .max(options.spacing.loop_gap)
                .max(crate::card_grid::track_spacing(options)),
        }
    }

    pub(crate) fn margin(self) -> f64 {
        ((self.marker + self.separation) * 2.0).max(self.loop_gap)
    }

    pub(crate) fn label_clearance(self) -> f64 {
        self.label_clearance
    }

    pub(crate) fn terminal_lead(self, marker_length: f64, runway: f64) -> f64 {
        (marker_length + self.separation).max(runway)
    }

    fn loop_inset(self) -> f64 {
        self.separation.min(crate::MIN_MARKER_LEAD)
    }

    fn title_inset(self) -> f64 {
        self.separation.max(10.0)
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

struct CaptionEdge {
    ends: [usize; 2],
    ports: [(Side, PortSideHint); 2],
    height: f64,
}

#[derive(Default)]
pub(crate) struct Scope {
    pub(crate) items: Vec<usize>,
    links: Vec<Link>,
    caption_edges: Vec<CaptionEdge>,
    depth: usize,
    pub(crate) caption: Size,
    pub(crate) port_minimum: Size,
    pub(crate) loop_reserve: f64,
    port_padding: [f64; 4],
    has_border_route: bool,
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
            for (end, ep) in [edge.source, edge.target].into_iter().enumerate() {
                if let Endpoint::Group(id) = ep
                    && let Some(anchor) = anchors[end]
                {
                    let side = sides[end] as usize;
                    let scope = &mut self.scopes[id.0 as usize];
                    scope.has_border_route = true;
                    if matches!(anchor, GroupPortAnchor::Junction(_)) {
                        scope.port_padding[side] =
                            scope.port_padding[side].max(2.0 * metrics.separation);
                    }
                    let (count, width) = &mut demand[id.0 as usize][side];
                    *count = count.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
                    *width = width.max(edge.port_widths()[end]);
                }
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
                let span = 2.0 * clearance.max(marker / 2.0) + (count - 1) as f64 * pitch;
                let title = group.title.unwrap_or_default();
                let (min, extra) = match side {
                    Side::Top | Side::Bottom => (
                        &mut scope.port_minimum.width,
                        if group.title.is_some()
                            && is_top_title(group.title_position) == (side == Side::Top)
                        {
                            title.width + 2.0 * clearance
                        } else {
                            0.0
                        },
                    ),
                    Side::Left | Side::Right => (
                        &mut scope.port_minimum.height,
                        if group.title.is_some() {
                            title.height + metrics.title_inset() + metrics.separation
                        } else {
                            0.0
                        },
                    ),
                };
                let extent = span + extra;
                if !extent.is_finite() {
                    return Err(PRECISION);
                }
                *min = min.max(extent);
            }
        }
        Ok(())
    }

    fn reserve_border_lanes(
        &mut self,
        projection: Projection,
        sides: [Side; 2],
        edge: &crate::EdgeSpec,
        metrics: Metrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let [start, end] = measured_runways(edge, None);
        let leads = [
            metrics.terminal_lead(edge.start_marker.length, start),
            metrics.terminal_lead(edge.end_marker.length, end),
        ];
        // A local same-side edge or self-loop turns inside its owning scope's perimeter.
        let local_turn =
            projection.scope != self.root() && (sides[0] == sides[1] || edge.source == edge.target);
        let loop_inset = if edge.source == edge.target && sides[0] == sides[1] {
            metrics.loop_inset()
        } else {
            0.0
        };
        for (end, (item, side)) in projection.ends.into_iter().zip(sides).enumerate() {
            if item == self.node_count + projection.scope {
                let scope = &mut self.scopes[projection.scope];
                scope.has_border_route = true;
                let child = if sides[0] == sides[1] {
                    leads[1 - end]
                } else {
                    metrics.separation
                };
                let pad = &mut scope.port_padding[side as usize];
                *pad = pad.max(leads[end] + child);
                continue;
            }
            // Only the immediate border aisle has to accommodate this terminal's marker.
            let mut lead = leads[end];
            let mut owner = self.parent[item];
            while owner != projection.scope || local_turn {
                work.visit(1)?;
                let scope = &mut self.scopes[owner];
                scope.has_border_route |= owner != projection.scope;
                let pad = &mut scope.port_padding[side as usize];
                let inset = if owner == projection.scope {
                    loop_inset
                } else {
                    0.0
                };
                *pad = pad.max(lead + metrics.separation + inset);
                if owner == projection.scope {
                    break;
                }
                owner = self.parent[self.node_count + owner];
                lead = metrics.separation;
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
        let (root, node_count) = (graph.groups.len(), graph.nodes.len());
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
        seq.extend(graph.nodes.iter().map(|n| n.seq));
        seq.extend(graph.groups.iter().map(|g| g.seq));
        let (mut hinted_slots, mut survivors) = (Vec::new(), Vec::new());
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
            let dir = graph
                .groups
                .get(scope)
                .and_then(|g| g.direction)
                .unwrap_or(graph.direction);
            hinted_slots.clear();
            survivors.clear();
            for (slot, &item) in items.iter().enumerate() {
                work.visit(1)?;
                if let Some(hint) = graph.nodes.get(item).and_then(|n| n.order_hint_in(dir)) {
                    let rank = f64::from(hint.rank);
                    let key = if dir.axis() == Axis::Vertical {
                        [rank, hint.cross_key]
                    } else {
                        [hint.cross_key, rank]
                    };
                    push(&mut hinted_slots, slot)?;
                    push(&mut survivors, (item, key))?;
                }
            }
            if survivors.len() > 1 {
                work.charge_sort(survivors.len())?;
                survivors.sort_unstable_by(|(a, ak), (b, bk)| {
                    ak[0]
                        .total_cmp(&bk[0])
                        .then_with(|| ak[1].total_cmp(&bk[1]))
                        .then(seq[*a].cmp(&seq[*b]))
                        .then(a.cmp(b))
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
        let [mut left, mut right] = if first == next {
            [self.parent[ends[0]]; 2]
        } else {
            ends.map(|i| i.checked_sub(self.node_count).unwrap_or(self.parent[i]))
        };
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
        self.project_edges(graph, metrics, None, work)
    }

    pub(crate) fn edges_for_cards(
        &mut self,
        graph: &Graph,
        metrics: &mut Metrics,
        profile: CardGridGeometryProfile,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Projection>> {
        self.project_edges(graph, metrics, Some(profile), work)
    }

    fn project_edges(
        &mut self,
        graph: &Graph,
        metrics: &mut Metrics,
        card_profile: Option<CardGridGeometryProfile>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<Projection>> {
        let mut edges = reserve_batch(graph.edges.len(), work)?;
        let mut loops = Vec::new();
        let clearance = metrics.label_clearance * 2.0;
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
            let proj = self.project(ends, work)?;
            if ends[0] == ends[1] {
                push(&mut loops, (proj.ends[0], proj.scope))?;
                if card_profile.is_some_and(CardGridGeometryProfile::is_native)
                    && proj.scope != self.root()
                    && port_side(edge.source_port, Side::Right)
                        == port_side(edge.target_port, Side::Right)
                {
                    let reserve = &mut self.scopes[proj.scope].loop_reserve;
                    *reserve = reserve.max(metrics.loop_inset());
                }
            }
            let cap = &mut self.scopes[proj.scope].caption;
            for s in [edge.label, edge.start_label, edge.end_label]
                .into_iter()
                .flatten()
            {
                cap.width = cap.width.max(s.width + clearance);
                cap.height = cap.height.max(s.height + clearance);
            }
            for (marker, runway) in [edge.start_marker, edge.end_marker]
                .into_iter()
                .zip(measured_runways(edge, card_profile))
            {
                if !metrics.terminal_lead(marker.length, runway).is_finite() {
                    return Err(PRECISION);
                }
                metrics.marker = metrics
                    .marker
                    .max(marker.length)
                    .max(runway - metrics.separation);
            }
            edges.push(proj);
        }
        if loops.len() > 1 {
            work.charge_sort(loops.len())?;
            loops.sort_unstable();
            work.visit(loops.len())?;
            for cluster in loops
                .chunk_by(|a, b| a == b)
                .filter(|cluster| cluster.len() > 1)
            {
                let extra = metrics.loop_step * (cluster.len() - 1) as f64 + metrics.loop_inset();
                if !extra.is_finite() {
                    return Err(PRECISION);
                }
                let reserve = &mut self.scopes[cluster[0].1].loop_reserve;
                *reserve = reserve.max(extra);
            }
        }
        Ok(edges)
    }

    fn link(
        &mut self,
        proj: Projection,
        sides: [Side; 2],
        edge: Option<usize>,
    ) -> LayoutResult<()> {
        if let [Some(first), Some(next)] = proj.items
            && first != next
        {
            push(
                &mut self.scopes[proj.scope].links,
                Link {
                    ends: proj.ends,
                    items: [first, next],
                    sides,
                    edge,
                },
            )?;
        }
        Ok(())
    }
}

pub(crate) fn measured_runways(
    edge: &crate::EdgeSpec,
    profile: Option<CardGridGeometryProfile>,
) -> [f64; 2] {
    let resolved = edge.marker_runways();
    if profile != Some(CardGridGeometryProfile::Classic) {
        return resolved;
    }
    let raw = edge.raw_marker_runways();
    let markers = [edge.start_marker, edge.end_marker];
    std::array::from_fn(|i| {
        if raw[i] >= markers[i].length.max(crate::MIN_MARKER_LEAD) {
            resolved[i]
        } else {
            0.0
        }
    })
}

fn port_side(hint: PortSideHint, fallback: Side) -> Side {
    match hint {
        PortSideHint::Auto => fallback,
        PortSideHint::Side(s) | PortSideHint::FixedOffset { side: s, .. } => s,
    }
}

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

pub(crate) fn rect(drawing: &LayoutOutput, item: usize) -> Rect {
    drawing
        .nodes
        .get(item)
        .copied()
        .unwrap_or_else(|| drawing.groups[item - drawing.nodes.len()].rect)
}

pub(crate) fn item_rect_mut(drawing: &mut LayoutOutput, item: usize) -> &mut Rect {
    if item < drawing.nodes.len() {
        &mut drawing.nodes[item]
    } else {
        &mut drawing.groups[item - drawing.nodes.len()].rect
    }
}

pub(crate) fn is_top_title(position: TitlePosition) -> bool {
    matches!(
        position,
        TitlePosition::TopAuto
            | TitlePosition::TopLeft
            | TitlePosition::TopCenter
            | TitlePosition::TopRight
    )
}

fn architecture_group_padding(group: &GroupSpec, scope: &Scope, metrics: Metrics) -> Insets {
    let min = metrics.separation;
    let [top, right, bottom, left] = scope.port_padding;
    let mut pad = Insets {
        left: group.padding.left.max(left).max(min),
        top: group.padding.top.max(top).max(min),
        right: group.padding.right.max(right).max(min),
        bottom: group.padding.bottom.max(bottom).max(min),
    };
    if scope.loop_reserve > 0.0 {
        let outer = metrics.margin() + scope.loop_reserve;
        pad.top = pad.top.max(outer);
        pad.right = pad.right.max(outer);
        pad.bottom = pad.bottom.max(outer);
        pad.left = pad.left.max(outer);
    }
    if let Some(title) = group.title {
        if top > 0.0 || bottom > 0.0 {
            // A title can displace an entry from the top or bottom face into a side aisle.
            pad.left = pad.left.max(2.0 * min);
            pad.right = pad.right.max(2.0 * min);
        }
        let (band, port) = if is_top_title(group.title_position) {
            (&mut pad.top, top)
        } else {
            (&mut pad.bottom, bottom)
        };
        let aisle = if scope.has_border_route {
            2.0 * min
        } else {
            min
        };
        *band = band.max(metrics.title_inset() + title.height + aisle.max(12.0).max(port));
    }
    pad
}

pub(crate) fn group_title_center(
    group: &GroupSpec,
    rect: Rect,
    margin: f64,
    top_auto_left: bool,
) -> Option<Point> {
    group.title.map(|t| {
        let x = match group.title_position {
            TitlePosition::TopAuto if top_auto_left => rect.x + margin + t.width / 2.0,
            TitlePosition::TopLeft | TitlePosition::BottomLeft => rect.x + margin + t.width / 2.0,
            TitlePosition::TopRight | TitlePosition::BottomRight => {
                rect.x + rect.width - margin - t.width / 2.0
            }
            _ => rect.center().x,
        };
        let y = if is_top_title(group.title_position) {
            rect.y + margin + t.height / 2.0
        } else {
            rect.y + rect.height - margin - t.height / 2.0
        };
        Point { x, y }
    })
}

pub(crate) fn checked_rect(rect: Rect) -> LayoutResult<Rect> {
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    if ![rect.x, rect.y, rect.width, rect.height, right, bottom]
        .into_iter()
        .all(f64::is_finite)
        || (rect.width > 0.0 && right <= rect.x)
        || (rect.height > 0.0 && bottom <= rect.y)
    {
        return Err(PRECISION);
    }
    Ok(rect)
}

pub(crate) fn checked_gap(end: f64, next: f64, gap: f64) -> LayoutResult<f64> {
    if !next.is_finite() || (gap > 0.0 && next <= end) {
        return Err(PRECISION);
    }
    Ok(next)
}
