//! Trace painted compound routes before counting crossing edge pairs.

use crate::geom::{CrossingSegment, count_crossing_pairs, push_crossing_segment};
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Endpoint, Graph, KnotKind, LayoutError, LayoutOutput, Point, RoutePoint, RoutingStyle,
    WorkError, sweep_handle_fraction,
};

const FAN: f64 = 24.0;
const IN_LINE: f64 = 0.5;
const CURVE_PIECES: usize = 3;
const CORNER_PIECES: usize = 2;
const TURN_HANDLE: f64 = 0.62;
const MAX_CORNER_ARM: f64 = 24.0;
const MAX_CORNER_ASPECT: f64 = 3.0;

fn pt(k: RoutePoint) -> Point {
    Point { x: k.x, y: k.y }
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    Point {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
    }
}

fn cubic(c: [Point; 4], t: f64) -> Point {
    let (u, t2) = (1.0 - t, t * t);
    let u2 = u * u;
    let [a, b, d, e] = c;
    Point {
        x: u2 * u * a.x + 3.0 * u2 * t * b.x + 3.0 * u * t2 * d.x + t2 * t * e.x,
        y: u2 * u * a.y + 3.0 * u2 * t * b.y + 3.0 * u * t2 * d.y + t2 * t * e.y,
    }
}

fn is_turn(k: &[RoutePoint], i: usize) -> bool {
    i > 0 && i + 1 < k.len() && {
        let (a, b, c) = (k[i - 1], k[i], k[i + 1]);
        (a.x == b.x && b.y == c.y) || (a.y == b.y && b.x == c.x)
    }
}

fn sample_cubic(
    segs: &mut Vec<CrossingSegment>,
    owner: u32,
    ctrl: [Point; 4],
    pieces: usize,
) -> LayoutResult<()> {
    let mut prev = ctrl[0];
    for step in 1..=pieces {
        let next = cubic(ctrl, step as f64 / pieces as f64);
        push_crossing_segment(segs, owner, prev, next)?;
        prev = next;
    }
    Ok(())
}

fn trace_section(
    owner: u32,
    route: &[RoutePoint],
    style: RoutingStyle,
    knots: &mut Vec<RoutePoint>,
    segs: &mut Vec<CrossingSegment>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    knots.clear();
    for &knot in route {
        work.visit(1)?;
        if !knot.x.is_finite() || !knot.y.is_finite() {
            return Err(WorkError::ArithmeticOverflow.into());
        }
        if let Some(last) = knots.last_mut()
            && pt(*last) == pt(knot)
        {
            if matches!(knot.kind, KnotKind::GapBoundary | KnotKind::SmoothSweep) {
                last.kind = knot.kind;
            }
            continue;
        }
        if let [.., a, b] = knots.as_slice()
            && b.kind == KnotKind::Free
            && ((a.x == b.x && b.x == knot.x && (a.y.min(knot.y)..=a.y.max(knot.y)).contains(&b.y))
                || (a.y == b.y
                    && b.y == knot.y
                    && (a.x.min(knot.x)..=a.x.max(knot.x)).contains(&b.x)))
        {
            knots.pop();
        }
        push(knots, knot)?;
    }
    let Some(&first) = knots.first() else {
        return Ok(());
    };
    let mut at = pt(first);
    for i in 1..knots.len() {
        work.visit(1)?;
        let (knot, to) = (knots[i], pt(knots[i]));
        if style == RoutingStyle::Curved && is_turn(knots, i) {
            let (before, after) = (pt(knots[i - 1]), pt(knots[i + 1]));
            let (inc, out) = (
                (to.x - before.x).hypot(to.y - before.y),
                (after.x - to.x).hypot(after.y - to.y),
            );
            let b_raw = if is_turn(knots, i - 1) {
                inc * 0.5
            } else {
                inc
            };
            let a_raw = if is_turn(knots, i + 1) {
                out * 0.5
            } else {
                out
            };
            let mut cap = b_raw.min(a_raw) * MAX_CORNER_ASPECT;
            if knots[i - 1].kind != KnotKind::GapBoundary
                && knots[i + 1].kind != KnotKind::GapBoundary
            {
                cap = cap.min(MAX_CORNER_ARM);
            }
            let start = if inc > 0.0 {
                lerp(to, before, b_raw.min(cap) / inc)
            } else {
                to
            };
            let end = if out > 0.0 {
                lerp(to, after, a_raw.min(cap) / out)
            } else {
                to
            };
            push_crossing_segment(segs, owner, at, start)?;
            sample_cubic(
                segs,
                owner,
                [
                    start,
                    lerp(start, to, TURN_HANDLE),
                    lerp(end, to, TURN_HANDLE),
                    end,
                ],
                CORNER_PIECES,
            )?;
            at = end;
        } else if at.x == to.x || at.y == to.y || style == RoutingStyle::Polyline {
            push_crossing_segment(segs, owner, at, to)?;
            at = to;
        } else if style == RoutingStyle::Orthogonal {
            let (m0, m1) = match knot.axis {
                Axis::Vertical => {
                    let y = at.y.midpoint(to.y);
                    (Point { y, ..at }, Point { y, ..to })
                }
                Axis::Horizontal => {
                    let x = at.x.midpoint(to.x);
                    (Point { x, ..at }, Point { x, ..to })
                }
            };
            push_crossing_segment(segs, owner, at, m0)?;
            push_crossing_segment(segs, owner, m0, m1)?;
            push_crossing_segment(segs, owner, m1, to)?;
            at = to;
        } else {
            let (dx, dy) = (to.x - at.x, to.y - at.y);
            if !dx.is_finite() || !dy.is_finite() {
                return Err(WorkError::ArithmeticOverflow.into());
            }
            let (along, across) = if knot.axis == Axis::Vertical {
                (dy, dx)
            } else {
                (dx, dy)
            };
            let ease = sweep_handle_fraction(across, along);
            let (c1, c2) = if knot.axis == Axis::Vertical {
                (
                    Point {
                        y: at.y + dy * ease,
                        ..at
                    },
                    Point {
                        y: to.y - dy * ease,
                        ..to
                    },
                )
            } else {
                (
                    Point {
                        x: at.x + dx * ease,
                        ..at
                    },
                    Point {
                        x: to.x - dx * ease,
                        ..to
                    },
                )
            };
            sample_cubic(segs, owner, [at, c1, c2, to], CURVE_PIECES)?;
            at = to;
        }
    }
    Ok(())
}

fn on_run([a, b]: [Point; 2], at: Point) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((at.x - a.x) * dx + (at.y - a.y) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (at.x - (a.x + t * dx)).hypot(at.y - (a.y + t * dy)) < IN_LINE
}

fn shared_fan(
    at: Point,
    op: usize,
    oq: usize,
    ends: &[[Endpoint; 2]],
    runs: &[[Option<[Point; 2]>; 2]],
    out: &LayoutOutput,
) -> bool {
    for (pe, ep) in ends[op].into_iter().enumerate() {
        for (qe, eq) in ends[oq].into_iter().enumerate() {
            if ep != eq {
                continue;
            }
            let r = match ep {
                Endpoint::Node(id) => out.nodes[id.0 as usize],
                Endpoint::Group(id) => out.groups[id.0 as usize].rect,
            };
            let near = r.x - at.x < FAN
                && at.x - (r.x + r.width) < FAN
                && r.y - at.y < FAN
                && at.y - (r.y + r.height) < FAN;
            if near
                || matches!((runs[op][pe], runs[oq][qe]), (Some(rp), Some(rq))
                    if on_run(rp, at) && on_run(rq, at) && (on_run(rp, rq[qe]) || on_run(rq, rp[pe])))
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
fn crossings(
    graph: &Graph,
    out: &LayoutOutput,
    style: RoutingStyle,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    count_crossings(graph, out, style, u64::MAX, work)
}

pub(crate) fn count_crossings(
    graph: &Graph,
    out: &LayoutOutput,
    style: RoutingStyle,
    limit: u64,
    work: &mut Work<'_>,
) -> LayoutResult<u64> {
    work.check()?;
    if out.edges.len() != graph.edges.len() {
        return Err(LayoutError::InvalidInput("mismatched compound edge count"));
    }
    if limit == 0 || out.edges.len() < 2 {
        return Ok(0);
    }
    u32::try_from(out.edges.len()).map_err(|_| WorkError::ArithmeticOverflow)?;
    let (mut knots, mut segs, mut stitches) = (
        Vec::new(),
        Vec::new(),
        out.border_stitches.iter().peekable(),
    );
    work.charge(out.edges.len())?;
    let mut runs = filled(out.edges.len(), [None; 2])?;
    for (ei, edge) in out.edges.iter().enumerate() {
        work.visit(1)?;
        let first_segment = segs.len();
        let (owner, mut begin) = (ei as u32, 0);
        while let Some(&stitch) = stitches.next_if(|s| s.edge.0 as usize == ei) {
            let section = edge
                .points
                .get(begin..=stitch.point as usize)
                .ok_or(LayoutError::InvalidInput("invalid compound border stitch"))?;
            trace_section(owner, section, style, &mut knots, &mut segs, work)?;
            begin = stitch.point as usize;
        }
        trace_section(
            owner,
            &edge.points[begin..],
            style,
            &mut knots,
            &mut segs,
            work,
        )?;
        let trace = &segs[first_segment..];
        runs[ei] =
            [trace.first(), trace.last()].map(|segment| segment.map(CrossingSegment::endpoints));
    }
    if stitches.next().is_some() {
        return Err(LayoutError::InvalidInput(
            "unordered compound border stitches",
        ));
    }
    if segs.len() < 2 {
        return Ok(0);
    }
    work.charge(graph.edges.len())?;
    let mut ends = reserved(graph.edges.len())?;
    ends.extend(graph.edges.iter().map(|e| [e.source, e.target]));
    for r in &out.truncated_routes {
        work.visit(1)?;
        ends[r.edge.0 as usize] = [r.source, r.target];
    }
    count_crossing_pairs(
        &segs,
        out.edges.len(),
        limit,
        |p, q, at| !shared_fan(at, p as usize, q as usize, &ends, &runs, out),
        work,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BorderStitch, Direction, EdgeGeometry, EdgeId, EdgeSpec, GroupGeometry, GroupId, GroupSpec,
        NodeId, NodeSpec, NoopWorkControl, Rect, Side, Size, TruncatedRoute,
    };

    fn geometry(points: Vec<RoutePoint>) -> EdgeGeometry {
        EdgeGeometry {
            points,
            ports: (Side::Bottom, Side::Top),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 0.0,
            reversed_for_ranking: false,
        }
    }

    fn route(points: &[(f64, f64)], axis: Axis) -> EdgeGeometry {
        geometry(
            points
                .iter()
                .map(|&(x, y)| RoutePoint::new(x, y, axis))
                .collect(),
        )
    }

    fn drawing(edges: Vec<EdgeGeometry>) -> (Graph, LayoutOutput) {
        let mut graph = Graph::default();
        for index in 0..edges.len() as u32 {
            let (source, target) = (NodeId(2 * index), NodeId(2 * index + 1));
            graph.nodes.push(NodeSpec::new(Size::default(), source.0));
            graph.nodes.push(NodeSpec::new(Size::default(), target.0));
            graph
                .edges
                .push(EdgeSpec::new(source.into(), target.into()));
        }
        let output = LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: vec![Rect::default(); graph.nodes.len()],
                edges,
                ..Default::default()
            },
            ..Default::default()
        };
        (graph, output)
    }

    fn count(graph: &Graph, out: &LayoutOutput, style: RoutingStyle) -> u64 {
        crossings(graph, out, style, &mut Work::new(&mut NoopWorkControl)).unwrap()
    }

    #[test]
    fn subdividing_a_shared_endpoint_run_preserves_compound_crossings() {
        let (mut graph, mut out) = drawing(vec![
            route(&[(0.0, 0.0), (100.0, 100.0)], Axis::Horizontal),
            route(&[(0.0, 0.25), (200.0, 199.25)], Axis::Horizontal),
        ]);
        let source = graph.edges[0].source;
        graph.edges[1].source = source;
        assert_eq!(count(&graph, &out, RoutingStyle::Polyline), 0);
        out.edges[0]
            .points
            .insert(1, RoutePoint::new(10.0, 10.0, Axis::Horizontal));
        assert_eq!(count(&graph, &out, RoutingStyle::Polyline), 0);
        graph.edges[1].source = NodeId(2).into();
        assert_eq!(count(&graph, &out, RoutingStyle::Polyline), 1);
    }

    #[test]
    fn counts_near_collinear_crossings_with_rounded_zero_determinants() {
        let scale = 2.0_f64.powi(28);
        let (graph, out) = drawing(vec![
            route(&[(0.0, 0.0), (scale, scale - 1.0)], Axis::Horizontal),
            route(&[(scale - 1.0, scale - 2.0), (1.0, 1.0)], Axis::Horizontal),
        ]);
        assert_eq!(count(&graph, &out, RoutingStyle::Polyline), 1);
    }

    #[test]
    fn offset_legs_distinguish_all_three_styles() {
        let styles = [
            RoutingStyle::Curved,
            RoutingStyle::Orthogonal,
            RoutingStyle::Polyline,
        ];
        for axis in [Axis::Vertical, Axis::Horizontal] {
            let oriented = |points: &[(f64, f64)]| {
                let mut edge = route(points, axis);
                if axis == Axis::Horizontal {
                    for knot in &mut edge.points {
                        std::mem::swap(&mut knot.x, &mut knot.y);
                    }
                }
                edge
            };
            let handle = 100. * sweep_handle_fraction(100., 100.);
            let sample = cubic(
                [
                    Point { x: 0., y: 0. },
                    Point { x: 0., y: handle },
                    Point {
                        x: 100.,
                        y: 100. - handle,
                    },
                    Point { x: 100., y: 100. },
                ],
                1. / 3.,
            );
            for (probe, expected) in [
                (
                    [(sample.x - 2., sample.y), (sample.x + 2., sample.y)],
                    [1, 0, 0],
                ),
                ([(98., 75.), (102., 75.)], [0, 1, 0]),
                ([(18., 20.), (22., 20.)], [0, 0, 1]),
                ([(6., 20.), (10., 20.)], [0, 0, 0]),
            ] {
                let mut sweep = oriented(&[(0., 0.), (100., 100.)]);
                sweep.points[0].axis = if axis == Axis::Vertical {
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                };
                let (graph, out) = drawing(vec![sweep, oriented(&probe)]);
                assert_eq!(styles.map(|style| count(&graph, &out, style)), expected);
            }
        }
    }

    #[test]
    fn curved_route_keeps_painted_border_stitch() {
        let (mut graph, mut out) = drawing(vec![
            route(&[(0., 0.), (0., 100.), (100., 100.)], Axis::Vertical),
            route(&[(-1., 92.), (1., 92.)], Axis::Horizontal),
        ]);
        graph.groups.push(GroupSpec::new(0));
        out.groups.push(GroupGeometry {
            effective_padding: Default::default(),
            parent: None,
            rect: Rect {
                x: -50.,
                y: 0.,
                width: 100.,
                height: 100.,
            },
            title_center: None,
            title_struck: false,
            effective_direction: Direction::Down,
        });
        assert_eq!(count(&graph, &out, RoutingStyle::Curved), 0);
        out.border_stitches.push(BorderStitch {
            edge: EdgeId(0),
            point: 1,
            group: GroupId(0),
            side: Side::Bottom,
        });
        assert_eq!(count(&graph, &out, RoutingStyle::Curved), 1);
    }

    #[test]
    fn counts_distinct_pairs_and_transverse_knots_but_excludes_touches() {
        let line = || route(&[(0., 0.), (100., 0.)], Axis::Horizontal);
        for (other, expected) in [
            (vec![(10., -20.), (30., 10.), (50., -20.), (70., 10.)], 1),
            (vec![(25., -10.), (50., 0.), (70., 30.)], 1),
            (vec![(25., 10.), (50., 0.), (75., 15.)], 0),
            (vec![(25., 10.), (50., 0.)], 0),
            (vec![(0., 0.), (100., 0.)], 0),
            (vec![(25., 10.), (40., 0.), (60., 0.), (80., -10.)], 0),
        ] {
            let (graph, out) = drawing(vec![line(), route(&other, Axis::Vertical)]);
            assert_eq!(
                count(&graph, &out, RoutingStyle::Polyline),
                expected,
                "{other:?}"
            );
        }
        for (other, expected) in [
            ([(30., 0.), (40., 40.), (60., 80.)], 1),
            ([(30., 80.), (40., 40.), (50., 80.)], 0),
        ] {
            let (graph, out) = drawing(vec![
                route(&[(0., 40.), (40., 40.), (80., 65.)], Axis::Vertical),
                route(&other, Axis::Vertical),
            ]);
            assert_eq!(count(&graph, &out, RoutingStyle::Polyline), expected);
        }
    }

    #[test]
    fn fan_uses_drawn_node_or_group_box_and_allows_distant_incident_crossings() {
        let rect = Rect {
            x: 100.,
            y: 50.,
            width: 80.,
            height: 40.,
        };
        let group = GroupGeometry {
            effective_padding: Default::default(),
            parent: None,
            rect,
            title_center: None,
            title_struck: false,
            effective_direction: Direction::Down,
        };
        for gap in [23.75, 24., 25.] {
            let (mut graph, mut out) = drawing(vec![
                route(&[(128., 90.), (128., 180.)], Axis::Vertical),
                route(&[(122., 90.), (134., 90. + 2. * gap)], Axis::Vertical),
            ]);
            out.nodes[0] = rect;
            graph.groups.push(GroupSpec::new(0));
            out.groups.push(group.clone());
            assert_eq!(count(&graph, &out, RoutingStyle::Polyline), 1);
            graph.edges[1].source = NodeId(0).into();
            let expected = u64::from(gap >= FAN);
            assert_eq!(count(&graph, &out, RoutingStyle::Polyline), expected);
            out.truncated_routes = vec![
                TruncatedRoute {
                    edge: EdgeId(0),
                    source: GroupId(0).into(),
                    target: NodeId(1).into(),
                },
                TruncatedRoute {
                    edge: EdgeId(1),
                    source: GroupId(0).into(),
                    target: NodeId(3).into(),
                },
            ];
            graph.edges[0] = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
            graph.edges[1] = EdgeSpec::new(NodeId(2).into(), NodeId(3).into());
            assert_eq!(count(&graph, &out, RoutingStyle::Polyline), expected);
        }
    }

    #[test]
    fn limit_short_circuits_and_nonfinite_routes_are_rejected() {
        let mut edges = Vec::new();
        for i in 0..8 {
            edges.push(route(
                &[(0., i as f64 * 10.), (100., i as f64 * 10.)],
                Axis::Horizontal,
            ));
            edges.push(route(
                &[(i as f64 * 10. + 5., -10.), (i as f64 * 10. + 5., 90.)],
                Axis::Vertical,
            ));
        }
        let (graph, mut out) = drawing(edges);
        let limited = count_crossings(
            &graph,
            &out,
            RoutingStyle::Polyline,
            3,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        assert_eq!(limited, 3);
        out.edges[0].points[0].x = f64::NAN;
        assert!(matches!(
            crossings(
                &graph,
                &out,
                RoutingStyle::Polyline,
                &mut Work::new(&mut NoopWorkControl)
            ),
            Err(LayoutError::Work(WorkError::ArithmeticOverflow))
        ));
    }

    #[test]
    fn crossing_index_meters_sparse_geometry_and_queries() {
        use crate::WorkControl;

        struct Meter {
            units: u64,
            limit: Option<u64>,
        }
        impl WorkControl for Meter {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.units = self.units.saturating_add(units);
                if self.limit.is_some_and(|cap| self.units > cap) {
                    Err(WorkError::Interrupted)
                } else {
                    Ok(())
                }
            }
        }

        // Many short horizontal segments share a scene with tall but disjoint vertical segments.
        let mut edges = Vec::new();
        for i in 0..64 {
            let y = i as f64 * 10.0;
            edges.push(route(&[(0.0, y), (2.0, y)], Axis::Horizontal));
        }
        for i in 0..16 {
            let x = 100.0 + i as f64 * 10.0;
            edges.push(route(&[(x, 0.0), (x, 630.0)], Axis::Vertical));
        }
        let (graph, out) = drawing(edges);
        let mut full = Meter {
            units: 0,
            limit: None,
        };
        let mut work = Work::new(&mut full);
        assert_eq!(
            crossings(&graph, &out, RoutingStyle::Polyline, &mut work).unwrap(),
            0
        );
        work.finish().unwrap();
        assert!(full.units > 0);
        let mut capped = Meter {
            units: 0,
            limit: Some(full.units / 2),
        };
        let mut work = Work::new(&mut capped);
        assert_eq!(
            crossings(&graph, &out, RoutingStyle::Polyline, &mut work),
            Err(LayoutError::Work(WorkError::Interrupted))
        );
    }
}
