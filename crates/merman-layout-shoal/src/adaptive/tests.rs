use super::candidates::{has_multi_component_group, tighten_groups};
use super::evaluate::CandidatePool;
use super::turn::turn_down;
use super::*;
use crate::compound::{self, CandidateWidth, Topology};
use crate::{Axis, Direction, Endpoint, GroupId, PackingPolicy, PortSideHint};
use crate::{ComponentPacking, FitWidthOptions, Insets, LayoutError, WidthPolicy};
use crate::{
    EdgeSpec, GroupSpec, NodeId, NodeSpec, RoutingStyle, Side, Size, WorkControl, WorkError,
};
use crate::{LayoutOutput, copy_graph, painted_width};

#[test]
fn width_turn_uses_host_not_the_margin_reduced_content_budget() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..4)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 140.0,
                        height: 36.0,
                    },
                    seq,
                )
            })
            .collect(),
        edges: (0..3)
            .map(|seq| EdgeSpec::new(NodeId(seq).into(), NodeId(seq + 1).into()))
            .collect(),
        ..Graph::default()
    };
    let layout = |host_width: f64| {
        let content_budget = host_width - 40.0;
        let options = Options {
            width_policy: WidthPolicy::FitWidth(
                FitWidthOptions::new(content_budget)
                    .with_host_width(host_width)
                    .with_turn_breakpoint(640.0),
            ),
            ..Options::default()
        };
        crate::layout(&graph, &options).unwrap()
    };
    let wide_host = layout(650.0);
    assert_eq!(wide_host.direction, Direction::Right);
    assert!(wide_host.bounds.width > 610.0);
    let narrow_host = layout(630.0);
    assert_eq!(narrow_host.direction, Direction::Down);
    assert!(narrow_host.bounds.width < 590.0);
}

#[test]
fn fit_width_preserves_natural_packing_when_it_already_fits() {
    let graph = Graph {
        direction: Direction::Down,
        nodes: (0..6)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 80.0,
                        height: 50.0,
                    },
                    seq,
                )
            })
            .collect(),
        ..Graph::default()
    };
    let natural = crate::layout(&graph, &Options::default()).unwrap();
    let options = Options {
        width_policy: WidthPolicy::FitWidth(
            FitWidthOptions::new(480.0)
                .with_host_width(500.0)
                .with_turn_breakpoint(640.0),
        ),
        ..Options::default()
    };
    let fitted = crate::layout(&graph, &options).unwrap();
    assert_eq!(fitted.nodes, natural.nodes);
    assert_eq!(fitted.bounds, natural.bounds);
}

#[test]
fn fit_width_repacking_counts_projected_group_connections() {
    let size = Size {
        width: 80.0,
        height: 50.0,
    };
    let mut graph = Graph {
        groups: (0..3).map(GroupSpec::new).collect(),
        nodes: (0..2).map(|seq| NodeSpec::new(size, seq)).collect(),
        edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
        ..Graph::default()
    };
    graph.groups[1].parent = Some(GroupId(0));
    graph.groups[2].parent = Some(GroupId(0));
    graph.nodes[0].parent = Some(GroupId(1));
    graph.nodes[1].parent = Some(GroupId(2));
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    assert!(!has_multi_component_group(&graph, &mut work).unwrap());
    graph.edges.clear();
    assert!(has_multi_component_group(&graph, &mut work).unwrap());
    graph.lane_order.push(GroupId(0));
    assert!(!has_multi_component_group(&graph, &mut work).unwrap());
}

#[test]
fn fit_width_does_not_treat_invalid_input_as_a_rejected_candidate() {
    let trial = WidthTrial {
        options: Options::default(),
        turned: false,
        tight_groups: false,
        fold_at: None,
    };
    let mut pool = CandidatePool::default();
    for error in [
        LayoutError::InvalidInput("port offset outside face"),
        LayoutError::Precision("route exceeds coordinate precision"),
    ] {
        assert_eq!(pool.offer(Err(error), trial), Err(error));
    }
    assert_eq!(
        pool.offer(Err(LayoutError::Unroutable("blocked")), trial),
        Ok(false)
    );
}

#[test]
fn fit_width_keeps_a_valid_fixed_group_port_when_tight_padding_cannot_hold_it() {
    let mut group = GroupSpec::new(0);
    group.padding.left = 100.0;
    group.padding.right = 100.0;
    let mut node = NodeSpec::new(
        Size {
            width: 40.0,
            height: 40.0,
        },
        0,
    );
    node.parent = Some(GroupId(0));
    let mut edge = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
    edge.source_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 100.0,
    };
    let mut graph = Graph {
        groups: vec![group],
        nodes: vec![node],
        edges: vec![edge],
        ..Graph::default()
    };
    let natural_options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Options::default()
    };
    let natural = crate::layout(&graph, &natural_options).unwrap();
    let fitted_options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: natural.bounds.width - 1.0,
            allow_turn: false,
            turn_breakpoint: 640.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(natural.bounds.width - 1.0)
        }),
        ..natural_options
    };
    let fitted = crate::layout(&graph, &fitted_options).unwrap();
    assert_eq!(fitted.groups[0].rect, natural.groups[0].rect);
    assert_eq!(
        fitted.edges[0].points[0].x - fitted.groups[0].rect.center().x,
        100.0
    );

    graph.groups[0].padding.left *= 0.6;
    graph.groups[0].padding.right *= 0.6;
    assert_eq!(
        crate::layout(&graph, &fitted_options),
        Err(compound::GROUP_PORT_OUTSIDE_FACE)
    );
}

#[test]
fn compound_width_trial_admits_copy_before_staging_and_keeps_natural_input() {
    struct DenyCopies;
    impl WorkControl for DenyCopies {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, _units: u64) -> Result<(), WorkError> {
            Err(WorkError::Interrupted)
        }
    }
    let mut group = GroupSpec::new(0);
    group.padding.left = 50.0;
    let graph = Graph {
        groups: vec![group],
        ..Graph::default()
    };
    let trial = WidthTrial {
        options: Options::default(),
        turned: false,
        tight_groups: true,
        fold_at: None,
    };
    let mut inputs = TrialInputs::new(&graph, trial.options.component_packing());
    let mut meter = DenyCopies;
    let mut work = Work::new(&mut meter);
    assert_eq!(
        inputs.tighten(trial, &mut work),
        Err(WorkError::Interrupted.into())
    );
    assert!(inputs.compact[0].is_none());
    inputs
        .tighten(trial, &mut Work::new(&mut crate::NoopWorkControl))
        .unwrap();
    assert_eq!(inputs.graph(trial).groups[0].padding.left, 30.0);
    assert_eq!(inputs.original_axis(false).groups[0].padding.left, 50.0);
}

#[test]
fn turning_is_atomic_on_invalid_ports_and_late_work_failure() {
    #[derive(Default)]
    struct Meter {
        checks: usize,
        fail_at: Option<(usize, WorkError)>,
    }
    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            self.checks += 1;
            match self.fail_at {
                Some((at, error)) if at == self.checks => Err(error),
                _ => Ok(()),
            }
        }
        fn charge(&mut self, _: u64) -> Result<(), WorkError> {
            Ok(())
        }
    }

    let make_node = |seq| {
        NodeSpec::new(
            Size {
                width: 100.0,
                height: 40.0,
            },
            seq,
        )
    };
    let mut edge = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
    edge.source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 10.0,
    };
    let original = Graph {
        direction: Direction::Right,
        nodes: vec![make_node(0), make_node(1)],
        edges: vec![edge; 2],
        ..Graph::default()
    };
    let original_options = Options::default();
    let mut invalid = original.clone();
    invalid.edges[1].target_port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: 25.0,
    };
    let invalid_before = invalid.clone();
    let mut options = original_options;
    assert_eq!(
        crate::turn_graph_to_direction(
            &mut invalid,
            &mut options,
            Direction::Down,
            &mut Meter::default()
        ),
        Err(LayoutError::InvalidInput("port offset outside face")),
    );
    assert_eq!(invalid, invalid_before);
    assert_eq!(options, original_options);

    let (mut expected, mut expected_options) = (original.clone(), original_options);
    let mut reference = Meter::default();
    crate::turn_graph_to_direction(
        &mut expected,
        &mut expected_options,
        Direction::Down,
        &mut reference,
    )
    .unwrap();
    for (at, error) in [
        (1, WorkError::Interrupted),
        (reference.checks, WorkError::Interrupted),
        (reference.checks, WorkError::ArithmeticOverflow),
    ] {
        let (mut graph, mut options) = (original.clone(), original_options);
        let mut meter = Meter {
            checks: 0,
            fail_at: Some((at, error)),
        };
        assert_eq!(
            crate::turn_graph_to_direction(&mut graph, &mut options, Direction::Down, &mut meter),
            Err(error.into())
        );
        assert_eq!(graph, original);
        assert_eq!(options, original_options);
        crate::turn_graph_to_direction(
            &mut graph,
            &mut options,
            Direction::Down,
            &mut Meter::default(),
        )
        .unwrap();
        assert_eq!(graph, expected);
        assert_eq!(options, expected_options);
    }
}

#[test]
fn an_early_turn_keeps_normal_node_spacing_when_the_new_axis_fits() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..5)
            .map(|id| {
                NodeSpec::new(
                    Size {
                        width: 100.0,
                        height: 40.0,
                    },
                    id,
                )
            })
            .collect(),
        edges: [(0, 1), (1, 2), (2, 3), (1, 4)]
            .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
            .into(),
        ..Default::default()
    };
    let mut options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 350.0,
            allow_turn: true,
            turn_breakpoint: 500.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(350.0)
        }),
        ..Default::default()
    };
    options.spacing.node = 64.0;
    let trial = candidates(
        &mut TrialInputs::new(&graph, options.component_packing()),
        &options,
        &mut Expanded::default(),
        &mut Work::new(&mut crate::NoopWorkControl),
    )
    .unwrap();
    assert!(trial.trial.turned);
    assert!(
        trial
            .drawing
            .actual_width()
            .is_some_and(|w| w.get() <= 350.0)
    );
    assert_eq!(trial.trial.options.spacing.node, 64.0);
}

#[test]
fn a_width_turn_keeps_owned_node_and_rank_gaps() {
    let size = Size {
        width: 100.0,
        height: 40.0,
    };
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..4).map(|id| NodeSpec::new(size, id)).collect(),
        edges: [(0, 1), (1, 2), (1, 3)]
            .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
            .into(),
        ..Default::default()
    };
    let mut options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            preserve_node_spacing: true,
            preserve_rank_spacing: true,
            max_width: 240.0,
            allow_turn: true,
            turn_breakpoint: 300.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(240.0)
        }),
        ..Default::default()
    };
    options.spacing.node = 64.0;
    options.spacing.rank = 82.0;
    let output = crate::layout(&graph, &options).unwrap();
    assert_eq!(output.direction, Direction::Down);
    let [a, b, c, d] = output.nodes.as_slice() else {
        panic!("expected four node occurrences");
    };
    assert!(output.bounds.width >= 264.0);
    assert!((b.y - (a.y + a.height) - 82.0).abs() < 1e-6);
    assert!(((c.x - d.x).abs() - c.width - 64.0).abs() < 1e-6);

    let WidthPolicy::FitWidth(fit) = &mut options.width_policy else {
        unreachable!()
    };
    fit.preserve_node_spacing = false;
    let compact = crate::layout(&graph, &options).unwrap();
    assert!(compact.bounds.width <= 240.0);
}

#[test]
fn a_tight_width_candidate_keeps_owned_group_padding() {
    let mut leaf = NodeSpec::new(
        Size {
            width: 100.0,
            height: 40.0,
        },
        0,
    );
    leaf.parent = Some(GroupId(0));
    let mut group = GroupSpec::new(1);
    group.padding = Insets {
        left: 50.0,
        right: 50.0,
        ..Default::default()
    };
    let graph = Graph {
        nodes: vec![leaf],
        groups: vec![group],
        ..Default::default()
    };
    let mut options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            preserve_group_padding: true,
            max_width: 170.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(170.0)
        }),
        ..Default::default()
    };
    let output = crate::layout(&graph, &options).unwrap();
    assert_eq!(output.bounds.width, 200.0);
    assert_eq!(output.groups[0].effective_padding, group.padding);
    assert_eq!(output.nodes[0].x - output.groups[0].rect.x, 50.0);

    let WidthPolicy::FitWidth(fit) = &mut options.width_policy else {
        unreachable!()
    };
    fit.preserve_group_padding = false;
    let compact = crate::layout(&graph, &options).unwrap();
    assert_eq!(compact.bounds.width, 160.0);
    assert_eq!(compact.groups[0].effective_padding.left, 30.0);
    assert_eq!(compact.groups[0].effective_padding.right, 30.0);
}

#[test]
fn turned_editor_reference_scores_crossings_and_painted_width() {
    use crate::{LayoutDetail, OrderHint, RoutePoint};

    let mut graph = Graph {
        direction: Direction::Right,
        nodes: (0..4)
            .map(|id| {
                NodeSpec::new(
                    Size {
                        width: 60.0,
                        height: 30.0,
                    },
                    id,
                )
            })
            .collect(),
        edges: [(0, 2), (1, 3), (0, 3)]
            .map(|(from, to)| EdgeSpec::new(NodeId(from).into(), NodeId(to).into()))
            .into(),
        fit_width_node_outsets: vec![[0.0, 90.0]; 4],
        ..Graph::default()
    };
    for (id, node) in graph.nodes.iter_mut().enumerate() {
        node.order_hint_direction = Some(Direction::Down);
        node.order_hint = Some(OrderHint {
            rank: i32::from(id >= 2),
            cross_key: (id % 2) as f64 * 100.0,
        });
    }
    graph.edges[0].source_port = PortSideHint::Side(Side::Right);
    let options = Options {
        routing: RoutingStyle::Polyline,
        width_policy: WidthPolicy::FitWidth(
            FitWidthOptions::new(200.0).with_turn_breakpoint(300.0),
        ),
        ..Options::default()
    };
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut expanded = Expanded::default();
    let (current, trial, effective) = run(&graph, &options, &mut expanded, &mut work).unwrap();
    assert!(trial.turned);
    assert_eq!(current.output.direction, Direction::Down);
    assert_eq!(
        effective.edges[0].source_port,
        PortSideHint::Side(Side::Bottom)
    );

    let mut stateless = effective.clone().into_owned();
    for node in &mut stateless.nodes {
        node.order_hint = None;
    }
    let expected = crate::solve(
        &stateless,
        &trial.options,
        &mut expanded,
        LayoutDetail::Full,
        &mut work,
    )
    .unwrap()
    .output;
    assert_eq!(expected.stats.routed_crossings, 0);
    let painted = painted_width(&effective, &expected, &mut work).unwrap();
    assert!(painted > expected.bounds.width);

    // Exercise the comparison with a fixed routed crossing in the hinted drawing.
    let mut current = current;
    let point = |x, y| RoutePoint::new(x, y, Axis::Vertical);
    current.output.edges[0].points = vec![point(0.0, 0.0), point(60.0, 60.0)];
    current.output.edges[1].points = vec![point(60.0, 0.0), point(0.0, 60.0)];
    current.output.edges[2].points = vec![point(0.0, 70.0), point(60.0, 70.0)];
    current.output.stats.topological_crossings = 0;
    current.exact_crossings = false;
    let mut compare = |width, mut current: Solved| {
        let mut trial = trial;
        let WidthPolicy::FitWidth(fit) = &mut trial.options.width_policy else {
            unreachable!()
        };
        fit.max_width = width;
        // Keep the replay's placement settings, including its selected packing width.
        work.charge(20_000).unwrap();
        let reference = editor_reference(
            &effective,
            &trial.options,
            Some(trial),
            &mut current,
            &mut expanded,
            &mut work,
        )
        .unwrap();
        assert!(current.exact_crossings);
        assert_eq!(current.output.stats.routed_crossings, 1);
        reference
    };
    // Reduce the current painted extent so the replay's ink can require extra space.
    for node in &mut current.output.nodes {
        node.x = 0.0;
    }
    current.output.bounds.width = expected.bounds.width;
    let admitted = Solved::flat_with_crossings(current.output.clone(), false);
    assert_eq!(compare(painted, admitted).unwrap().output, expected);
    assert!(compare(expected.bounds.width, current).is_none());
}

#[test]
fn a_width_turn_transposes_lane_minima_and_resolves_ports_below_the_shell() {
    for (direction, expected, offset) in [
        (Direction::Right, Side::Left, 9.),
        (Direction::Left, Side::Left, -9.),
    ] {
        let mut graph = Graph {
            direction,
            groups: (0..3).map(GroupSpec::new).collect(),
            lane_order: vec![GroupId(0)],
            ..Graph::default()
        };
        graph.groups[0].direction = Some(Direction::Up);
        graph.groups[0].min_size = Size {
            width: 500.,
            height: 60.,
        };
        graph.groups[1].parent = Some(GroupId(0));
        graph.groups[2].parent = Some(GroupId(1));
        graph.groups[2].direction = Some(Direction::Up);
        for owner in 0..3 {
            let mut node = NodeSpec::new(
                Size {
                    width: 56.,
                    height: 40.,
                },
                owner,
            );
            node.parent = Some(GroupId(owner));
            graph.nodes.push(node);
        }
        let pin = PortSideHint::FixedOffset {
            side: Side::Top,
            offset: 9.,
        };
        for (from, to) in [(0, 1), (1, 2)] {
            let mut edge = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
            edge.source_port = pin;
            edge.target_port = pin;
            graph.edges.push(edge);
        }
        turn_down(
            &mut graph,
            &Options::default(),
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        assert_eq!(
            graph.groups[0].min_size,
            Size {
                width: 60.,
                height: 500.
            }
        );
        let transformed = PortSideHint::FixedOffset {
            side: expected,
            offset,
        };
        assert_eq!(graph.edges[0].source_port, transformed);
        assert_eq!(graph.edges[0].target_port, transformed);
        assert_eq!(graph.edges[1].source_port, transformed);
        assert_eq!(graph.edges[1].target_port, pin);
    }
}

#[cfg(feature = "orthogonal-refinement")]
#[test]
fn an_unavailable_optional_refinement_does_not_charge_routing_work() {
    struct NoWork;
    impl WorkControl for NoWork {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, _: u64) -> Result<(), WorkError> {
            panic!("a declined refinement must not charge mandatory work")
        }
    }
    let graph = Graph {
        nodes: vec![NodeSpec::new(Size::default(), 0)],
        ..Graph::default()
    };
    let mut trial = WidthTrial {
        options: Options {
            routing: RoutingStyle::Orthogonal,
            ..Options::default()
        },
        turned: true,
        tight_groups: false,
        fold_at: None,
    };
    for cap in [0, trial.options.caps.max_ortho_grid_nodes] {
        trial.options.caps.max_ortho_grid_nodes = cap;
        let mut drawing = Solved::flat(LayoutOutput::default());
        crate::orthogonal::refine(
            &graph,
            &mut drawing,
            &trial.options,
            &mut Work::new(&mut NoWork),
            None,
        )
        .unwrap();
        assert_eq!(drawing.output, LayoutOutput::default());
    }
}

#[test]
fn a_horizontal_width_trial_remaps_flow_ports_and_matching_subgroups() {
    for (direction, source, target) in [
        (Direction::Right, Side::Right, Side::Left),
        (Direction::Left, Side::Left, Side::Right),
    ] {
        for grouped in [false, true] {
            let mut graph = Graph {
                direction,
                nodes: (0..4)
                    .map(|id| {
                        NodeSpec::new(
                            Size {
                                width: 120.,
                                height: 56.,
                            },
                            id,
                        )
                    })
                    .collect(),
                edges: (0..3)
                    .map(|id| EdgeSpec::new(NodeId(id).into(), NodeId(id + 1).into()))
                    .collect(),
                ..Default::default()
            };
            if grouped {
                let mut group = GroupSpec::new(0);
                group.direction = Some(direction);
                graph.groups.push(group);
                for node in &mut graph.nodes[..2] {
                    node.parent = Some(GroupId(0));
                }
            }
            graph.edges[0].source_port = PortSideHint::FixedOffset {
                side: source,
                offset: 12.,
            };
            graph.edges[0].target_port = PortSideHint::FixedOffset {
                side: target,
                offset: -9.,
            };
            let options = Options {
                width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
                    max_width: 220.,
                    allow_turn: true,
                    turn_breakpoint: 300.,
                    fold_wide_ranks: false,
                    ..crate::FitWidthOptions::new(220.)
                }),
                ..Default::default()
            };
            let drawing = crate::layout(&graph, &options).unwrap();
            assert_eq!(drawing.direction, Direction::Down);
            assert!(drawing.bounds.width <= 220.);
            if grouped {
                assert_eq!(drawing.groups[0].effective_direction, Direction::Down);
                assert!(!drawing.border_stitches.is_empty());
            }
            let route = &drawing.edges[0];
            assert_eq!(route.ports, (Side::Bottom, Side::Top));
            assert_eq!(route.points[0].x, drawing.nodes[0].center().x + 12.);
            assert_eq!(
                route.points.last().unwrap().x,
                drawing.nodes[1].center().x - 9.
            );
        }
    }
}

#[test]
fn a_width_turn_preserves_physical_pins_in_authored_vertical_scopes() {
    let mut graph = Graph {
        direction: Direction::Left,
        groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
        nodes: vec![NodeSpec::new(
            Size {
                width: 40.,
                height: 100.,
            },
            0,
        )],
        ..Default::default()
    };
    graph.groups[0].parent = Some(GroupId(1));
    graph.groups[1].direction = Some(Direction::Down);
    graph.nodes[0].parent = Some(GroupId(0));
    let pin = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 35.,
    };
    let mut edge = EdgeSpec::new(NodeId(0).into(), GroupId(0).into());
    edge.source_port = pin;
    edge.target_port = pin;
    graph.edges.push(edge);
    turn_down(
        &mut graph,
        &Options::default(),
        &mut Work::new(&mut crate::NoopWorkControl),
    )
    .unwrap();
    assert_eq!(graph.direction, Direction::Down);
    assert_eq!(graph.edges[0].source_port, pin);
    assert_eq!(graph.edges[0].target_port, pin);
}

#[test]
fn width_trials_score_child_shapes_on_the_enclosing_flow_within_a_fixed_scope() {
    let mut wrapper = GroupSpec::new(0);
    wrapper.direction = Some(Direction::Right);
    wrapper.width_turn_direction = Some(Direction::Right);
    wrapper.flow_relative_children_follow_parent = true;
    let mut bar = NodeSpec::new(
        Size {
            width: 10.0,
            height: 300.0,
        },
        0,
    );
    bar.parent = Some(GroupId(0));
    bar.flow_relative_axis = Some(Axis::Horizontal);
    let mut note = NodeSpec::new(
        Size {
            width: 52.0,
            height: 36.0,
        },
        1,
    );
    note.parent = bar.parent;
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![bar, note],
        groups: vec![wrapper],
        edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
        ..Default::default()
    };
    let options = |allow_turn| Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 40.0,
            allow_turn,
            turn_breakpoint: 640.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(40.0)
        }),
        ..Default::default()
    };
    let turned_candidate = {
        let mut graph = graph.clone();
        let options = Options::default();
        turn_down(
            &mut graph,
            &options,
            &mut Work::new(&mut crate::NoopWorkControl),
        )
        .unwrap();
        crate::layout(&graph, &options).unwrap()
    };
    assert_eq!(
        turned_candidate.groups[0].effective_direction,
        Direction::Right
    );
    assert_eq!(turned_candidate.nodes[0].width, 300.0);
    assert!(turned_candidate.nodes[0].center().x < turned_candidate.nodes[1].center().x);
    let best = crate::layout(&graph, &options(true)).unwrap();
    let unturned = crate::layout(&graph, &options(false)).unwrap();
    assert_eq!(best.direction, Direction::Right);
    assert_eq!(best.bounds, unturned.bounds);
    assert!(best.bounds.width < turned_candidate.bounds.width);
}

#[test]
fn a_width_turn_maps_perpendicular_face_hints_on_flow_relative_nodes() {
    for (direction, offset) in [(Direction::Right, 12.), (Direction::Left, -12.)] {
        for mode in [None, Some(Direction::Down), Some(direction)] {
            let mut graph = Graph {
                direction,
                nodes: (0..2)
                    .map(|seq| {
                        let mut node = NodeSpec::new(
                            Size {
                                width: 80.,
                                height: 60.,
                            },
                            seq,
                        );
                        node.flow_relative_axis = Some(if mode == Some(Direction::Down) {
                            Axis::Vertical
                        } else {
                            Axis::Horizontal
                        });
                        node
                    })
                    .collect(),
                ..Graph::default()
            };
            if let Some(mode) = mode {
                let mut group = GroupSpec::new(0);
                group.direction = Some(mode);
                graph.groups.push(group);
                graph.nodes[0].parent = Some(GroupId(0));
                graph.nodes[1].parent = Some(GroupId(0));
            }
            let mut edge = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
            edge.source_port = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: 12.,
            };
            edge.target_port = PortSideHint::Side(Side::Bottom);
            graph.edges.push(edge);
            turn_down(
                &mut graph,
                &Options::default(),
                &mut Work::new(&mut crate::NoopWorkControl),
            )
            .unwrap();
            let actual = graph.edges[0];
            let expected = if mode == Some(Direction::Down) {
                (edge.source_port, edge.target_port)
            } else {
                (
                    PortSideHint::FixedOffset {
                        side: Side::Left,
                        offset,
                    },
                    PortSideHint::Side(Side::Right),
                )
            };
            assert_eq!(
                (actual.source_port, actual.target_port),
                expected,
                "{direction:?} {mode:?}"
            );
        }
    }
}

#[test]
fn a_width_turn_uses_the_level_that_routes_each_group_contact() {
    let mut graph = Graph {
        direction: Direction::Left,
        groups: (0..4).map(GroupSpec::new).collect(),
        nodes: (0..3)
            .map(|id| {
                NodeSpec::new(
                    Size {
                        width: 60.,
                        height: 80.,
                    },
                    id,
                )
            })
            .collect(),
        ..Default::default()
    };
    graph.groups[0].direction = Some(Direction::Down);
    graph.groups[1].parent = Some(GroupId(0));
    graph.groups[2].parent = Some(GroupId(1));
    graph.groups[2].direction = Some(Direction::Right);
    graph.groups[3].parent = Some(GroupId(2));
    graph.groups[3].direction = Some(Direction::Up);
    graph.nodes[0].parent = Some(GroupId(1));
    graph.nodes[2].parent = Some(GroupId(2));
    let group = |id| Endpoint::Group(GroupId(id));
    let node = |id| Endpoint::Node(NodeId(id));
    let pin = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 12.,
    };
    let turned = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 12.,
    };
    let cases = [
        (group(0), node(1), [turned, turned]),
        (node(1), group(0), [turned, turned]),
        (group(0), node(0), [pin, pin]),
        (node(0), group(0), [pin, pin]),
        (group(0), group(3), [pin, turned]),
        (group(2), group(1), [pin, pin]),
        (group(2), node(2), [turned, turned]),
        (group(0), group(0), [turned, turned]),
    ];
    graph.edges = cases
        .iter()
        .map(|&(from, to, _)| {
            let mut edge = EdgeSpec::new(from, to);
            edge.source_port = pin;
            edge.target_port = pin;
            edge
        })
        .collect();
    turn_down(
        &mut graph,
        &Options::default(),
        &mut Work::new(&mut crate::NoopWorkControl),
    )
    .unwrap();
    for (edge, (source, target, expected)) in graph.edges.iter().zip(cases) {
        assert_eq!(
            [edge.source_port, edge.target_port],
            expected,
            "{source:?} -> {target:?}",
        );
    }
}

#[test]
fn a_width_turn_preserves_physical_face_spans_in_vertical_levels() {
    let size = Size {
        width: 60.,
        height: 80.,
    };
    let mut graph = Graph {
        direction: Direction::Right,
        groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
        nodes: (0..4).map(|id| NodeSpec::new(size, id)).collect(),
        ..Default::default()
    };
    graph.groups[0].direction = Some(Direction::Up);
    graph.groups[1].parent = Some(GroupId(0));
    graph.nodes[1].parent = Some(GroupId(0));
    graph.nodes[2].parent = Some(GroupId(1));
    graph.nodes[3].parent = Some(GroupId(1));
    for node in &mut graph.nodes {
        node.perpendicular_port_span = Some(20.);
    }
    graph.nodes[3].port_span = Some(45.);
    let options = Options::default();
    turn_down(
        &mut graph,
        &options,
        &mut Work::new(&mut crate::NoopWorkControl),
    )
    .unwrap();
    let spans: Vec<_> = graph
        .nodes
        .iter()
        .map(|node| (node.port_span, node.perpendicular_port_span))
        .collect();
    let full_height = size.height - 2. * options.spacing.corner_clearance;
    assert_eq!(
        spans,
        [
            (Some(20.), Some(full_height)),
            (Some(20.), None),
            (Some(20.), None),
            (Some(20.), Some(45.))
        ]
    );
}

#[test]
fn a_tall_upright_node_does_not_block_a_width_turn_with_its_old_face_offset() {
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: (0..4)
            .map(|id| {
                NodeSpec::new(
                    Size {
                        width: 40.,
                        height: 100.,
                    },
                    id,
                )
            })
            .collect(),
        edges: (0..3)
            .map(|id| EdgeSpec::new(NodeId(id).into(), NodeId(id + 1).into()))
            .collect(),
        ..Default::default()
    };
    graph.edges[0].source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 35.,
    };
    let options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 120.,
            allow_turn: true,
            turn_breakpoint: 200.,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(120.)
        }),
        ..Options::default()
    };
    let drawing = crate::layout(&graph, &options).unwrap();
    assert_eq!(drawing.direction, Direction::Down);
    assert!(drawing.bounds.width <= 120.);
    assert_eq!(drawing.edges[0].ports, (Side::Bottom, Side::Top));
}

#[test]
fn fit_width_never_exceeds_natural_width_when_all_candidates_overflow() {
    // 1. Horizontal flow-relative nodes whose physical width shrinks under align_flow.
    let mut flow_rel = Graph {
        direction: Direction::Right,
        nodes: (0..2)
            .map(|seq| {
                let mut n = NodeSpec::new(
                    Size {
                        width: 320.0,
                        height: 24.0,
                    },
                    seq,
                );
                n.flow_relative_axis = Some(Axis::Vertical);
                n
            })
            .collect(),
        edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
        ..Graph::default()
    };
    let natural_opts = Options::default();
    let nat = crate::layout(&flow_rel, &natural_opts).unwrap();
    let fit_opts = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 40.0,
            allow_turn: true,
            turn_breakpoint: 500.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(40.0)
        }),
        ..natural_opts
    };
    let fitted = crate::layout(&flow_rel, &fit_opts).unwrap();
    assert!(nat.bounds.width > 40.0);
    assert!(
        fitted.bounds.width <= nat.bounds.width + 1e-6,
        "FitWidth widened beyond Natural: fit={} > nat={}",
        fitted.bounds.width,
        nat.bounds.width
    );

    // 2. Compound graph whose inner subgraph has tall disconnected components where
    //    PackingPolicy::FitWidth packs side-by-side wider than AspectTargeted Natural.
    flow_rel.direction = Direction::Down;
    let mut compound = Graph {
        direction: Direction::Down,
        groups: vec![GroupSpec::new(0)],
        nodes: vec![
            {
                let mut n = NodeSpec::new(
                    Size {
                        width: 140.0,
                        height: 360.0,
                    },
                    0,
                );
                n.parent = Some(GroupId(0));
                n
            },
            {
                let mut n = NodeSpec::new(
                    Size {
                        width: 140.0,
                        height: 360.0,
                    },
                    1,
                );
                n.parent = Some(GroupId(0));
                n
            },
            NodeSpec::new(
                Size {
                    width: 240.0,
                    height: 60.0,
                },
                2,
            ),
        ],
        edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(2).into())],
        ..Graph::default()
    };
    compound.groups[0].padding = Insets {
        top: 12.0,
        right: 12.0,
        bottom: 12.0,
        left: 12.0,
    };
    let mut opts = Options {
        packing: PackingPolicy::AspectTargeted { target_ratio: 0.4 },
        ..Options::default()
    };
    let nat_compound = crate::layout(&compound, &opts).unwrap();
    opts.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 360.0,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: false,
        ..crate::FitWidthOptions::new(360.0)
    });
    let fit_compound = crate::layout(&compound, &opts).unwrap();
    assert!(
        fit_compound.bounds.width <= nat_compound.bounds.width.max(360.0) + 1e-6,
        "compound FitWidth widened beyond Natural: fit={} > nat={}",
        fit_compound.bounds.width,
        nat_compound.bounds.width
    );
}

#[test]
fn proof_bound_early_return_still_runs_natural_packing_for_multi_component_groups() {
    // Vertical Curved compound graph with:
    // - Group 0 (Top + Bottom border ports): triggers `WidthProof { bound > max_width }`
    //   under `wrapped`, and shrinks below `max_width` when tightened.
    // - Group 1 (multi-component sibling group without border ports): two disconnected
    //   components that `PackingPolicy::FitWidth` packs side-by-side wider than `max_width`
    //   (yet still narrower than `proof.bound`), hitting the `proof.bound` early-return branch.
    // Retrying with the caller's natural packing stacks Group 1 vertically and strictly beats
    // the widened `compact` layout.
    let mut graph = Graph {
        direction: Direction::Down,
        groups: vec![GroupSpec::new(0), GroupSpec::new(1)],
        nodes: vec![
            {
                let mut n = NodeSpec::new(
                    Size {
                        width: 280.0,
                        height: 40.0,
                    },
                    0,
                );
                n.parent = Some(GroupId(0));
                n
            },
            {
                let mut n = NodeSpec::new(
                    Size {
                        width: 140.0,
                        height: 120.0,
                    },
                    1,
                );
                n.parent = Some(GroupId(1));
                n
            },
            {
                let mut n = NodeSpec::new(
                    Size {
                        width: 140.0,
                        height: 120.0,
                    },
                    2,
                );
                n.parent = Some(GroupId(1));
                n
            },
            NodeSpec::new(
                Size {
                    width: 120.0,
                    height: 40.0,
                },
                3,
            ),
            NodeSpec::new(
                Size {
                    width: 120.0,
                    height: 40.0,
                },
                4,
            ),
        ],
        edges: vec![
            EdgeSpec::new(NodeId(3).into(), NodeId(0).into()),
            EdgeSpec::new(NodeId(0).into(), NodeId(4).into()),
            EdgeSpec::new(NodeId(4).into(), GroupId(1).into()),
        ],
        ..Graph::default()
    };
    graph.groups[0].padding = Insets {
        top: 20.0,
        right: 50.0,
        bottom: 20.0,
        left: 50.0,
    };
    graph.groups[1].padding = Insets {
        top: 12.0,
        right: 20.0,
        bottom: 12.0,
        left: 20.0,
    };
    let max_width = 345.0;
    let base_opts = Options {
        routing: RoutingStyle::Curved,
        packing: PackingPolicy::AspectTargeted { target_ratio: 0.3 },
        ..Options::default()
    };
    let mut wrapped = base_opts;
    wrapped.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: false,
        ..crate::FitWidthOptions::new(max_width)
    });
    wrapped.packing_override = Some(ComponentPacking::FitWidth { max_width });
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut expanded = Expanded::default();
    let topology = Topology::new(&graph, &wrapped, &mut work).unwrap();
    assert!(compound::Prepared::can_prove_width(
        &graph, &wrapped, &topology
    ));
    let proof = compound::Prepared::draw_wide(
        &graph,
        &wrapped,
        &topology,
        &mut expanded,
        Some(max_width),
        &mut work,
    )
    .unwrap()
    .err()
    .expect("wrapped FitWidth packing must trigger WidthProof");
    // Verify compact beats `proof.bound` yet still overflows `max_width` due to Group 1.
    let mut compact_graph = copy_graph(&graph, &mut work).unwrap();
    tighten_groups(&mut compact_graph, &mut work).unwrap();
    let mut tight = wrapped;
    tight.spacing.node *= 0.5;
    tight.spacing.rank *= 0.75;
    let compact_prepared =
        compound::Prepared::draw(&compact_graph, &tight, &topology, &mut expanded, &mut work)
            .unwrap();
    let CandidateWidth::Actual(compact_width) = compact_prepared.width() else {
        panic!("expected completed compound candidate");
    };
    assert!(
        compact_width > max_width && compact_width < proof.bound.next_down(),
        "test must hit the proof.bound early-return branch: max_width={max_width}, compact={compact_width}, bound={}",
        proof.bound
    );

    let mut fit_opts = base_opts;
    fit_opts.width_policy = wrapped.width_policy;
    let fitted = crate::layout(&graph, &fit_opts).unwrap();
    assert!(
        fitted.bounds.width <= max_width + 1e-6,
        "natural packing fallback should fit within max_width: fit={} > max_width={max_width}",
        fitted.bounds.width
    );
    assert!(
        fitted.bounds.width < compact_width - 1.0,
        "natural_packing must strictly beat widened compact layout: fit={} vs compact={compact_width}",
        fitted.bounds.width
    );
}

#[test]
fn turn_graph_to_direction_swaps_down_to_right_lane_padding_and_round_trips() {
    let make_lane_graph = |direction: Direction| {
        let mut lane = GroupSpec::new(0);
        lane.title = Some(Size {
            width: 120.0,
            height: 24.0,
        });
        lane.min_size = Size {
            width: 180.0,
            height: 420.0,
        };
        lane.padding = Insets {
            top: 32.0,
            right: 14.0,
            bottom: 20.0,
            left: 8.0,
        };
        let mut n0 = NodeSpec::new(
            Size {
                width: 90.0,
                height: 40.0,
            },
            0,
        );
        n0.parent = Some(GroupId(0));
        n0.port_span = Some(50.0);
        let mut n1 = NodeSpec::new(
            Size {
                width: 90.0,
                height: 40.0,
            },
            1,
        );
        n1.parent = Some(GroupId(0));
        let mut e = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
        e.source_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset: 6.0,
        };
        e.target_port = PortSideHint::Side(Side::Left);
        Graph {
            direction,
            groups: vec![lane],
            lane_order: vec![GroupId(0)],
            nodes: vec![n0, n1],
            edges: vec![e],
            ..Graph::default()
        }
    };

    // Explicit `Down -> Right` check:
    //   entry:   Top (32)    -> Left (32)
    //   exit:    Bottom (20) -> Right (20)
    //   cross 0: Left (8)    -> Top (8)
    //   cross 1: Right (14)  -> Bottom (14)
    let mut graph = make_lane_graph(Direction::Down);
    let mut options = Options::default();
    assert!(options.group_policy.inherit_crossed_direction);
    crate::turn_graph_to_direction(
        &mut graph,
        &mut options,
        Direction::Right,
        &mut crate::NoopWorkControl,
    )
    .unwrap();
    assert_eq!(graph.direction, Direction::Right);
    assert!(!options.group_policy.inherit_crossed_direction);
    assert_eq!(graph.groups[0].direction, Some(Direction::Right));
    assert_eq!(
        graph.groups[0].padding,
        Insets {
            top: 8.0,
            right: 20.0,
            bottom: 14.0,
            left: 32.0,
        }
    );
    assert_eq!(
        graph.groups[0].title,
        Some(Size {
            width: 24.0,
            height: 120.0,
        })
    );
    assert_eq!(
        graph.groups[0].min_size,
        Size {
            width: 420.0,
            height: 180.0,
        }
    );
    assert_eq!(
        graph.edges[0].source_port,
        PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 6.0,
        }
    );
    assert_eq!(graph.edges[0].target_port, PortSideHint::Side(Side::Top));

    // Round-trip every cross-axis pair back to its original direction.
    for (start, mid) in [
        (Direction::Down, Direction::Right),
        (Direction::Down, Direction::Left),
        (Direction::Up, Direction::Right),
        (Direction::Up, Direction::Left),
        (Direction::Right, Direction::Down),
        (Direction::Left, Direction::Down),
        (Direction::Right, Direction::Up),
        (Direction::Left, Direction::Up),
    ] {
        let mut g = make_lane_graph(start);
        let orig_padding = g.groups[0].padding;
        let orig_title = g.groups[0].title;
        let orig_min = g.groups[0].min_size;
        let orig_ports = (g.edges[0].source_port, g.edges[0].target_port);
        let mut opts = Options::default();
        crate::turn_graph_to_direction(&mut g, &mut opts, mid, &mut crate::NoopWorkControl)
            .unwrap();
        crate::turn_graph_to_direction(&mut g, &mut opts, start, &mut crate::NoopWorkControl)
            .unwrap();
        assert_eq!(g.direction, start, "{start:?} -> {mid:?} -> {start:?}");
        assert_eq!(
            g.groups[0].padding, orig_padding,
            "padding round-trip failed for {start:?} -> {mid:?} -> {start:?}"
        );
        assert_eq!(g.groups[0].title, orig_title);
        assert_eq!(g.groups[0].min_size, orig_min);
        assert_eq!(
            (g.edges[0].source_port, g.edges[0].target_port),
            orig_ports,
            "port round-trip failed for {start:?} -> {mid:?} -> {start:?}"
        );
    }

    // Same-axis turn updates direction without transposing lane padding or disabling inheritance.
    let mut same = make_lane_graph(Direction::Down);
    let orig_pad = same.groups[0].padding;
    let mut same_opts = Options::default();
    crate::turn_graph_to_direction(
        &mut same,
        &mut same_opts,
        Direction::Up,
        &mut crate::NoopWorkControl,
    )
    .unwrap();
    assert_eq!(same.direction, Direction::Up);
    assert_eq!(same.groups[0].padding, orig_pad);
    assert!(same_opts.group_policy.inherit_crossed_direction);

    // WorkControl cancellation is respected.
    struct Cancel;
    impl WorkControl for Cancel {
        fn check(&mut self) -> Result<(), WorkError> {
            Err(WorkError::Interrupted)
        }
        fn charge(&mut self, _: u64) -> Result<(), WorkError> {
            Err(WorkError::Interrupted)
        }
    }
    let mut cancel_graph = make_lane_graph(Direction::Down);
    let mut cancel_opts = Options::default();
    assert_eq!(
        crate::turn_graph_to_direction(
            &mut cancel_graph,
            &mut cancel_opts,
            Direction::Right,
            &mut Cancel,
        ),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
}

#[test]
fn early_turn_swimlane_validates_original_port_offsets_before_turning() {
    let lane = GroupSpec::new(0);
    let mut n0 = NodeSpec::new(
        Size {
            width: 200.0,
            height: 30.0,
        },
        0,
    );
    n0.parent = Some(GroupId(0));
    let mut n1 = NodeSpec::new(
        Size {
            width: 200.0,
            height: 30.0,
        },
        1,
    );
    n1.parent = Some(GroupId(0));
    let mut e = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
    // 20.0 exceeds half of the 30px-tall right face (15.0), even though it would fit on
    // the 200px-wide bottom face after turning rightward -> downward.
    e.source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 20.0,
    };
    let graph = Graph {
        direction: Direction::Right,
        groups: vec![lane],
        lane_order: vec![GroupId(0)],
        nodes: vec![n0, n1],
        edges: vec![e],
        ..Graph::default()
    };
    let options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 300.0,
            allow_turn: true,
            turn_breakpoint: 1000.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(300.0)
        }),
        ..Options::default()
    };
    assert_eq!(
        crate::layout(&graph, &options),
        Err(LayoutError::InvalidInput("port offset outside face"))
    );
}
