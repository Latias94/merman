//! Direct placement of a single track or a two-rank fan with a certified shared contact.

use super::{Expanded, OrderSlot, canonical_size, pack, physical_side, run_packed_with_order};
use super::{routing, validate};
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{
    ArenaLayoutGeometry, Axis, Direction, EdgeGeometry, Graph, LayoutDetail, LayoutGeometry,
    Options, PortSideHint, Rect, RoutePoint, RoutingStyle, ShapeContourHint, Side, Size,
    WidthPolicy,
};
use std::ops::Range;

pub(crate) fn may_run(graph: &Graph, options: &Options) -> bool {
    options.width_policy == WidthPolicy::Natural
        && !options.reuse_unchanged_components
        && !options.capture_node_ranks
        && graph.groups.is_empty()
        && graph.lane_order.is_empty()
        && graph.rank_constraints.is_empty()
        && graph.nodes.len() >= 2
        && graph.edges.len() == graph.nodes.len() - 1
        && options.rank_policy == crate::RankPolicy::TightenedLongestPath
        && options.packing_override.is_none()
        && options.routing != RoutingStyle::Orthogonal
}

pub(crate) fn run(
    graph: &Graph,
    options: &Options,
    expanded: &mut Expanded,
    detail: LayoutDetail,
    work: &mut Work<'_>,
) -> LayoutResult<crate::LayoutSolution> {
    let input = validate::validate_input(graph, options, work)?;
    let incidence = &mut expanded.simple_incidence;
    let attempt = match classify(graph, &input.endpoints, incidence, work)? {
        Some(Topology::Chain(source)) => chain(graph, options, source, incidence, work),
        Some(Topology::Star { hub, incoming }) => {
            star(graph, options, hub, incoming, incidence, work)
        }
        _ => Ok(None),
    };
    match attempt {
        Ok(Some(geometry)) => return Ok(crate::LayoutSolution::Simple(geometry)),
        Ok(None) | Err(crate::LayoutError::Precision(_)) => {}
        Err(error) => return Err(error),
    }
    work.finish()?;
    run_packed_with_order(
        graph,
        options,
        expanded,
        detail,
        None,
        OrderSlot::Validated(input),
        work,
    )
    .map(|(output, _)| crate::LayoutSolution::General(output))
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Incident {
    incoming: u32,
    outgoing: u32,
    edge: u32,
}

crate::scratch::retention_weights! { Incident => 12 }

enum Topology {
    Chain(usize),
    Star { hub: usize, incoming: bool },
}

fn classify(
    graph: &Graph,
    endpoints: &[(u32, u32)],
    incidence: &mut Vec<Incident>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Topology>> {
    let n = graph.nodes.len();
    work.charge(n)?;
    crate::scratch::clear_reserve(incidence, n)?;
    incidence.resize(n, Incident::default());
    let mut eligible = true;
    for node in &graph.nodes {
        work.visit(1)?;
        eligible &= node.contour == ShapeContourHint::Rectangle
            && node.anchor_y.is_none()
            && node.order_hint.is_none()
            && node.order_hint_direction.is_none()
            && node.position_hint.is_none()
            && node.flow_relative_axis.is_none()
            && !node.split_incoming_ports
            && node.solver == Default::default()
            && node.size.width > 0.0
            && node.size.height > 0.0;
    }
    for (edge, (&(source, target), spec)) in endpoints.iter().zip(&graph.edges).enumerate() {
        work.visit(1)?;
        eligible &= source != target
            && spec.min_rank_span <= 1
            && spec.source_port == PortSideHint::Auto
            && spec.target_port == PortSideHint::Auto
            && spec.label.is_none()
            && spec.start_label.is_none()
            && spec.end_label.is_none();
        incidence[source as usize].outgoing += 1;
        incidence[target as usize].incoming += 1;
        incidence[source as usize].edge = edge as u32;
        // A leaf can retrieve its unique incident edge in either direction.
        if incidence[target as usize].outgoing == 0 {
            incidence[target as usize].edge = edge as u32;
        }
    }
    if !eligible {
        return Ok(None);
    }
    let degree = (n - 1) as u32;
    let (mut source, mut sink, mut hub) = (None, None, None);
    let mut chain = true;
    for (node, incident) in incidence.iter().enumerate() {
        work.visit(1)?;
        match (incident.incoming, incident.outgoing) {
            (0, 1) if source.is_none() => source = Some(node),
            (1, 0) if sink.is_none() => sink = Some(node),
            (1, 1) => {}
            _ => chain = false,
        }
        if n > 2 {
            match (incident.incoming, incident.outgoing) {
                (0, out) if out == degree => hub = Some((node, false)),
                (input, 0) if input == degree => hub = Some((node, true)),
                _ => {}
            }
        }
    }
    if let (true, Some(source), Some(sink)) = (chain, source, sink) {
        let mut node = source;
        for _ in 0..endpoints.len() {
            work.visit(1)?;
            if node == sink {
                // The source-to-sink path left behind a disconnected directed cycle.
                return Ok(None);
            }
            node = endpoints[incidence[node].edge as usize].1 as usize;
        }
        return Ok((node == sink).then_some(Topology::Chain(source)));
    }
    if let Some((hub, incoming)) = hub {
        for (node, degree) in incidence.iter().enumerate() {
            work.visit(1)?;
            if node != hub
                && (degree.incoming, degree.outgoing) != if incoming { (0, 1) } else { (1, 0) }
            {
                return Ok(None);
            }
        }
        return Ok(Some(Topology::Star { hub, incoming }));
    }
    Ok(None)
}

fn chain(
    graph: &Graph,
    options: &Options,
    source: usize,
    incident: &[Incident],
    work: &mut Work<'_>,
) -> LayoutResult<Option<ArenaLayoutGeometry>> {
    let n = graph.nodes.len();
    let m = graph.edges.len();
    work.charge(n)?;
    let mut nodes = filled(n, Rect::default())?;
    work.charge(m)?;
    let mut clearances = filled(m, 0.0_f64)?;
    let nominal = options.spacing.rank;
    if nominal <= 0.0 {
        return Ok(None);
    }
    let (mut node, mut top) = (source, 0.0);
    let curved = options.routing == RoutingStyle::Curved;
    for rank in 0..n {
        work.visit(1)?;
        let size = canonical_size(graph.direction, graph.nodes[node].size);
        let bottom = routing::advance(top, size.height)?;
        let y = if rank == 0 { bottom - size.height } else { top };
        let rect = Rect {
            x: -size.width * 0.5,
            y,
            width: size.width,
            height: size.height,
        };
        // Compaction uses the box bottom, while the router advances from the band bottom.
        // A rounding step between the two can admit a slide and revoke its certificates.
        if !valid_rank_box(rect, top, bottom)
            || (options.compact_ranks && rect.y + rect.height != bottom)
        {
            return Ok(None);
        }
        nodes[node] = rect;
        if rank < m {
            let edge = incident[node].edge as usize;
            let spec = &graph.edges[edge];
            let [a, b] = if curved {
                spec.sweep_runways()
            } else {
                [spec.start_marker.length, spec.end_marker.length]
            };
            if a + b > nominal {
                return Ok(None);
            }
            top = routing::advance(bottom, nominal)?;
            node = endpoint(spec.target);
        }
    }
    if curved {
        let mut node = source;
        let mut previous: Option<usize> = None;
        for rank in 0..m {
            work.visit(1)?;
            let edge = incident[node].edge as usize;
            let spec = &graph.edges[edge];
            let target = endpoint(spec.target);
            let a = nodes[node];
            let b = nodes[target];
            let above = previous.map_or(f64::INFINITY, |id| {
                let r = nodes[endpoint(graph.edges[id].source)];
                a.y - (r.y + r.height)
            });
            let next = (rank + 1 < m).then_some(incident[target].edge as usize);
            let below = next.map_or(f64::INFINITY, |id| {
                nodes[endpoint(graph.edges[id].target)].y - (b.y + b.height)
            });
            let retained = if options.compact_ranks {
                options.spacing.edge
            } else {
                f64::INFINITY
            };
            let mut radius = 0.99 * above.min(below).min(retained);
            if radius.is_infinite() {
                // The generic shaft has no finite neighborhood to bound this certificate.
                return Ok(None);
            }
            let has_ink = |mark: crate::MarkerMetrics| mark.length > 0.0 && mark.width > 0.0;
            if previous.is_some_and(|id| has_ink(graph.edges[id].end_marker)) {
                radius = radius.min(0.99 * a.height);
            }
            if next.is_some_and(|id| has_ink(graph.edges[id].start_marker)) {
                radius = radius.min(0.99 * b.height);
            }
            clearances[edge] = radius;
            previous = Some(edge);
            node = target;
        }
    }
    let mut drawing = SimpleDrawing::new(nodes, m, 2, work)?;
    for (i, edge) in graph.edges.iter().enumerate() {
        work.visit(1)?;
        let a = drawing.nodes[endpoint(edge.source)];
        let b = drawing.nodes[endpoint(edge.target)];
        drawing.push(
            &[
                RoutePoint::new(0.0, a.y + a.height, Axis::Vertical),
                RoutePoint::new(0.0, b.y, Axis::Vertical),
            ],
            clearances[i],
            work,
        )?;
    }
    drawing.finish(graph, work)
}

fn endpoint(endpoint: crate::Endpoint) -> usize {
    let crate::Endpoint::Node(node) = endpoint else {
        unreachable!("validated flat endpoint")
    };
    node.0 as usize
}

fn valid_rank_box(rect: Rect, top: f64, bottom: f64) -> bool {
    let middle = rect.y + rect.height * 0.5;
    rect.x.is_finite()
        && rect.x + rect.width > rect.x
        && rect.y >= top
        && rect.y + rect.height <= bottom
        && rect.y < middle
        && middle < rect.y + rect.height
}

struct SimpleDrawing {
    nodes: Vec<Rect>,
    edges: Vec<EdgeGeometry<Range<usize>>>,
    points: Vec<RoutePoint>,
}

impl SimpleDrawing {
    fn new(
        nodes: Vec<Rect>,
        edges: usize,
        points_per_edge: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let count = edges
            .checked_mul(points_per_edge)
            .ok_or(crate::WorkError::ArithmeticOverflow)?;
        work.charge(edges)?;
        work.charge(count)?;
        Ok(Self {
            nodes,
            edges: reserved(edges)?,
            points: reserved(count)?,
        })
    }

    fn push(
        &mut self,
        points: &[RoutePoint],
        corridor_clearance: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        work.visit(points.len())?;
        let start = self.points.len();
        self.points.extend_from_slice(points);
        self.edges.push(EdgeGeometry {
            points: start..self.points.len(),
            ports: (Side::Bottom, Side::Top),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance,
            reversed_for_ranking: false,
        });
        Ok(())
    }

    fn finish(
        mut self,
        graph: &Graph,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<ArenaLayoutGeometry>> {
        let to_physical = |x, y: f64| match graph.direction {
            Direction::Down => (x, y),
            Direction::Up => (x, -y),
            Direction::Right => (y, x),
            Direction::Left => (-y, x),
        };
        let swap = matches!(graph.direction, Direction::Right | Direction::Left);
        let mut bounds = Bounds::of(self.nodes[0]);
        for &rect in &self.nodes {
            work.visit(1)?;
            bounds = bounds.union(Bounds::of(rect));
        }
        let origin = to_physical(bounds.x[0], bounds.y[0]);
        let far = to_physical(bounds.x[1], bounds.y[1]);
        let origin = (origin.0.min(far.0), origin.1.min(far.1));
        let translate = |x, y| {
            let (x, y) = to_physical(x, y);
            (x - origin.0, y - origin.1)
        };
        let (width, height) = (bounds.x[1] - bounds.x[0], bounds.y[1] - bounds.y[0]);
        if !width.is_finite() || !height.is_finite() {
            return Ok(None);
        }
        for rect in &mut self.nodes {
            work.visit(1)?;
            let near = translate(rect.x, rect.y);
            let far = translate(rect.x + rect.width, rect.y + rect.height);
            (rect.x, rect.y) = (near.0.min(far.0), near.1.min(far.1));
            if swap {
                std::mem::swap(&mut rect.width, &mut rect.height);
            }
            if rect.x + rect.width <= rect.x || rect.y + rect.height <= rect.y {
                return Ok(None);
            }
        }
        for (edge, spec) in self.edges.iter_mut().zip(&graph.edges) {
            let points = &mut self.points[edge.points.clone()];
            work.visit(points.len())?;
            for point in points.iter_mut() {
                (point.x, point.y) = translate(point.x, point.y);
                if swap {
                    point.axis = match point.axis {
                        Axis::Vertical => Axis::Horizontal,
                        Axis::Horizontal => Axis::Vertical,
                    };
                }
            }
            edge.ports = (
                physical_side(graph.direction, Side::Bottom),
                physical_side(graph.direction, Side::Top),
            );
            pack::snap_points_to_faces(
                points,
                edge.ports,
                self.nodes[endpoint(spec.source)],
                self.nodes[endpoint(spec.target)],
            )?;
        }
        Ok(Some(ArenaLayoutGeometry::new(
            LayoutGeometry {
                nodes: self.nodes,
                edges: self.edges,
                direction: graph.direction,
                bounds: if swap {
                    Size {
                        width: height,
                        height: width,
                    }
                } else {
                    Size { width, height }
                },
                ..LayoutGeometry::default()
            },
            self.points,
        )))
    }
}

mod star;
use star::star;

#[cfg(test)]
mod tests;
