use super::*;
use crate::{GroupId, MarkerMetrics, RoutingStyle, layout};

const DIRECTIONS: [Direction; 4] = [
    Direction::Down,
    Direction::Up,
    Direction::Right,
    Direction::Left,
];

fn swimlane(owners: &[u32], edges: &[(u32, u32)]) -> Graph {
    let lane_count = owners.iter().copied().max().unwrap() + 1;
    Graph {
        nodes: owners
            .iter()
            .enumerate()
            .map(|(seq, &lane)| {
                let mut node = NodeSpec::new(
                    Size {
                        width: 48.0,
                        height: 48.0,
                    },
                    seq as u32,
                );
                node.parent = Some(GroupId(lane));
                node
            })
            .collect(),
        groups: (0..lane_count).map(GroupSpec::new).collect(),
        lane_order: (0..lane_count).map(GroupId).collect(),
        edges: edges
            .iter()
            .map(|&(a, b)| EdgeSpec::new(NodeId(a).into(), NodeId(b).into()))
            .collect(),
        ..Graph::default()
    }
}

fn orthogonal() -> Options {
    Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        compact_ranks: false,
        ..Options::default()
    }
}

fn clear_nodes(route: &EdgeGeometry, drawing: &LayoutOutput) {
    for points in route.points.windows(2) {
        let [a, b] = [point(points[0]), point(points[1])];
        assert!(a.x == b.x || a.y == b.y);
        for &node in &drawing.nodes {
            assert!(!fit::blocks(node, a, b), "{node:?} blocks {a:?} to {b:?}");
        }
    }
}

#[test]
fn simple_cross_lane_handoffs_use_one_corner_in_all_directions() {
    let mut graph = swimlane(&[0, 1], &[(0, 1)]);
    for group in &mut graph.groups {
        group.padding = crate::Insets {
            top: 28.0,
            right: 28.0,
            bottom: 28.0,
            left: 28.0,
        };
    }
    graph.edges[0].label = Some(Size {
        width: 16.0,
        height: 10.0,
    });
    graph.edges[0].end_marker = MarkerMetrics {
        length: 9.0,
        width: 7.0,
    };
    for direction in DIRECTIONS {
        graph.direction = direction;
        let drawing = layout(&graph, &orthogonal()).unwrap();
        let route = &drawing.edges[0];
        assert_eq!(route.points.len(), 3, "{direction:?}: {route:?}");
        assert_ne!(route.ports.0.axis(), route.ports.1.axis());
        assert!(route.label_center.is_some());
        clear_nodes(route, &drawing);
    }
}

#[test]
fn handoffs_keep_the_ranked_route_when_both_corners_enter_nodes() {
    let graph = swimlane(&[0, 0, 1, 1], &[(0, 1), (2, 3), (0, 3)]);
    let drawing = layout(&graph, &orthogonal()).unwrap();
    let route = &drawing.edges[2];
    assert!(route.points.len() > 3, "{route:?}");
    clear_nodes(route, &drawing);
}

#[test]
fn buses_stay_within_their_hub_lane() {
    let edges = [(0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (0, 6)];
    let mut graph = swimlane(&[0, 0, 0, 0, 0, 0, 1], &edges);
    let mut options = orthogonal();
    options.spacing.rank = 96.0;
    for direction in DIRECTIONS {
        graph.direction = direction;
        let drawing = layout(&graph, &options).unwrap();
        for route in &drawing.edges {
            assert!(!route.shared_bus, "{direction:?}: {route:?}");
            clear_nodes(route, &drawing);
        }
    }

    graph.direction = Direction::Down;
    graph.nodes[6].parent = Some(GroupId(0));
    let drawing = layout(&graph, &options).unwrap();
    assert!(drawing.edges.iter().all(|route| route.shared_bus));
}

#[test]
fn blocked_cross_lane_elbows_use_an_available_shell_rail() {
    let mut graph = swimlane(&[0, 0, 1, 1], &[(0, 1), (2, 3), (0, 3)]);
    for group in &mut graph.groups {
        group.padding = crate::Insets {
            left: 48.0,
            right: 48.0,
            top: 48.0,
            bottom: 48.0,
        };
    }
    for direction in DIRECTIONS {
        graph.direction = direction;
        let drawing = layout(&graph, &orthogonal()).unwrap();
        let route = &drawing.edges[2];
        assert_eq!(route.points.len(), 4, "{direction:?}: {route:?}");
        assert_eq!(route.ports.0.axis(), route.ports.1.axis());
        assert_ne!(route.ports.0.axis(), direction.axis());
        clear_nodes(route, &drawing);
    }
}

#[test]
fn outer_handoffs_center_titles_in_the_widened_shell() {
    let mut graph = swimlane(&[0, 1], &[(0, 1)]);
    let mut options = orthogonal();
    options.spacing.node = 16.0;
    for group in &mut graph.groups {
        group.title = Some(Size {
            width: 12.0,
            height: 10.0,
        });
    }
    for direction in DIRECTIONS {
        graph.direction = direction;
        let axes = Axes::new(direction);
        for (lane, side) in axes.cross.into_iter().enumerate() {
            let hint = PortSideHint::Side(side);
            graph.edges[0].source_port = hint;
            graph.edges[0].target_port = hint;
            let drawing = layout(&graph, &options).unwrap();
            let route = &drawing.edges[0];
            assert_eq!(route.points.len(), 4, "{direction:?} {side:?}: {route:?}");
            let shell = &drawing.groups[lane];
            let breadth = |rect: Rect| {
                cross(
                    axes.start,
                    Point {
                        x: rect.width,
                        y: rect.height,
                    },
                )
            };
            let other = &drawing.groups[1 - lane];
            assert!(breadth(shell.rect) > breadth(other.rect));
            let at = shell.title_center.unwrap();
            assert_eq!(axes.along(at), axes.along(other.title_center.unwrap()));
            let title = cross(axes.start, at);
            let center = cross(axes.start, shell.rect.center());
            assert!(
                (title - center).abs() < 1e-9,
                "{direction:?} {side:?}: title {title}, center {center}"
            );
        }
    }
}

#[test]
fn outer_handoff_keeps_the_original_shell_when_the_moved_title_hits_a_marker() {
    let mut graph = swimlane(&[0, 1], &[(0, 1)]);
    let title = Size {
        width: 40.0,
        height: 10.0,
    };
    for group in &mut graph.groups {
        group.title = Some(title);
    }
    let edge = &mut graph.edges[0];
    edge.source_port = PortSideHint::Side(Side::Left);
    edge.target_port = edge.source_port;
    edge.start_marker = MarkerMetrics {
        length: 8.0,
        width: 112.0,
    };
    let mut options = orthogonal();
    options.spacing.node = 16.0;
    let drawing = layout(&graph, &options).unwrap();
    let shell = &drawing.groups[0];
    assert_eq!(shell.rect.width, drawing.groups[1].rect.width);
    let route = &drawing.edges[0];
    let marker = crate::geom::Bounds::marker(
        point(route.points[0]),
        route.ports.0,
        graph.edges[0].start_marker,
    );
    let header = crate::geom::Bounds::centered(shell.title_center.unwrap(), title);
    assert!(!marker.overlaps(header));

    graph.groups[0].title = None;
    let clear = layout(&graph, &options).unwrap();
    assert!(clear.groups[0].rect.width > shell.rect.width);
}

#[test]
fn accepted_long_handoffs_release_ranked_waypoints() {
    use crate::RankConstraint;

    let mut graph = swimlane(&[0, 0, 0, 1], &[(0, 1), (1, 2), (0, 3)]);
    graph
        .rank_constraints
        .push(RankConstraint::new(NodeId(2).into(), NodeId(3).into(), 1));
    graph.edges[2].label = Some(Size {
        width: 24.0,
        height: 12.0,
    });
    let mut options = orthogonal();
    let ranked = layout(&graph, &options).unwrap();
    options.compact_ranks = true;
    let compact = layout(&graph, &options).unwrap();
    assert!(
        compact.stats.dummy_nodes < ranked.stats.dummy_nodes,
        "{ranked:?}\n{compact:?}"
    );
    assert_eq!(compact.node_ranks, ranked.node_ranks);
    assert!(compact.bounds.width <= ranked.bounds.width);
    assert!(compact.edges[2].label_center.is_some());
    for route in &compact.edges {
        clear_nodes(route, &compact);
    }
}

fn claims_swimlane() -> (Graph, Options) {
    // Measured boxes from the TB claims diagram with native font measurement.
    let mut graph = swimlane(
        &[0, 0, 0, 1, 2, 2, 1, 3],
        &[
            (0, 1),
            (4, 5),
            (1, 4),
            (5, 3),
            (3, 6),
            (3, 1),
            (6, 7),
            (7, 2),
        ],
    );
    for (node, (width, height)) in graph.nodes.iter_mut().zip([
        (171.25, 45.0),
        (152.0, 45.0),
        (171.25, 45.0),
        (171.0, 171.0),
        (152.0, 45.0),
        (152.0, 66.0),
        (152.0, 66.0),
        (152.0, 66.0),
    ]) {
        node.size = Size { width, height };
    }
    graph.nodes[3].contour = crate::ShapeContourHint::Diamond;
    graph.nodes[3].port_span = Some(20.0);
    graph.lane_order.remove(2);
    graph.groups[2].parent = Some(GroupId(1));
    for (group, width) in graph.groups.iter_mut().zip([101.14, 97.25, 118.28, 122.42]) {
        group.title = Some(Size {
            width,
            height: 21.0,
        });
        group.padding = crate::Insets {
            top: if group.parent.is_some() { 29.0 } else { 8.0 },
            right: 8.0,
            bottom: 8.0,
            left: 8.0,
        };
    }
    for edge in &mut graph.edges {
        edge.end_marker = MarkerMetrics {
            length: 16.62,
            width: 14.0,
        };
        edge.set_marker_runways([0.0, edge.end_marker.length]);
    }
    graph.edges[4].label = Some(Size {
        width: 45.7,
        height: 21.0,
    });
    graph.edges[5].label = Some(Size {
        width: 77.69,
        height: 21.0,
    });
    let mut options = orthogonal();
    options.spacing.node = 50.0;
    options.spacing.rank = 50.0;
    options.compact_ranks = true;
    options.global_orthogonal = true;
    options.group_policy.inherit_crossed_direction = false;
    (graph, options)
}

fn rect_clearance(route: &EdgeGeometry, rect: Rect) -> f64 {
    route
        .points
        .windows(2)
        .map(|leg| {
            let [a, b] = [leg[0], leg[1]];
            assert!(a.x == b.x || a.y == b.y, "{leg:?}");
            let dx = (rect.x - a.x.max(b.x)).max(a.x.min(b.x) - rect.x - rect.width);
            let dy = (rect.y - a.y.max(b.y)).max(a.y.min(b.y) - rect.y - rect.height);
            dx.max(dy).max(0.0)
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn nested_top_entry_clears_the_measured_title_in_both_axes() {
    let (graph, options) = claims_swimlane();
    let drawing = layout(&graph, &options).unwrap();
    let group = &drawing.groups[2];
    let title = centered(group.title_center.unwrap(), graph.groups[2].title.unwrap());
    for route in &drawing.edges {
        let clearance = rect_clearance(route, title);
        assert!(
            clearance >= 8.0 - 1e-9,
            "title clearance {clearance}: {route:?}"
        );
    }
    let stitch = drawing
        .border_stitches
        .iter()
        .find(|stitch| stitch.edge.0 == 2 && stitch.group == GroupId(2))
        .unwrap();
    assert_eq!(stitch.side, Side::Top);
    assert_eq!(drawing.edges[2].points[stitch.point].y, group.rect.y);
}

#[test]
fn cross_lane_return_keeps_edge_spacing_from_an_unrelated_nested_wall() {
    let (graph, options) = claims_swimlane();
    let drawing = layout(&graph, &options).unwrap();
    let route = &drawing.edges[5];
    assert!(route.reversed_for_ranking && route.label_center.is_some());
    let clearance = rect_clearance(route, drawing.groups[2].rect);
    assert!(
        clearance >= options.spacing.edge - 1e-9,
        "wall clearance {clearance}: {route:?}"
    );
    assert_eq!(layout(&graph, &options).unwrap(), drawing);
}

#[test]
fn same_lane_feedback_uses_a_reserved_margin_in_all_directions() {
    let mut graph = swimlane(&[0, 0, 0], &[(0, 1), (1, 2), (2, 0)]);
    for direction in DIRECTIONS {
        graph.direction = direction;
        let drawing = layout(&graph, &orthogonal()).unwrap();
        let route = drawing
            .edges
            .iter()
            .find(|edge| edge.reversed_for_ranking)
            .unwrap();
        let [a, b, c, d] = route.points.as_slice() else {
            panic!("{direction:?}: {route:?}")
        };
        let side = route.ports.0;
        assert_eq!(side, route.ports.1);
        assert_ne!(side.axis(), direction.axis());
        let rail = cross(flow_sides(direction).0, point(*b));
        assert_eq!(rail, cross(flow_sides(direction).0, point(*c)));
        let shell = crate::geom::Bounds::of(drawing.groups[0].rect);
        let shell_span = if direction.axis() == Axis::Vertical {
            shell.x
        } else {
            shell.y
        };
        assert!(shell_span[0] < rail && rail < shell_span[1]);
        let outward = |tip| match side {
            Side::Left | Side::Top => rail < cross(flow_sides(direction).0, point(tip)),
            Side::Right | Side::Bottom => rail > cross(flow_sides(direction).0, point(tip)),
        };
        assert!(outward(*a) && outward(*d));
        clear_nodes(route, &drawing);
    }
}

#[test]
fn same_lane_feedback_does_not_widen_the_unused_margin() {
    let graph = swimlane(&[0, 0, 0], &[(0, 1), (1, 2), (2, 0)]);
    let mut options = orthogonal();
    options.spacing.port_pitch = 128.0;
    let drawing = layout(&graph, &options).unwrap();
    let route = drawing
        .edges
        .iter()
        .find(|edge| edge.reversed_for_ranking)
        .unwrap();
    assert_eq!(route.points.len(), 4);
    assert_eq!(route.ports.0, route.ports.1);
    clear_nodes(route, &drawing);

    let shell = crate::geom::Bounds::of(drawing.groups[0].rect).x;
    let unused = match route.ports.0 {
        Side::Right => {
            drawing
                .nodes
                .iter()
                .map(|node| node.x)
                .fold(f64::INFINITY, f64::min)
                - shell[0]
        }
        Side::Left => {
            shell[1]
                - drawing
                    .nodes
                    .iter()
                    .map(|node| node.x + node.width)
                    .fold(f64::NEG_INFINITY, f64::max)
        }
        side => panic!("expected a feedback rail at a lane side, got {side:?}"),
    };
    assert!(
        unused < options.spacing.port_pitch,
        "unused margin {unused}"
    );
}

#[test]
fn fit_width_reclaims_one_unused_apron_margin_when_optional_work_is_admitted() {
    use crate::{LayoutScratch, WidthPolicy, WorkControl, layout_with_control};

    struct DeclineOptional;
    impl WorkControl for DeclineOptional {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, _: usize) -> Result<(), WorkError> {
            Ok(())
        }
    }

    let mut graph = swimlane(&[0, 1, 2, 3], &[(0, 2)]);
    for group in &mut graph.groups {
        group.title = Some(Size {
            width: 28.0,
            height: 12.0,
        });
        group.padding.left = 8.0;
        group.padding.right = 8.0;
    }
    graph.edges[0].label = Some(Size {
        width: 32.0,
        height: 12.0,
    });
    graph.edges[0].end_marker = MarkerMetrics {
        length: 20.0,
        width: 12.0,
    };
    let mut options = orthogonal();
    options.compact_ranks = true;
    options.caps.max_dummies = 0;
    options.width_policy = WidthPolicy::FitWidth {
        max_width: 200.0,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: false,
    };
    for direction in [Direction::Down, Direction::Up] {
        graph.direction = direction;
        let baseline = layout_with_control(
            &graph,
            &options,
            &mut LayoutScratch::default(),
            &mut DeclineOptional,
        )
        .unwrap();
        let fitted = layout(&graph, &options).unwrap();
        assert!(fitted.bounds.width + graph.groups[0].padding.left < baseline.bounds.width);
        assert_eq!(fitted.bounds.height, baseline.bounds.height);
        assert_eq!(fitted.node_ranks, baseline.node_ranks);
        assert_eq!(fitted.edges[0].ports, baseline.edges[0].ports);
        assert!(fitted.edges[0].label_center.is_some());
        assert_eq!(layout(&graph, &options).unwrap(), fitted);

        let mut narrower = 0;
        for (before, after) in baseline.groups.iter().zip(&fitted.groups) {
            assert!(after.rect.width <= before.rect.width + 1e-7);
            narrower += usize::from(after.rect.width + 1e-7 < before.rect.width);
            assert!((after.title_center.unwrap().x - after.rect.center().x).abs() < 1e-7);
        }
        assert_eq!(narrower, 1);
        let route = &fitted.edges[0];
        clear_nodes(route, &fitted);
        for lane in [1, 3] {
            for leg in route.points.windows(2) {
                assert!(!fit::blocks(
                    fitted.groups[lane].rect,
                    point(leg[0]),
                    point(leg[1]),
                ));
            }
        }
    }
}

#[test]
fn optional_width_compaction_can_decline_without_charging_the_settled_drawing() {
    struct Exhausted;
    impl crate::WorkControl for Exhausted {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, _: usize) -> Result<(), WorkError> {
            Err(WorkError::Interrupted)
        }
    }
    let graph = swimlane(&[0, 1, 2], &[(0, 2)]);
    let mut options = orthogonal();
    options.compact_ranks = true;
    let mut drawing = layout(&graph, &options).unwrap();
    options.width_policy = crate::WidthPolicy::FitWidth {
        max_width: drawing.bounds.width / 2.0,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: false,
    };
    let hierarchy = crate::compound::hierarchy::build(
        &graph,
        &options,
        &mut Work::new(&mut crate::NoopWorkControl),
    )
    .unwrap();
    let baseline = drawing.clone();
    let mut control = Exhausted;
    let mut work = Work::new(&mut control);
    assert!(
        !crate::compound::lane_width::compact(
            &graph,
            hierarchy.lanes.as_ref().unwrap(),
            &mut drawing,
            &options,
            &mut work,
        )
        .unwrap()
    );
    work.finish().unwrap();
    assert_eq!(drawing, baseline);
}

#[test]
fn close_compacts_only_empty_turn_free_transition_depth() {
    let mut graph = swimlane(&[0, 0, 0], &[(0, 1), (1, 2)]);
    graph.edges[0].min_rank_span = 4;
    for direction in DIRECTIONS {
        graph.direction = direction;
        let mut options = orthogonal();
        let full = layout(&graph, &options).unwrap();
        options.compact_ranks = true;
        let close = layout(&graph, &options).unwrap();
        let depth = |drawing: &LayoutOutput, a: usize, b: usize| {
            let start = flow_sides(direction).0;
            let coord = |node: Rect| match direction.axis() {
                Axis::Vertical => node.center().y,
                Axis::Horizontal => node.center().x,
            };
            (coord(drawing.nodes[b]) - coord(drawing.nodes[a])).abs()
                - super::depth(start, graph.nodes[a].size)
        };
        assert_eq!(full.node_ranks, close.node_ranks);
        assert!(depth(&close, 0, 1) < depth(&full, 0, 1));
        assert!(depth(&close, 0, 1) >= options.spacing.rank);
        assert!((depth(&close, 1, 2) - depth(&full, 1, 2)).abs() < 1e-9);
        for route in &close.edges {
            clear_nodes(route, &close);
        }
    }
    graph.direction = Direction::Down;
    graph.edges[0].label = Some(Size {
        width: 34.0,
        height: 14.0,
    });
    let mut options = orthogonal();
    let full = layout(&graph, &options).unwrap();
    options.compact_ranks = true;
    assert_eq!(layout(&graph, &options).unwrap(), full);
}

#[test]
fn rank_compaction_keeps_the_shared_minimum_lane_depth() {
    let mut graph = swimlane(&[0, 0], &[(0, 1)]);
    graph.edges[0].min_rank_span = 4;
    graph.groups.push(GroupSpec::new(1));
    graph.lane_order.push(GroupId(1));
    for direction in DIRECTIONS {
        graph.direction = direction;
        graph.groups[1].min_size = Size::default();
        let axes = Axes::new(direction);
        let mut options = orthogonal();
        let full = layout(&graph, &options).unwrap();
        let minimum = depth(axes.start, full.bounds) - 20.0;
        let size = axes.physical(0.0, minimum);
        graph.groups[1].min_size = Size {
            width: size.x,
            height: size.y,
        };
        options.compact_ranks = true;
        let drawing = layout(&graph, &options).unwrap();
        for group in drawing.groups {
            let rect = group.rect;
            let span = axes.along(Point {
                x: rect.width,
                y: rect.height,
            });
            assert!(
                (span - minimum).abs() < 1e-9,
                "{direction:?}: lane depth {span}, minimum {minimum}"
            );
        }
    }
}

#[test]
fn rank_compaction_preserves_fixed_offsets_on_lane_side_walls() {
    let mut graph = swimlane(&[0, 0], &[(0, 1)]);
    graph.edges[0].min_rank_span = 4;
    for direction in DIRECTIONS {
        graph.direction = direction;
        let axes = Axes::new(direction);
        let side = axes.cross[0];
        let full = layout(&graph, &orthogonal()).unwrap();
        let offset = axes.along(full.nodes[0].center()) - axes.along(full.groups[0].rect.center());
        let mut wire = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
        wire.source_port = PortSideHint::FixedOffset { side, offset };
        wire.target_port = PortSideHint::Side(side);
        graph.edges.push(wire);
        let drawing = layout(
            &graph,
            &Options {
                compact_ranks: true,
                ..orthogonal()
            },
        )
        .unwrap();
        let shell = drawing.groups[0].rect;
        let contact = point(drawing.edges[1].points[0]);
        let actual = axes.along(contact) - axes.along(shell.center());
        assert_eq!(contact, face(shell, side, axes.along(contact)));
        assert!(
            (actual - offset).abs() < 1e-9,
            "{direction:?} {side:?}: offset {actual}, expected {offset}"
        );
        graph.edges.pop();
    }
}

#[test]
fn rank_compaction_closes_free_depth_on_both_sides_of_a_pinned_contact() {
    let mut graph = swimlane(&[0, 0, 0], &[(0, 1), (1, 2)]);
    for edge in &mut graph.edges {
        edge.min_rank_span = 4;
    }
    for direction in DIRECTIONS {
        graph.direction = direction;
        let axes = Axes::new(direction);
        let side = axes.cross[0];
        let full = layout(&graph, &orthogonal()).unwrap();
        let offset = axes.along(full.nodes[1].center()) - axes.along(full.groups[0].rect.center());
        let mut pin = EdgeSpec::new(GroupId(0).into(), NodeId(1).into());
        pin.source_port = PortSideHint::FixedOffset { side, offset };
        pin.target_port = PortSideHint::Side(side);
        graph.edges.push(pin);
        let mut options = orthogonal();
        let full = layout(&graph, &options).unwrap();
        options.compact_ranks = true;
        let compact = layout(&graph, &options).unwrap();
        let shell = compact.groups[0].rect;
        let at = point(compact.edges[2].points[0]);
        assert!((axes.along(at) - axes.along(shell.center()) - offset).abs() < 1e-9);
        assert!(
            depth(axes.start, compact.bounds) + options.spacing.rank
                < depth(axes.start, full.bounds)
        );
        graph.edges.pop();
    }
}

#[test]
fn rank_compaction_keeps_inward_lane_marker_runways() {
    let mut graph = swimlane(&[1, 0], &[]);
    graph.rank_constraints.push(crate::RankConstraint::new(
        NodeId(0).into(),
        NodeId(1).into(),
        4,
    ));
    for direction in DIRECTIONS {
        graph.direction = direction;
        let axes = Axes::new(direction);
        let mut wire = EdgeSpec::new(GroupId(0).into(), NodeId(1).into());
        wire.source_port = PortSideHint::Side(axes.start);
        wire.target_port = PortSideHint::Side(axes.start);
        wire.start_marker = MarkerMetrics {
            length: 8.0,
            width: 6.0,
        };
        wire.set_marker_runways([200.0, 0.0]);
        graph.edges = vec![wire];
        let mut options = orthogonal();
        let required = routing::runway(wire.marker_runways()[0], &options.spacing).unwrap();
        let full = layout(&graph, &options).unwrap();
        options.compact_ranks = true;
        let drawing = layout(&graph, &options).unwrap();
        for output in [&full, &drawing] {
            let route = &output.edges[0];
            assert_eq!(route.ports.0, axes.start);
            let tip = point(route.points[0]);
            let across = cross(axes.start, tip);
            assert_eq!(tip, face(output.groups[0].rect, axes.start, across));
            assert!(
                route
                    .points
                    .iter()
                    .all(|&knot| cross(axes.start, point(knot)) == across)
            );
            let end = point(*route.points.last().unwrap());
            let lead = (axes.along(end) - axes.along(tip)).abs();
            assert!(
                lead >= required,
                "{direction:?}: inward runway {lead}, required {required}"
            );
        }
    }
}

#[test]
fn swimlane_fixed_offset_survives_column_width_ulp_rounding() {
    let mut graph = swimlane(&[0, 1], &[]);
    // Lane 0 shifts lane 1 past x = 1000.0; lane 1's `min_width = 2 * 30.3 = 60.6` loses 1 ULP
    // when reconstructed as `(1000.0 + 60.6) - 1000.0 = 60.59999999999991 < 60.6`.
    graph.groups[0].min_size.width = 1000.0;
    graph.groups[1].padding = crate::Insets::default();
    graph.nodes[1].size = Size {
        width: 10.0,
        height: 10.0,
    };
    let mut edge = EdgeSpec::new(NodeId(0).into(), GroupId(1).into());
    edge.target_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 30.3,
    };
    graph.edges.push(edge);
    let drawing = layout(&graph, &orthogonal()).unwrap();
    let lane = drawing.groups[1].rect;
    let contact = drawing.edges[0].points.last().unwrap();
    assert!(
        contact.x >= lane.x && contact.x <= lane.x + lane.width,
        "fixed offset contact {contact:?} must lie on lane face {lane:?}"
    );
}
