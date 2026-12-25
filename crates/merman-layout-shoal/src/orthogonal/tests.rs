use super::*;
use crate::{
    Direction, MarkerMetrics, NodeSpec, NoopWorkControl, WorkControl, WorkError,
    layout_with_control,
};

fn knots(points: &[(f64, f64)]) -> Vec<RoutePoint> {
    points
        .iter()
        .map(|&(x, y)| RoutePoint::new(x, y, Axis::Vertical))
        .collect()
}

fn edge(points: &[(f64, f64)], ports: (Side, Side)) -> EdgeGeometry {
    EdgeGeometry {
        points: knots(points),
        ports,
        label_center: None,
        start_label_center: None,
        end_label_center: None,
        shared_bus: false,
        corridor_clearance: 0.0,
        reversed_for_ranking: false,
    }
}

fn spec(source: u32, target: u32) -> EdgeSpec {
    let mut spec = EdgeSpec::new(
        Endpoint::Node(crate::NodeId(source)),
        Endpoint::Node(crate::NodeId(target)),
    );
    spec.start_marker = MarkerMetrics {
        width: 8.0,
        length: 10.0,
    };
    spec.end_marker = spec.start_marker;
    spec
}

fn route_intersections(
    a: &[RoutePoint],
    b: &[RoutePoint],
    work: &mut Work<'_>,
) -> LayoutResult<(u64, usize)> {
    let (_, projection_a) = Projection::new(a, work)?;
    let (_, projection_b) = Projection::new(b, work)?;
    intersections(
        RouteView {
            points: a,
            projection: &projection_a,
        },
        RouteView {
            points: b,
            projection: &projection_b,
        },
        work,
    )
}

#[test]
fn crossings_count_edge_pairs_and_overlaps_count_every_coincident_leg_pair() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let main = knots(&[(0., 0.), (10., 0.), (10., 8.), (0., 8.)]);
    for (peer, expected) in [
        (
            knots(&[(3., -2.), (3., 10.), (6., 10.), (6., 8.), (1., 8.)]),
            (1, 1),
        ),
        (knots(&[(10., 0.), (10., -5.)]), (0, 0)),
        (knots(&[(0., -2.), (10., 4.)]), (1, 0)),
    ] {
        assert_eq!(
            route_intersections(&main, &peer, &mut work).unwrap(),
            expected
        );
        assert_eq!(
            route_intersections(&peer, &main, &mut work).unwrap(),
            expected
        );
    }
    let repeated = knots(&[(0., 0.), (5., 0.), (5., -0.), (0., 0.)]);
    let coincident = knots(&[(1., 0.), (4., 0.), (1., 0.)]);
    assert_eq!(
        route_intersections(&repeated, &coincident, &mut work).unwrap(),
        (0, 4)
    );

    let tiny = f64::MIN_POSITIVE;
    let horizontal = knots(&[(-tiny, 0.), (tiny, 0.)]);
    let vertical = knots(&[(0., -tiny), (0., tiny)]);
    assert_eq!(
        route_intersections(&horizontal, &vertical, &mut work).unwrap(),
        (1, 0)
    );
    let horizontal = knots(&[(-tiny, 0.), (0., 0.), (0., -0.), (tiny, 0.)]);
    let vertical = knots(&[(0., -tiny), (0., 0.), (0., tiny)]);
    assert_eq!(
        route_intersections(&horizontal, &vertical, &mut work).unwrap(),
        (1, 0)
    );
}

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
}

#[test]
fn disjoint_routes_charge_for_projection_and_edge_bounds() {
    for (edge_count, legs) in [(32, 8), (MAX_ROUTES, 32)] {
        let drawing = LayoutOutput {
            geometry: crate::LayoutGeometry {
                edges: (0..edge_count)
                    .map(|i| {
                        let points: Vec<_> = (0..=legs)
                            .map(|p| ((i * 100 + p / 2) as f64, p.div_ceil(2) as f64))
                            .collect();
                        edge(&points, (Side::Bottom, Side::Top))
                    })
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut meter = Meter::default();
        let routes = {
            let mut work = Work::new(&mut meter);
            let routes = Routes::new(&drawing.edges, &mut work).unwrap();
            work.finish().unwrap();
            routes
        };
        let build_units = meter.0;
        {
            let mut work = Work::new(&mut meter);
            for i in 0..edge_count {
                let score = routes
                    .quality(i, routes.edge_bounds[i], routes.view(i), &mut work)
                    .unwrap();
                assert_eq!((score.crossings, score.overlaps), (0, 0));
                assert_eq!((score.bends, score.length), (legs - 1, legs as f64));
            }
            work.finish().unwrap();
        }
        let query_units = meter.0 - build_units;
        assert!(build_units >= (edge_count * legs) as u64, "{build_units}");
        assert!(query_units >= edge_count as u64, "{query_units}");
        // BVH-indexed quality queries stay O(E log E) across all edges rather than O(E^2).
        assert!(
            query_units <= edge_count as u64 * 32,
            "query_units={query_units} for edge_count={edge_count}"
        );
    }
}

#[test]
fn routes_dirty_tracking_and_bvh_rebuild_find_expanded_crossings() {
    let n = 40;
    let edges: Vec<_> = (0..n)
        .map(|i| {
            let x = i as f64 * 10.0;
            edge(&[(x, 0.0), (x, 20.0)], (Side::Bottom, Side::Top))
        })
        .collect();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut routes = Routes::new(&edges, &mut work).unwrap();
    // Expand 35 edges beyond their initial bounds to cross the dirty rebuild threshold (32).
    for i in 0..35 {
        let x = i as f64 * 10.0;
        let expanded = knots(&[(x, 0.0), (x, 10.0), (x + 15.0, 10.0), (x + 15.0, 20.0)]);
        routes
            .replace(i, Candidate::new(expanded, &mut work).unwrap(), &mut work)
            .unwrap();
    }
    assert!(routes.dirty.len() < 32);
    // Edge 35 (vertical at x=350) is crossed by edge 34's expanded horizontal leg [340..355] at y=10.
    let score = routes
        .quality(35, routes.edge_bounds[35], routes.view(35), &mut work)
        .unwrap();
    assert_eq!((score.crossings, score.overlaps), (1, 0));
}

#[test]
fn quality_sees_new_envelopes_and_legs_after_each_replacement() {
    let edges = [
        edge(&[(4., 1.), (4., 9.)], (Side::Bottom, Side::Top)),
        edge(
            &[(1., 0.), (1., 10.), (2., 10.), (2., 0.)],
            (Side::Bottom, Side::Bottom),
        ),
    ];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut routes = Routes::new(&edges, &mut work).unwrap();
    for (replacement, expected) in [
        (&edges[1].points[..], (0, 0)),
        (
            &knots(&[(1., 0.), (1., 5.), (6., 5.), (6., 8.), (2., 8.), (2., 0.)]),
            (1, 0),
        ),
        (
            &knots(&[(1., 0.), (1., 2.), (4., 2.), (4., 7.), (2., 7.), (2., 0.)]),
            (0, 1),
        ),
        (&edges[1].points[..], (0, 0)),
    ] {
        routes
            .replace(
                1,
                Candidate::new(replacement.to_vec(), &mut work).unwrap(),
                &mut work,
            )
            .unwrap();
        let score = routes
            .quality(0, routes.edge_bounds[0], routes.view(0), &mut work)
            .unwrap();
        assert_eq!((score.crossings, score.overlaps), expected);
    }
}

#[test]
fn dense_leg_comparisons_poll_cancellation() {
    struct CancelAfterFirstCharge(bool);

    impl WorkControl for CancelAfterFirstCharge {
        fn check(&mut self) -> Result<(), WorkError> {
            if self.0 {
                Err(WorkError::Interrupted)
            } else {
                Ok(())
            }
        }

        fn charge(&mut self, _units: u64) -> Result<(), WorkError> {
            self.check()?;
            self.0 = true;
            Ok(())
        }
    }

    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let main = Candidate::new(knots(&[(0., 0.), (10., 0.), (0., 0.)]), &mut work).unwrap();
    let peers = (0..=2048)
        .map(|i| RoutePoint::new(1. + (i % 2) as f64, 0., Axis::Horizontal))
        .collect();
    let peers = Candidate::new(peers, &mut work).unwrap();
    let mut cancel = CancelAfterFirstCharge(false);
    assert_eq!(
        intersections(main.view(), peers.view(), &mut Work::new(&mut cancel)),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
}

#[test]
fn parallel_legs_separate_in_approach_order_without_moving_their_contacts() {
    let graph = Graph {
        edges: vec![spec(0, 1), spec(2, 3)],
        ..Graph::default()
    };
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            bounds: Size {
                width: 100.0,
                height: 100.0,
            },
            edges: vec![
                edge(
                    &[(30., 20.), (30., 50.), (70., 50.), (70., 20.)],
                    (Side::Bottom, Side::Bottom),
                ),
                edge(
                    &[(20., 80.), (20., 50.), (80., 50.), (80., 80.)],
                    (Side::Top, Side::Top),
                ),
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let bounds = root_bounds(&drawing);
    let markers = obstacles(&graph, &drawing, &mut work).unwrap();
    let router = OrthoRouter::new(&markers, 4.0, 256, &mut work).unwrap();
    let mut routes = Routes::new(&drawing.edges, &mut work).unwrap();
    channels::Scene {
        router: &router,
        graph: &graph,
        drawing: &drawing,
        bounds,
        spacing: 4.0,
        pinned_knots: &[],
        respect_groups: false,
    }
    .nudge(&[0, 1], &mut routes, &mut work)
    .unwrap();
    let [Some(a), Some(b)] = routes.changes.as_slice() else {
        panic!("expected both legs to move")
    };
    assert_eq!([a[1].y, b[1].y], [48.0, 52.0]);
    assert_eq!(route_intersections(a, b, &mut work).unwrap(), (0, 0));
    for (points, original) in [a, b].into_iter().zip(drawing.geometry.edges) {
        assert_eq!(points.first(), original.points.first());
        assert_eq!(points.last(), original.points.last());
        assert!((points[0].y - points[1].y).abs() >= 10.0);
        assert!((points[3].y - points[2].y).abs() >= 10.0);
    }
}

#[test]
fn route_rewrite_respects_measured_runways_and_ink_bounds() {
    let mut spec = spec(0, 1);
    spec.set_marker_runways([26., 27.]);
    spec.shaft_width = 14.;
    let geom = edge(
        &[
            (0., 10.),
            (18., 10.),
            (18., 60.),
            (82., 60.),
            (82., 90.),
            (100., 90.),
        ],
        (Side::Right, Side::Left),
    );
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = OrthoRouter::new(&[], 4., 256, &mut work).unwrap();
    assert!(
        propose(&mut router, &spec, &geom, None, 4., &mut work)
            .unwrap()
            .is_none()
    );

    let graph = Graph {
        edges: vec![spec],
        ..Graph::default()
    };
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            edges: vec![geom],
            ..Default::default()
        },
        ..Default::default()
    };
    let walls = obstacles(&graph, &drawing, &mut work).unwrap();
    assert_eq!(
        walls[0],
        Rect {
            x: 0.,
            y: 3.,
            width: 26.,
            height: 14.
        }
    );
    assert_eq!(
        walls[1],
        Rect {
            x: 73.,
            y: 83.,
            width: 27.,
            height: 14.
        }
    );
}

#[test]
fn channel_shift_keeps_measured_terminal_runways() {
    let mut graph = Graph {
        edges: vec![spec(0, 1), spec(2, 3)],
        ..Graph::default()
    };
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            bounds: Size {
                width: 100.,
                height: 100.,
            },
            edges: vec![
                edge(
                    &[(30., 20.), (30., 50.), (70., 50.), (70., 20.)],
                    (Side::Bottom, Side::Bottom),
                ),
                edge(
                    &[(20., 80.), (20., 50.), (80., 50.), (80., 80.)],
                    (Side::Top, Side::Top),
                ),
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let router = OrthoRouter::new(&[], 4., 256, &mut work).unwrap();
    let changes = |graph: &Graph, work: &mut Work<'_>| {
        let mut routes = Routes::new(&drawing.edges, work).unwrap();
        channels::Scene {
            router: &router,
            graph,
            drawing: &drawing,
            bounds: root_bounds(&drawing),
            spacing: 4.,
            pinned_knots: &[],
            respect_groups: false,
        }
        .nudge(&[0, 1], &mut routes, work)
        .unwrap();
        routes.changes
    };
    assert!(changes(&graph, &mut work).iter().all(Option::is_some));
    for spec in &mut graph.edges {
        spec.set_marker_runways([30., 30.]);
    }
    assert!(changes(&graph, &mut work).iter().all(Option::is_none));
}

#[test]
fn channel_shift_rejects_a_new_crossing_outside_the_old_route_bounds() {
    let mut graph = Graph {
        edges: vec![spec(0, 1), spec(2, 3)],
        ..Graph::default()
    };
    let mut drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            bounds: Size {
                width: 100.,
                height: 100.,
            },
            edges: vec![
                edge(
                    &[(30., 20.), (30., 50.), (70., 50.), (70., 20.)],
                    (Side::Bottom, Side::Bottom),
                ),
                edge(
                    &[(20., 20.), (20., 50.), (80., 50.), (80., 20.)],
                    (Side::Bottom, Side::Bottom),
                ),
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let router = OrthoRouter::new(&[], 4., 256, &mut work).unwrap();
    let shift = |graph: &Graph, drawing: &LayoutOutput, work: &mut Work<'_>| {
        let mut routes = Routes::new(&drawing.edges, work).unwrap();
        channels::Scene {
            router: &router,
            graph,
            drawing,
            bounds: root_bounds(drawing),
            spacing: 4.,
            pinned_knots: &[],
            respect_groups: false,
        }
        .nudge(&[0, 1], &mut routes, work)
        .unwrap();
        routes.changes
    };
    let changes = shift(&graph, &drawing, &mut work);
    assert_eq!(changes[1].as_ref().unwrap()[1].y, 52.);

    graph.edges.push(spec(4, 5));
    drawing
        .edges
        .push(edge(&[(50., 51.), (50., 56.)], (Side::Bottom, Side::Top)));
    assert!(
        shift(&graph, &drawing, &mut work)
            .iter()
            .all(Option::is_none)
    );
}

#[test]
fn a_clearer_route_keeps_the_box_faces_and_rejects_an_obstacle_through_its_shortcut() {
    let mut graph = Graph {
        nodes: (0..3)
            .map(|i| {
                NodeSpec::new(
                    Size {
                        width: 16.,
                        height: 12.,
                    },
                    i,
                )
            })
            .collect(),
        edges: vec![spec(0, 1)],
        ..Graph::default()
    };
    graph.edges[0].set_marker_runways([11., 11.]);
    let nodes = [
        Rect {
            x: 40.,
            y: 0.,
            width: 20.,
            height: 20.,
        },
        Rect {
            x: 40.,
            y: 80.,
            width: 20.,
            height: 20.,
        },
        Rect {
            x: 43.,
            y: 40.,
            width: 14.,
            height: 20.,
        },
    ];
    let points = [
        (50., 20.),
        (50., 34.),
        (25., 34.),
        (25., 67.),
        (50., 67.),
        (50., 80.),
    ];
    let mut options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    options.spacing.edge = 4.;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    work.charge(10_000).unwrap();
    for blocked in [false, true] {
        let drawing = LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: nodes[..2 + usize::from(blocked)].to_vec(),
                bounds: Size {
                    width: 100.,
                    height: 100.,
                },
                edges: vec![edge(&points, (Side::Bottom, Side::Top))],
                ..Default::default()
            },
            ..Default::default()
        };
        let mut solved = Solved::flat(drawing);
        refine(&graph, &mut solved, &options, &mut work, None).unwrap();
        let points = &solved.output.edges[0].points;
        assert_eq!(point(points[0]), Point { x: 50., y: 20. });
        assert_eq!(point(*points.last().unwrap()), Point { x: 50., y: 80. });
        assert_eq!(points.iter().all(|p| p.x == 50.), !blocked);
        if blocked {
            for pair in points.windows(2) {
                let leg = OrthoSegment::between(pair[0], pair[1]).unwrap();
                if leg.axis == Axis::Vertical && leg.min < 60. && leg.max > 40. {
                    assert!(leg.fixed <= 41. || leg.fixed >= 59.);
                }
            }
        }
    }
}

#[cfg(feature = "compound")]
#[test]
fn compound_refinement_compares_with_the_current_route_crossings() {
    let mut graph = Graph {
        nodes: (0..4).map(|i| NodeSpec::new(Size::default(), i)).collect(),
        groups: vec![crate::GroupSpec::new(0)],
        edges: vec![spec(0, 1), spec(2, 3)],
        ..Graph::default()
    };
    graph.edges[0].set_marker_runways([11., 11.]);
    let mut crossing = edge(&[(10., 50.), (90., 50.)], (Side::Right, Side::Left));
    crossing.shared_bus = true;
    let mut solved = Solved {
        output: LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: [(40., 0.), (40., 80.), (0., 49.), (90., 49.)]
                    .map(|(x, y)| Rect {
                        x,
                        y,
                        width: 10.,
                        height: 20.,
                    })
                    .to_vec(),
                groups: vec![crate::GroupGeometry {
                    effective_padding: Default::default(),
                    rect: Rect {
                        x: 96.,
                        y: 0.,
                        width: 4.,
                        height: 4.,
                    },
                    title_center: None,
                    title_struck: false,
                    parent: None,
                    effective_direction: Direction::Down,
                }],
                bounds: Size {
                    width: 100.,
                    height: 100.,
                },
                edges: vec![
                    edge(
                        &[
                            (45., 20.),
                            (45., 34.),
                            (25., 34.),
                            (25., 67.),
                            (45., 67.),
                            (45., 80.),
                        ],
                        (Side::Bottom, Side::Top),
                    ),
                    crossing,
                ],
                ..Default::default()
            },
            ..Default::default()
        },
        exact_crossings: false,
    };
    let mut options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    options.spacing.edge = 4.;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    work.charge(10_000).unwrap();
    refine(&graph, &mut solved, &options, &mut work, None).unwrap();
    assert_eq!(solved.output.stats.routed_crossings, 1);
    assert!(solved.output.edges[0].points.iter().all(|p| p.x == 45.));
}

#[test]
fn optional_work_rejection_keeps_the_complete_layered_drawing() {
    struct RequiredOnly(u64);
    impl WorkControl for RequiredOnly {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.0 += units;
            Ok(())
        }
        fn try_charge_optional(&mut self, _: u64, _: u64) -> Result<bool, WorkError> {
            Ok(false)
        }
    }
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..4)
            .map(|i| {
                NodeSpec::new(
                    Size {
                        width: 40.,
                        height: 30.,
                    },
                    i,
                )
            })
            .collect(),
        edges: vec![spec(0, 1), spec(0, 2), spec(1, 3), spec(2, 3)],
        ..Graph::default()
    };
    let mut options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    let solve = |options: &Options| {
        let mut control = RequiredOnly(0);
        let drawing =
            layout_with_control(&graph, options, &mut Default::default(), &mut control).unwrap();
        (drawing, control.0)
    };
    let refined = options;
    options.caps.max_ortho_grid_nodes = 0;
    assert_eq!(solve(&refined), solve(&options));
}

#[test]
fn channel_nudge_separates_cross_group_and_labeled_interior_legs_while_pinning_stitches_and_labels()
{
    let mut e0 = spec(0, 1);
    e0.label = Some(Size {
        width: 12.0,
        height: 8.0,
    });
    let graph = Graph {
        edges: vec![e0, spec(2, 3)],
        ..Graph::default()
    };
    let mut g0 = edge(
        &[
            (10., 10.),
            (10., 50.),
            (60., 50.),
            (60., 90.),
            (90., 90.),
            (90., 110.),
        ],
        (Side::Bottom, Side::Top),
    );
    // Label sits on the second horizontal leg (y=90), leaving the first horizontal leg (y=50) free.
    g0.label_center = Some(Point { x: 75., y: 90. });
    let g1 = edge(
        &[
            (20., 10.),
            (20., 50.),
            (70., 50.),
            (70., 90.),
            (80., 90.),
            (80., 110.),
        ],
        (Side::Bottom, Side::Top),
    );
    let drawing = LayoutOutput {
        geometry: crate::LayoutGeometry {
            bounds: Size {
                width: 120.,
                height: 120.,
            },
            edges: vec![g0, g1],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let router = OrthoRouter::new(&[], 4., 256, &mut work).unwrap();

    // Case 1: pin stitch at (edge 0, knot 1) -> the y=50 leg must NOT move.
    let mut routes = Routes::new(&drawing.edges, &mut work).unwrap();
    channels::Scene {
        router: &router,
        graph: &graph,
        drawing: &drawing,
        bounds: root_bounds(&drawing),
        spacing: 4.,
        pinned_knots: &[(0, 1)],
        respect_groups: false,
    }
    .nudge(&[0, 1], &mut routes, &mut work)
    .unwrap();
    assert!(routes.changes.iter().all(Option::is_none));

    // Case 2: pin stitch at (edge 0, knot 3) only -> y=50 separates cleanly while label leg y=90 stays pinned.
    let mut routes = Routes::new(&drawing.edges, &mut work).unwrap();
    channels::Scene {
        router: &router,
        graph: &graph,
        drawing: &drawing,
        bounds: root_bounds(&drawing),
        spacing: 4.,
        pinned_knots: &[(0, 3)],
        respect_groups: false,
    }
    .nudge(&[0, 1], &mut routes, &mut work)
    .unwrap();
    let [Some(a), Some(b)] = routes.changes.as_slice() else {
        panic!("expected free interior leg y=50 to separate");
    };
    assert_ne!(a[1].y, b[1].y);
    assert_eq!(a[3].y, 90.0);
    assert_eq!(a[4].y, 90.0);
}
