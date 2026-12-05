use super::*;
use crate::{EdgeSpec, GroupSpec, LayoutScratch, MarkerMetrics, NodeId, NodeSpec, NoopWorkControl};

#[derive(Clone, Copy, Debug)]
enum Shape {
    Chain,
    FanIn,
    FanOut,
}

fn input(shape: Shape, count: u32, direction: Direction) -> Graph {
    Graph {
        direction,
        nodes: (0..count)
            .map(|id| {
                NodeSpec::new(
                    Size {
                        width: 40.0,
                        height: 30.0,
                    },
                    id,
                )
            })
            .collect(),
        edges: (1..count)
            .map(|id| {
                let (source, target) = match shape {
                    Shape::Chain => (id - 1, id),
                    Shape::FanIn => (id, 0),
                    Shape::FanOut => (0, id),
                };
                let mut edge = EdgeSpec::new(NodeId(source).into(), NodeId(target).into());
                edge.end_marker = MarkerMetrics {
                    length: 11.0,
                    width: 10.0,
                };
                edge
            })
            .collect(),
        ..Graph::default()
    }
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

fn equivalent(graph: &Graph, fast: &LayoutGeometry, general: &LayoutGeometry) {
    close(fast.bounds.width, general.bounds.width);
    close(fast.bounds.height, general.bounds.height);
    assert_eq!(fast.nodes, general.nodes);
    assert_eq!(fast.node_ranks, general.node_ranks);
    assert_eq!(fast.edges.len(), graph.edges.len());
    assert_eq!(fast.edges.len(), general.edges.len());
    assert_eq!(fast.border_stitches, general.border_stitches);
    assert_eq!(fast.truncated_routes, general.truncated_routes);
    for (i, (actual, expected)) in fast.edges.iter().zip(&general.edges).enumerate() {
        assert_eq!(actual.ports, expected.ports);
        close(actual.corridor_clearance, expected.corridor_clearance);
        assert_eq!(actual.points.len(), expected.points.len(), "edge {i}");
        let spec = &graph.edges[i];
        let [source, target] = [endpoint(spec.source), endpoint(spec.target)];
        for (a, b) in actual.points.iter().zip(&expected.points) {
            assert_eq!((a.axis, a.kind), (b.axis, b.kind));
            close(a.x, b.x);
            close(a.y, b.y);
        }
        for (p, side, id) in [
            (actual.points.first().unwrap(), actual.ports.0, source),
            (actual.points.last().unwrap(), actual.ports.1, target),
        ] {
            let rect = fast.nodes[id];
            let (x, y) = (rect.x + rect.width, rect.y + rect.height);
            match side {
                Side::Bottom | Side::Top => {
                    close(p.y, if side == Side::Bottom { y } else { rect.y });
                    assert!((rect.x..=x).contains(&p.x));
                }
                Side::Left | Side::Right => {
                    close(p.x, if side == Side::Right { x } else { rect.x });
                    assert!((rect.y..=y).contains(&p.y));
                }
            }
        }
        let first = actual.points[0];
        let last = *actual.points.last().unwrap();
        let length_along_flow = match graph.direction {
            Direction::Down | Direction::Up => (last.y - first.y).abs(),
            Direction::Right | Direction::Left => (last.x - first.x).abs(),
        };
        assert!(length_along_flow >= spec.start_marker.length + spec.end_marker.length);
        for (node, &rect) in fast.nodes.iter().enumerate() {
            if node != source && node != target {
                let obstacle = Bounds::of(rect);
                for pair in actual.points.windows(2) {
                    // Every knot pair's control hull remains inside this rectangle.
                    let envelope = Bounds::between(
                        super::super::route_scene::point(pair[0]),
                        super::super::route_scene::point(pair[1]),
                    );
                    assert!(!envelope.overlaps(obstacle), "edge {i} reaches node {node}");
                }
            }
        }
    }
    for (i, &a) in fast.nodes.iter().enumerate() {
        for &b in &fast.nodes[i + 1..] {
            assert!(!Bounds::of(a).overlaps(Bounds::of(b)));
        }
    }
}

#[test]
fn forced_chain_and_star_match_general_routes() {
    let options = Options::default();
    for direction in [
        Direction::Down,
        Direction::Up,
        Direction::Right,
        Direction::Left,
    ] {
        for (shape, counts) in [
            (Shape::Chain, [2, 10, 500]),
            (Shape::FanIn, [2, 12, 500]),
            (Shape::FanOut, [2, 12, 500]),
        ] {
            for count in counts {
                let graph = input(shape, count, direction);
                let mut control = NoopWorkControl;
                let mut work = Work::new(&mut control);
                let crate::LayoutSolution::Simple(fast) = run(
                    &graph,
                    &options,
                    &mut Expanded::default(),
                    LayoutDetail::Geometry,
                    &mut work,
                )
                .unwrap() else {
                    panic!("unexpected fallback for {shape:?} {count} {direction:?}")
                };
                let mut scratch = LayoutScratch::default();
                let general = super::super::run_with_detail(
                    &graph,
                    &options,
                    scratch.frame().expanded,
                    LayoutDetail::Geometry,
                    &mut work,
                )
                .unwrap();
                equivalent(
                    &graph,
                    &fast.into_owned(&mut work).unwrap(),
                    &general.geometry,
                );
            }
        }
    }
}

#[test]
fn rounding_sensitive_geometry_uses_the_general_solver() {
    for (shape, direction, pitch, rank) in [
        (Shape::Chain, Direction::Up, 0.2, 1.0),
        (Shape::FanIn, Direction::Down, 0.8, 4.0),
    ] {
        let mut graph = input(shape, 500, direction);
        let mut options = Options::default();
        options.spacing.node += pitch;
        options.spacing.rank += rank / 7.0;
        for (i, node) in graph.nodes.iter_mut().enumerate() {
            node.size.width += ((i * (rank as usize + 1)) % 15) as f64 * 0.2;
        }
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        assert!(matches!(
            run(
                &graph,
                &options,
                &mut Expanded::default(),
                LayoutDetail::Geometry,
                &mut work,
            )
            .unwrap(),
            crate::LayoutSolution::General(_)
        ));
    }
}

#[test]
fn unsupported_inputs_take_the_general_path() {
    let options = Options::default();
    let mut graph = input(Shape::FanOut, 12, Direction::Down);
    let general = |graph: &Graph, options: &Options| {
        let mut control = NoopWorkControl;
        let expected = crate::layout_geometry_with_control(
            graph,
            options,
            &mut LayoutScratch::default(),
            &mut control,
        )
        .unwrap();
        let actual = crate::layout_geometry_arena_with_control(
            graph,
            options,
            &mut LayoutScratch::default(),
            &mut control,
        )
        .unwrap();
        assert_eq!(
            actual.into_owned(&mut Work::new(&mut control)).unwrap(),
            expected
        );
    };
    graph.edges[0].label = Some(Size {
        width: 15.0,
        height: 12.0,
    });
    general(&graph, &options);
    graph.edges[0].label = None;
    graph.edges.push(graph.edges[0]);
    assert!(!may_run(&graph, &options));
    general(&graph, &options);
    graph.edges.pop();
    graph.groups.push(GroupSpec::new(0));
    assert!(!may_run(&graph, &options));
    #[cfg(feature = "compound")]
    general(&graph, &options);
    graph.groups.clear();
    let fit_width = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions::new(500.0)),
        ..options
    };
    assert!(!may_run(&graph, &fit_width));
    #[cfg(feature = "adaptive")]
    general(&graph, &fit_width);
}

#[test]
fn validation_precedes_admission_and_admission_is_metered() {
    #[derive(Default)]
    struct Meter {
        used: u64,
        limit: Option<u64>,
        interrupted: bool,
    }

    impl crate::WorkControl for Meter {
        fn check(&mut self) -> Result<(), crate::WorkError> {
            if self.interrupted {
                Err(crate::WorkError::Interrupted)
            } else {
                Ok(())
            }
        }

        fn charge(&mut self, units: u64) -> Result<(), crate::WorkError> {
            self.check()?;
            let total = self.used + units;
            if self.limit.is_some_and(|limit| total > limit) {
                return Err(crate::WorkError::Interrupted);
            }
            self.used = total;
            Ok(())
        }
    }

    let graph = input(Shape::Chain, 500, Direction::Down);
    let solve = |graph: &Graph, meter: &mut Meter| {
        crate::layout_geometry_arena_with_control(
            graph,
            &Options::default(),
            &mut LayoutScratch::default(),
            meter,
        )
    };
    let mut meter = Meter::default();
    solve(&graph, &mut meter).unwrap();
    let used = meter.used;
    let mut capped = Meter {
        limit: Some(used - 1),
        ..Default::default()
    };
    assert_eq!(
        solve(&graph, &mut capped),
        Err(crate::WorkError::Interrupted.into())
    );
    let mut invalid = graph;
    invalid.edges.last_mut().unwrap().target = NodeId(999).into();
    let mut meter = Meter::default();
    assert_eq!(
        solve(&invalid, &mut meter),
        Err(crate::LayoutError::InvalidInput(
            "edge endpoint is outside its input array"
        ))
    );
    assert_eq!(
        meter.used,
        (invalid.nodes.len() + invalid.edges.len() + 1) as u64
    );
    meter.interrupted = true;
    assert_eq!(
        solve(&invalid, &mut meter),
        Err(crate::WorkError::Interrupted.into())
    );
}
