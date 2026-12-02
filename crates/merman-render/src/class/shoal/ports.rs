use super::ShoalMeasurement;
use super::terminals::TerminalSeat;
use crate::Result;
use crate::graph_layout::contour::ShapePortProfile;
use crate::graph_layout::ir::{
    Axis, Direction, Endpoint, Marker, MeasuredGraph, RoutePoint, Side, Size, SolvedGraph,
};
use crate::layout_work::OperationLayoutWorkControl;
use merman_layout_shoal::{LayoutError, PortSideHint, Spacing};
use rustc_hash::FxHashMap;

pub(super) type PortHints = (PortSideHint, PortSideHint);

#[derive(Default)]
pub(super) struct ResizedFaces(Vec<(Endpoint, Size)>);

impl ResizedFaces {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn record(
        &mut self,
        endpoint: Endpoint,
        original: Size,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        work.charge_adapter(1)?;
        self.0
            .try_reserve(1)
            .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
        self.0.push((endpoint, original));
        Ok(())
    }

    pub(super) fn restore(
        self,
        measured: &mut ShoalMeasurement<'_>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        work.charge_adapter(self.0.len())?;
        for (endpoint, size) in self.0.into_iter().rev() {
            work.checkpoint()?;
            measured.set_size(endpoint, size);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Footprint {
    label_width: Option<f64>,
    marker_half: f64,
}

impl Footprint {
    fn new(label: Option<Size>, marker: Marker, side: Side) -> Self {
        Self {
            label_width: label.map(|label| match side.axis() {
                Axis::Horizontal => label.height,
                Axis::Vertical => label.width,
            }),
            marker_half: marker.width / 2.0,
        }
    }

    fn pitch(self, next: Self, shaft_outset: f64, spacing: Spacing) -> f64 {
        let gutter = |label: Option<f64>, peer_marker: f64| {
            label.map_or(0.0, |width| {
                width + shaft_outset + peer_marker.max(shaft_outset) + 2.0
            })
        };
        spacing
            .min_port_pitch
            .max(self.marker_half.max(shaft_outset) + next.marker_half.max(shaft_outset) + 2.0)
            .max(gutter(self.label_width, next.marker_half))
            .max(gutter(next.label_width, self.marker_half))
    }
}

#[derive(Clone, Copy, Default)]
struct FaceDemand {
    previous: Option<Footprint>,
    first_peer: Option<Endpoint>,
    multiple_peers: bool,
    contacts: usize,
    labels: usize,
    span: f64,
}

fn flow_faces(direction: Direction) -> [Side; 2] {
    match direction {
        Direction::Down => [Side::Bottom, Side::Top],
        Direction::Up => [Side::Top, Side::Bottom],
        Direction::Right => [Side::Right, Side::Left],
        Direction::Left => [Side::Left, Side::Right],
    }
}

/// Give dense incoming and outgoing runs room before routing. Their order here is the measured
/// occurrence order and supplies a size estimate. Shoal still chooses the actual contacts.
pub(super) fn reserve_dense_terminal_faces(
    measured: &mut ShoalMeasurement<'_>,
    shaft_outset: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<ResizedFaces> {
    let graph = &measured.graph;
    let mut resized = ResizedFaces::default();
    if graph.edges.len() < 3 {
        return Ok(resized);
    }
    let spacing = Spacing::default();
    let wide_shaft = 2.0 * shaft_outset + 2.0 > spacing.min_port_pitch;
    work.charge_adapter(graph.edges.len())?;
    if !wide_shaft
        && graph
            .edges
            .iter()
            .filter(|edge| edge.start_label.is_some() || edge.end_label.is_some())
            .take(2)
            .count()
            < 2
    {
        return Ok(resized);
    }
    let faces = flow_faces(graph.direction);
    work.charge_adapter(graph.groups.len())?;
    // A crossed namespace can inherit a different flow from its declaration. In a mixed-axis
    // graph, reserve from physical contacts after layout so neither axis is enlarged speculatively.
    if graph.groups.iter().any(|group| {
        group
            .direction
            .is_some_and(|dir| flow_faces(dir)[0].axis() != faces[0].axis())
    }) {
        return Ok(resized);
    }
    let node_count = graph.nodes.len();
    work.charge_adapter(work.checked_mul(node_count, 2)?)?;
    work.charge_adapter(work.checked_mul(graph.edges.len(), 2)?)?;
    let mut demands = work.try_filled(node_count, [FaceDemand::default(); 2])?;
    for edge in &graph.edges {
        work.checkpoint()?;
        if edge.source == edge.target {
            continue;
        }
        for (end, (endpoint, peer, label, marker)) in [
            (
                edge.source,
                edge.target,
                edge.start_label,
                edge.start_marker,
            ),
            (edge.target, edge.source, edge.end_label, edge.end_marker),
        ]
        .into_iter()
        .enumerate()
        {
            let Endpoint::Node(node) = endpoint else {
                continue;
            };
            let demand = &mut demands[node as usize][end];
            demand.multiple_peers |= *demand.first_peer.get_or_insert(peer) != peer;
            let footprint = Footprint::new(label, marker, faces[end]);
            if let Some(previous) = demand.previous.replace(footprint) {
                demand.span += previous.pitch(footprint, shaft_outset, spacing);
            }
            demand.contacts += 1;
            demand.labels += usize::from(label.is_some());
        }
    }
    for (node, ends) in demands.into_iter().enumerate() {
        work.checkpoint()?;
        // Opposite faces share the same box dimension. Sparse faces and single-peer bundles
        // keep their measured size until routing reveals the room available at their contacts.
        let mut span = 0.0_f64;
        for demand in ends.into_iter().filter(|demand| {
            demand.contacts >= 3 && demand.multiple_peers && (wide_shaft || demand.labels >= 2)
        }) {
            if !demand.span.is_finite() {
                return Err(work.record_arithmetic_overflow().into());
            }
            span = span.max(demand.span);
        }
        let endpoint = Endpoint::Node(node as u32);
        if span > measured.profiles[node].port_span(faces[0])
            && let Some(original) = measured.reserve_face(endpoint, faces[0], span)
        {
            resized.record(endpoint, original, work)?;
        }
    }
    Ok(resized)
}

struct ParallelMember {
    edge: usize,
    reversed: bool,
    ports: [f64; 2],
    ink_width: f64,
}

pub(super) fn parallel_ports(
    graph: &MeasuredGraph,
    profiles: &[ShapePortProfile],
    solved: &SolvedGraph,
    shaft_outset: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<PortHints>> {
    work.charge_adapter(graph.edges.len())?;
    if graph
        .edges
        .iter()
        .filter(|edge| edge.label.is_some())
        .take(3)
        .count()
        < 3
    {
        return Ok(Vec::new());
    }
    work.charge_adapter(graph.nodes.len())?;
    let mut face_counts = work.try_filled(graph.nodes.len(), [0usize; 4])?;
    let mut bundles: FxHashMap<_, Vec<ParallelMember>> = FxHashMap::default();
    for (index, (edge, spec)) in solved.edges.iter().zip(&graph.edges).enumerate() {
        work.charge_adapter(0)?;
        let mut sides = [edge.ports.0, edge.ports.1];
        for (endpoint, side) in [(edge.source, sides[0]), (edge.target, sides[1])] {
            if let Endpoint::Node(node) = endpoint {
                face_counts[node as usize][side as usize] += 1;
            }
        }
        let (Endpoint::Node(a), Endpoint::Node(b), Some(label)) =
            (edge.source, edge.target, spec.label)
        else {
            continue;
        };
        if a == b || sides[0] == sides[1] || sides[0].axis() != sides[1].axis() {
            continue;
        }
        let [first, .., last] = edge.points.as_slice() else {
            continue;
        };
        let reversed = a > b;
        let mut nodes = [a as usize, b as usize];
        let mut ports = [across(sides[0], *first), across(sides[1], *last)];
        if reversed {
            nodes.swap(0, 1);
            sides.swap(0, 1);
            ports.swap(0, 1);
        }
        let label_width = match sides[0].axis() {
            Axis::Horizontal => label.height,
            Axis::Vertical => label.width,
        };
        bundles
            .try_reserve(1)
            .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
        let members = bundles
            .entry((nodes, sides.map(|side| side as usize)))
            .or_default();
        members
            .try_reserve(1)
            .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
        members.push(ParallelMember {
            edge: index,
            reversed,
            ports,
            ink_width: label_width
                .max(spec.start_marker.width.max(spec.end_marker.width))
                .max(2.0 * shaft_outset),
        });
    }

    if bundles.is_empty() {
        return Ok(Vec::new());
    }
    let mut qualifying = work.try_vec_with_capacity(bundles.len())?;
    for ((nodes, face_indices), members) in bundles {
        let count = members.len();
        // Preserve any face order that the solver shares with connections outside this bundle.
        if count < 3 || (0..2).any(|end| face_counts[nodes[end]][face_indices[end]] != count) {
            continue;
        }
        qualifying.push(((nodes, face_indices), members));
    }
    if qualifying.len() > 1 {
        let levels = qualifying.len().ilog2() as usize + 1;
        work.charge_adapter(work.checked_mul(qualifying.len(), levels)?)?;
        qualifying.sort_unstable_by_key(|(key, _)| *key);
    }

    let mut hints = Vec::new();
    for ((nodes, _), mut members) in qualifying {
        let count = members.len();
        work.charge_adapter(work.checked_mul(count, count.ilog2() as usize + 1)?)?;
        members
            .sort_unstable_by(|a, b| a.ports[0].total_cmp(&b.ports[0]).then(a.edge.cmp(&b.edge)));
        if members
            .windows(2)
            .any(|pair| pair[0].ports[1] > pair[1].ports[1])
        {
            continue;
        }
        let first = &members[0];
        let last = &members[count - 1];
        let (a, b) = solved.edges[first.edge].ports;
        let sides = if first.reversed { [b, a] } else { [a, b] };
        let usable = [0, 1].map(|end| profiles[nodes[end]].port_span(sides[end]));
        if usable.iter().any(|&span| !span.is_finite() || span <= 0.0) {
            continue;
        }
        let steps = (count - 1) as f64;
        let ink = members
            .iter()
            .map(|member| member.ink_width)
            .fold(0.0, f64::max);
        let spans = usable.map(|span| (steps * ink).clamp(span * 0.6, span * 0.75));
        if (0..2).any(|end| spans[end] <= last.ports[end] - first.ports[end]) {
            continue;
        }
        initialize_hints(&mut hints, solved.edges.len(), work)?;
        for (slot, member) in members.iter().enumerate() {
            let fraction = slot as f64 / steps - 0.5;
            let [a, b] = [0, 1].map(|end| PortSideHint::FixedOffset {
                side: sides[end],
                offset: fraction * spans[end],
            });
            hints[member.edge] = if member.reversed { (b, a) } else { (a, b) };
        }
    }
    Ok(hints)
}

struct TerminalContact {
    endpoint: Endpoint,
    side: Side,
    edge: usize,
    start: bool,
    cross: f64,
    peer_cross: f64,
    footprint: Footprint,
}

impl TerminalContact {
    fn face(&self) -> (bool, u32, usize) {
        let (group, id) = match self.endpoint {
            Endpoint::Node(id) => (false, id),
            Endpoint::Group(id) => (true, id),
        };
        (group, id, self.side as usize)
    }
}

/// Reuse the solver's contact order, giving coalesced contacts the order of their remote ends.
/// A second solve receives the enlarged faces and ordered ports before laying out the routes.
/// The original terminal dimensions remain on the edges for the solver's rank gap budget.
pub(super) fn reserve_terminal_faces(
    measured: &mut ShoalMeasurement<'_>,
    solved: &SolvedGraph,
    shaft_outset: f64,
    seats: Option<&[[TerminalSeat; 2]]>,
    hints: &mut Vec<PortHints>,
    resized: &mut ResizedFaces,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let edges = &measured.graph.edges;
    let spacing = Spacing::default();
    let wide_shaft = 2.0 * shaft_outset + 2.0 > spacing.min_port_pitch;
    work.charge_adapter(edges.len())?;
    if edges.len() < 2
        || (!wide_shaft
            && !edges
                .iter()
                .any(|edge| edge.start_label.is_some() || edge.end_label.is_some()))
    {
        return Ok(());
    }
    let capacity = work.checked_mul(edges.len(), 2)?;
    work.charge_adapter(capacity)?;
    let mut contacts = work.try_vec_with_capacity(capacity)?;
    for (edge, (spec, physical)) in edges.iter().zip(&solved.edges).enumerate() {
        work.charge_adapter(0)?;
        let [first, .., last] = physical.points.as_slice() else {
            continue;
        };
        for (start, endpoint, authored, side, tip, remote, label, marker) in [
            (
                true,
                physical.source,
                spec.source,
                physical.ports.0,
                *first,
                *last,
                spec.start_label,
                spec.start_marker,
            ),
            (
                false,
                physical.target,
                spec.target,
                physical.ports.1,
                *last,
                *first,
                spec.end_label,
                spec.end_marker,
            ),
        ] {
            if endpoint == authored {
                contacts.push(TerminalContact {
                    endpoint,
                    side,
                    edge,
                    start,
                    cross: across(side, tip),
                    peer_cross: across(side, remote),
                    footprint: Footprint::new(label, marker, side),
                });
            }
        }
    }
    let count = contacts.len();
    work.charge_adapter(work.checked_mul(count, count.max(1).ilog2() as usize + 1)?)?;
    contacts.sort_unstable_by(|a, b| {
        a.face()
            .cmp(&b.face())
            .then(a.cross.total_cmp(&b.cross))
            .then(a.peer_cross.total_cmp(&b.peer_cross))
            .then(a.edge.cmp(&b.edge))
            .then(a.start.cmp(&b.start))
    });
    for face in contacts.chunk_by(|a, b| a.face() == b.face()) {
        work.charge_adapter(work.checked_mul(face.len(), 5)?)?;
        if face.len() < 2
            || (!wide_shaft
                && !face
                    .iter()
                    .any(|contact| contact.footprint.label_width.is_some()))
        {
            continue;
        }
        // Loop lobes have a separate face allocator and already reserve their own terminal room.
        if face.iter().any(|contact| {
            let edge = &solved.edges[contact.edge];
            edge.source == edge.target
        }) {
            continue;
        }
        let pitch = |pair: &[TerminalContact]| {
            pair[0]
                .footprint
                .pitch(pair[1].footprint, shaft_outset, spacing)
        };
        let current_pitch = |pair: &[TerminalContact]| pair[1].cross - pair[0].cross;
        if face
            .windows(2)
            .all(|pair| current_pitch(pair) + 1e-6 >= pitch(pair))
        {
            continue;
        }
        // A nominally narrow slot can have a clear seat along its lead. Keep the first drawing
        // when its label ink and marker runways fit and the physical ports remain distinct.
        if let Some(seats) = seats
            && !face
                .iter()
                .any(|contact| seats[contact.edge][usize::from(contact.start)].crowded)
            && face.windows(2).all(|pair| {
                let [a, b] = [&pair[0], &pair[1]];
                let ink = a.footprint.marker_half.max(shaft_outset)
                    + b.footprint.marker_half.max(shaft_outset);
                b.cross - a.cross + 1e-6 >= spacing.min_port_pitch.max(ink)
            })
        {
            continue;
        }
        // Adjacent shafts may already have distinct compound crossing lanes. Widen only
        // the gaps that need ink clearance so refining one label keeps those lanes apart.
        let preserved_pitch = |pair: &[TerminalContact]| current_pitch(pair).max(pitch(pair));
        let span: f64 = face.windows(2).map(preserved_pitch).sum();
        if !span.is_finite() {
            return Err(work.record_arithmetic_overflow().into());
        }
        let first = &face[0];
        if let Some(original) = measured.reserve_face(first.endpoint, first.side, span) {
            resized.record(first.endpoint, original, work)?;
        }
        initialize_hints(hints, solved.edges.len(), work)?;
        let mut offset = -span / 2.0;
        let mut gaps = face.windows(2).map(preserved_pitch);
        for contact in face {
            let hint = PortSideHint::FixedOffset {
                side: contact.side,
                offset,
            };
            let pair = &mut hints[contact.edge];
            if contact.start {
                pair.0 = hint;
            } else {
                pair.1 = hint;
            }
            if let Some(gap) = gaps.next() {
                offset += gap;
            }
        }
    }
    Ok(())
}

fn initialize_hints(
    hints: &mut Vec<PortHints>,
    count: usize,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    if hints.is_empty() {
        work.charge_adapter(count)?;
        hints
            .try_reserve_exact(count)
            .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
        hints.resize(count, (PortSideHint::Auto, PortSideHint::Auto));
    }
    Ok(())
}

fn across(side: Side, point: RoutePoint) -> f64 {
    match side.axis() {
        Axis::Horizontal => point.y,
        Axis::Vertical => point.x,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_layout::ir::{
        MeasuredEdge, MeasuredGroup, MeasuredNode, RoutingStyle, SolvedEdge, TitlePosition,
    };
    use crate::graph_layout::placement::layered;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use std::sync::Arc;

    #[test]
    fn terminal_face_reservation_uses_the_solved_namespace_axis() {
        let size = Size {
            width: 60.0,
            height: 36.0,
        };
        let source = Endpoint::Node(0);
        let graph = MeasuredGraph {
            direction: Direction::Right,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 44.0,
            rank_spacing: 48.0,
            component_spacing: 50.0,
            inherit_crossed_group_direction: true,
            nodes: (0..4)
                .map(|seq| MeasuredNode::new(size, seq, Some(0)))
                .collect(),
            groups: vec![MeasuredGroup {
                seq: 0,
                parent: None,
                direction: Some(Direction::Down),
                padding: kurbo::Insets::uniform(16.0),
                min_size: Size::default(),
                title: None,
                title_position: TitlePosition::TopCenter,
            }],
            edges: (1..4)
                .map(|target| MeasuredEdge {
                    source,
                    target: Endpoint::Node(target),
                    min_rank_span: 1,
                    weight: 1.0,
                    label: None,
                    start_label: Some(Size {
                        width: 84.0,
                        height: 14.0,
                    }),
                    end_label: None,
                    start_marker: Marker::default(),
                    end_marker: Marker::default(),
                })
                .collect(),
        };
        let mut measured = ShoalMeasurement {
            graph,
            direction_name: "LR".into(),
            node_ids: vec!["A", "B", "C", "D"],
            group_ids: vec!["Scope"],
            edge_ids: Vec::new(),
            profiles: vec![ShapePortProfile::rectangle(size.width, size.height); 4],
        };
        let mut work = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::trusted_native(),
        )));
        assert!(
            reserve_dense_terminal_faces(&mut measured, 0.5, &mut work)
                .unwrap()
                .is_empty()
        );
        assert_eq!(measured.graph.nodes[0].size, size);
        let (solved, _) = layered::solve(
            &measured.graph,
            measured.node_ids.iter().copied(),
            measured.group_ids.iter().copied(),
            None,
            Default::default(),
            &mut work,
        )
        .unwrap();
        assert_eq!(solved.groups[0].direction, Direction::Down);
        assert!(solved.edges.iter().all(|edge| edge.ports.0 == Side::Bottom));
        let mut hints = Vec::new();
        reserve_terminal_faces(
            &mut measured,
            &solved,
            0.5,
            None,
            &mut hints,
            &mut ResizedFaces::default(),
            &mut work,
        )
        .unwrap();
        assert_eq!(measured.graph.nodes[0].size.height, size.height);
        assert!(measured.graph.nodes[0].size.width > size.width);
        assert!(hints.iter().all(|&(from, _)| matches!(
            from,
            PortSideHint::FixedOffset {
                side: Side::Bottom,
                ..
            }
        )));
    }

    #[test]
    fn parallel_ports_require_a_finite_positive_span_at_both_ends() {
        let source = Endpoint::Node(0);
        let target = Endpoint::Node(1);
        let size = Size {
            width: 80.0,
            height: 80.0,
        };
        let graph = MeasuredGraph {
            direction: Direction::Right,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 0.0,
            rank_spacing: 0.0,
            component_spacing: 0.0,
            inherit_crossed_group_direction: false,
            nodes: vec![
                MeasuredNode::new(size, 0, None),
                MeasuredNode::new(size, 1, None),
            ],
            groups: Vec::new(),
            edges: (0..3)
                .map(|_| MeasuredEdge {
                    source,
                    target,
                    min_rank_span: 1,
                    weight: 1.0,
                    label: Some(Size {
                        width: 24.0,
                        height: 10.0,
                    }),
                    start_label: None,
                    end_label: None,
                    start_marker: Default::default(),
                    end_marker: Default::default(),
                })
                .collect(),
        };
        let solved = SolvedGraph {
            direction: graph.direction,
            bounds: Default::default(),
            nodes: Vec::new(),
            node_ranks: Vec::new(),
            groups: Vec::new(),
            edges: (0..3)
                .map(|i| SolvedEdge {
                    source,
                    target,
                    points: vec![
                        RoutePoint::new(80.0, f64::from(i), Axis::Horizontal),
                        RoutePoint::new(160.0, f64::from(i), Axis::Horizontal),
                    ],
                    ports: (Side::Right, Side::Left),
                    label: None,
                    start_label: None,
                    end_label: None,
                    corridor_clearance: 0.0,
                    reversed_for_ranking: false,
                })
                .collect(),
            border_stitches: Vec::new(),
        };
        let profile = ShapePortProfile::rectangle(size.width, size.height);
        let mut work = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::constrained(),
        )));
        let hints = parallel_ports(
            &graph,
            &[profile.clone(), profile.clone()],
            &solved,
            0.5,
            &mut work,
        )
        .unwrap();
        assert_eq!(hints.len(), 3);
        assert!(hints.iter().all(|(start, end)| {
            matches!(start, PortSideHint::FixedOffset { offset, .. } if offset.is_finite())
                && matches!(end, PortSideHint::FixedOffset { offset, .. } if offset.is_finite())
        }));
        for span in [0.0, -5.0, f64::NAN, f64::INFINITY] {
            for (end, side) in [(0, Side::Right), (1, Side::Left)] {
                let mut profiles = [profile.clone(), profile.clone()];
                profiles[end] = profile.clone().with_port_span(side, span);
                assert!(
                    parallel_ports(&graph, &profiles, &solved, 0.5, &mut work)
                        .unwrap()
                        .is_empty()
                );
            }
        }
    }

    #[test]
    fn parallel_ports_charges_multiple_bundles_in_deterministic_key_order() {
        use crate::resources::ResourceLimitId;

        let size = Size {
            width: 80.0,
            height: 80.0,
        };
        let make_edge = |source, target| MeasuredEdge {
            source: Endpoint::Node(source),
            target: Endpoint::Node(target),
            min_rank_span: 1,
            weight: 1.0,
            label: Some(Size {
                width: 24.0,
                height: 10.0,
            }),
            start_label: None,
            end_label: None,
            start_marker: Default::default(),
            end_marker: Default::default(),
        };
        let make_solved = |source, target, offset: f64| SolvedEdge {
            source: Endpoint::Node(source),
            target: Endpoint::Node(target),
            points: vec![
                RoutePoint::new(80.0, offset, Axis::Horizontal),
                RoutePoint::new(160.0, offset, Axis::Horizontal),
            ],
            ports: (Side::Right, Side::Left),
            label: None,
            start_label: None,
            end_label: None,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        };

        // Bundle ([2, 3], ...) has 4 edges; bundle ([0, 1], ...) has 3 edges.
        // Regardless of FxHashMap bucket order, sorted key order processes ([0, 1]) before ([2, 3]).
        let edges = vec![
            make_edge(2, 3),
            make_edge(2, 3),
            make_edge(2, 3),
            make_edge(2, 3),
            make_edge(0, 1),
            make_edge(0, 1),
            make_edge(0, 1),
        ];
        let solved_edges = vec![
            make_solved(2, 3, 0.0),
            make_solved(2, 3, 1.0),
            make_solved(2, 3, 2.0),
            make_solved(2, 3, 3.0),
            make_solved(0, 1, 0.0),
            make_solved(0, 1, 1.0),
            make_solved(0, 1, 2.0),
        ];
        let graph = MeasuredGraph {
            direction: Direction::Right,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 0.0,
            rank_spacing: 0.0,
            component_spacing: 0.0,
            inherit_crossed_group_direction: false,
            nodes: (0..4)
                .map(|seq| MeasuredNode::new(size, seq, None))
                .collect(),
            groups: Vec::new(),
            edges,
        };
        let solved = SolvedGraph {
            direction: graph.direction,
            bounds: Default::default(),
            nodes: Vec::new(),
            node_ranks: Vec::new(),
            groups: Vec::new(),
            edges: solved_edges,
            border_stitches: Vec::new(),
        };
        let profiles = vec![ShapePortProfile::rectangle(size.width, size.height); 4];

        // Exact accounting in deterministic key order:
        // edges (7) + nodes (4) + sort 2 bundles (2 * 2 = 4)
        // + bundle [0,1] (3 * 2 = 6) + initialize_hints (7)
        // + bundle [2,3] (4 * 3 = 12) = 40.
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let hints = parallel_ports(&graph, &profiles, &solved, 0.5, &mut work).unwrap();
        work.finish().unwrap();
        assert_eq!(hints.len(), 7);
        assert_eq!(meter.used(), 40);

        // With ceiling 20, bundle [0,1] (cost 6 -> total 21) always trips before [2,3] (cost 12 -> 27).
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 20)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let crate::Error::ResourceLimitExceeded(error) =
            parallel_ports(&graph, &profiles, &solved, 0.5, &mut work).unwrap_err()
        else {
            panic!("expected deterministic ceiling error on first sorted bundle");
        };
        assert_eq!((error.actual, error.max), (21, 20));
    }
}
