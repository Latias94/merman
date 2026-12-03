use super::{fit_title as fit, route as routing, *};
use crate::{
    EdgeGeometry, EdgeSpec, GroupId, MarkerMetrics, NodeId, NodeSpec, RoutingStyle, layout,
};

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

#[test]
fn convergence_scores_have_a_strict_total_order_in_both_width_policies() {
    let score = |round, width, height, handoffs, exit_cost, admissible| ConvergenceScore {
        admissible,
        exit_cost,
        handoffs,
        bounds: Size { width, height },
        round,
    };
    let scores = [
        score(0, 50.0, 100.0, 2, (0, 0), true),
        score(1, 60.0, 85.0, 3, (0, 0), true),
        score(2, 50.0, 80.0, 2, (0, 0), true),
        score(3, 50.0, 80.0, 2, (0, 0), true),
        score(4, 40.0, 70.0, 4, (0, 1), true),
        score(5, 30.0, 60.0, 5, (1, 0), true),
        score(6, 10.0, 40.0, 6, (0, 0), false),
        score(7, 45.0, 120.0, 2, (0, 0), true),
    ];
    for (fit_width, expected) in [
        (false, [1, 3, 2, 0, 7, 4, 5, 6]),
        (true, [7, 3, 2, 0, 1, 4, 5, 6]),
    ] {
        for (i, &a) in expected.iter().enumerate() {
            for (j, &b) in expected.iter().enumerate() {
                assert_eq!(scores[a].cmp(scores[b], fit_width), i.cmp(&j));
            }
        }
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
    for target in [1, 2] {
        check_single_handoff(target);
    }
}

fn check_single_handoff(target_lane: u32) {
    let mut graph = swimlane(&[0, target_lane], &[(0, 1)]);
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
        let axes = Axes::new(direction);
        let shell = drawing.groups[0].rect;
        let [a, b] = [axes.start, axes.finish].map(|side| axes.along(face(shell, side, 0.0)));
        assert!(route.points.iter().all(|&p| {
            let at = axes.along(point(p));
            a.min(b) <= at && at <= a.max(b)
        }));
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
    assert_eq!(
        drawing.edges[2].points[stitch.point as usize].y,
        group.rect.y
    );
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
fn same_lane_feedback_releases_its_rank_waypoints() {
    let mut graph = swimlane(&[0, 0, 0, 0], &[(0, 1), (1, 2), (2, 3), (3, 0)]);
    graph.groups[0].padding.left = 28.0;
    graph.groups[0].padding.right = 28.0;
    let mut options = orthogonal();
    let ranked = layout(&graph, &options).unwrap();
    options.compact_ranks = true;
    let compact = layout(&graph, &options).unwrap();
    assert!(
        compact.stats.dummy_nodes < ranked.stats.dummy_nodes,
        "{compact:?}"
    );
    assert!(compact.bounds.width < ranked.bounds.width);
    assert_eq!(compact.node_ranks, ranked.node_ranks);
    assert!(compact.edges[3].reversed_for_ranking);
    clear_nodes(&compact.edges[3], &compact);
}

#[test]
fn fit_width_apron_uses_direct_end_faces_without_inflating_unused_lane_margins() {
    use crate::WidthPolicy;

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
    options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 200.0,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: false,
        ..crate::FitWidthOptions::new(200.0)
    });
    for direction in [Direction::Down, Direction::Up] {
        graph.direction = direction;
        let side = PortSideHint::Side(flow_sides(direction).1);
        graph.edges[0].source_port = side;
        graph.edges[0].target_port = side;
        let fitted = layout(&graph, &options).unwrap();
        assert!(fitted.edges[0].label_center.is_some());
        assert_eq!(layout(&graph, &options).unwrap(), fitted);
        // No lane should bloat beyond an empty-of-edges lane's width (node + tightened padding + node spacing).
        let base_width = fitted.groups[1].rect.width;
        assert!(
            base_width <= 48.0 + 0.5 * options.spacing.node + 16.0 + 1e-7,
            "unexpected base lane width: {base_width}"
        );
        for group in &fitted.groups {
            assert!(
                (group.rect.width - base_width).abs() < 1e-7,
                "unused apron margin bloated lane: {:?} vs base {base_width}",
                group.rect
            );
            assert!((group.title_center.unwrap().x - group.rect.center().x).abs() < 1e-7);
        }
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
        for group in drawing.geometry.groups {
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
fn curved_lane_clearance_is_certified_after_compacting_empty_ranks() {
    let mut graph = swimlane(&[0, 0, 0], &[(0, 1), (1, 2)]);
    graph.edges[0].min_rank_span = 4;
    let mut options = Options {
        routing: RoutingStyle::Curved,
        ..orthogonal()
    };
    for direction in DIRECTIONS {
        graph.direction = direction;
        let full = layout(&graph, &options).unwrap();
        options.compact_ranks = true;
        let compact = layout(&graph, &options).unwrap();
        options.compact_ranks = false;
        let axes = Axes::new(direction);
        assert!(
            depth(axes.start, compact.bounds) < depth(axes.start, full.bounds),
            "{direction:?}: {:?} vs {:?}",
            compact.bounds,
            full.bounds
        );
        let route = &compact.edges[0];
        assert!(route.corridor_clearance > 2.0, "{direction:?}: {route:?}");
        assert!(compact.border_stitches.is_empty());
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

#[test]
fn cross_lane_explicit_port_hints_are_not_retired_and_preserve_side_and_offset() {
    for direction in DIRECTIONS {
        let axes = Axes::new(direction);
        let mut graph = swimlane(&[0, 0, 1, 1], &[(0, 1), (2, 3), (0, 3), (3, 0)]);
        graph.direction = direction;
        for edge in &mut graph.edges[2..] {
            edge.label = Some(Size {
                width: 44.0,
                height: 18.0,
            });
        }
        // Explicit FixedOffset on forward cross-lane labeled edge (0 -> 3) and explicit Side on
        // reversed cross-lane labeled edge (3 -> 0).
        let src_side = axes.cross[1];
        let dst_side = axes.cross[0];
        let fixed_offset = 10.0;
        graph.edges[2].source_port = PortSideHint::FixedOffset {
            side: src_side,
            offset: fixed_offset,
        };
        graph.edges[2].target_port = PortSideHint::Side(dst_side);
        graph.edges[3].source_port = PortSideHint::Side(axes.start);
        graph.edges[3].target_port = PortSideHint::FixedOffset {
            side: axes.finish,
            offset: -8.0,
        };

        for options in [
            Options {
                compact_ranks: true,
                ..orthogonal()
            },
            Options {
                compact_ranks: true,
                width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
                    max_width: 300.0,
                    allow_turn: false,
                    turn_breakpoint: 0.0,
                    fold_wide_ranks: true,
                    ..crate::FitWidthOptions::new(300.0)
                }),
                ..orthogonal()
            },
        ] {
            let drawing = layout(&graph, &options).unwrap();
            let fwd = &drawing.edges[2];
            assert_eq!(fwd.ports.0, src_side, "{direction:?} forward source side");
            assert_eq!(fwd.ports.1, dst_side, "{direction:?} forward target side");
            let fwd_start = point(fwd.points[0]);
            let expected_fwd = cross(src_side, drawing.nodes[0].center()) + fixed_offset;
            assert!(
                (cross(src_side, fwd_start) - expected_fwd).abs() < 1e-6,
                "{direction:?}: forward FixedOffset lost: {fwd_start:?} vs {expected_fwd}"
            );

            let rev = &drawing.edges[3];
            assert_eq!(
                rev.ports.0, axes.start,
                "{direction:?} reversed source side"
            );
            assert_eq!(
                rev.ports.1, axes.finish,
                "{direction:?} reversed target side"
            );
            let rev_end = point(*rev.points.last().unwrap());
            let expected_rev = cross(axes.finish, drawing.nodes[0].center()) - 8.0;
            assert!(
                (cross(axes.finish, rev_end) - expected_rev).abs() < 1e-6,
                "{direction:?}: reversed FixedOffset lost: {rev_end:?} vs {expected_rev}"
            );
        }
    }
}

#[test]
fn strict_lane_frame_endpoint_clears_the_intermediate_titled_lane() {
    let mut graph = swimlane(&[0, 1, 2], &[]);
    for group in &mut graph.groups {
        group.title = Some(Size {
            width: 43.0,
            height: 18.0,
        });
    }
    graph
        .edges
        .push(EdgeSpec::new(GroupId(0).into(), NodeId(2).into()));
    let drawing = layout(
        &graph,
        &Options {
            strict_lane_routing: true,
            ..orthogonal()
        },
    )
    .unwrap();
    let route = &drawing.edges[0];
    let frame = drawing.groups[0].rect;
    let start = point(route.points[0]);
    assert_eq!(
        start,
        face(frame, route.ports.0, cross(route.ports.0, start))
    );
    assert!(
        route.points.windows(2).all(|pair| !fit::blocks(
            drawing.groups[1].rect,
            point(pair[0]),
            point(pair[1]),
        )),
        "route from the lane frame pierced the middle lane: {route:?}"
    );
}

fn strict_proxy_bypass(occurrences: usize) -> (Graph, Options) {
    let mut graph = swimlane(&[0, 1, 2], &[]);
    let mut nested = GroupSpec::new(3);
    nested.parent = Some(GroupId(0));
    graph.groups.push(nested);
    graph.nodes[0].parent = Some(GroupId(3));
    graph.nodes[0].size.width = 120.0;
    graph.groups[1].title = Some(Size {
        width: 28.0,
        height: 14.0,
    });
    graph.nodes[2].size.width = 44.0;
    graph.edges = vec![EdgeSpec::new(GroupId(3).into(), NodeId(2).into()); occurrences];
    let mut options = Options {
        strict_lane_routing: true,
        routing: RoutingStyle::Polyline,
        ..orthogonal()
    };
    options.spacing.node = 0.0;
    (graph, options)
}

#[test]
fn strict_proxy_reselects_a_free_face_for_a_thick_shaft() {
    let (mut graph, options) = strict_proxy_bypass(1);
    graph.edges[0].shaft_width = 50.0;
    graph.nodes[2].port_span = Some(4.0);
    graph.nodes[2].anchor_y = Some(24.0);
    let drawing = layout(&graph, &options).unwrap();
    let route = &drawing.edges[0];
    let target = drawing.nodes[2];
    let middle = drawing.groups[1].rect;
    assert!(target.center().x - (middle.x + middle.width) < 25.0);
    assert_eq!(route.ports.1, Side::Right);
    assert_eq!(
        point(*route.points.last().unwrap()),
        face(target, Side::Right, target.y + 24.0)
    );
    assert!(rect_clearance(route, middle) >= 25.0 - 1e-9, "{route:?}");
}

fn boundary_wire(
    shells: &[(Rect, Option<Point>)],
    lanes: [usize; 2],
    hints: [PortSideHint; 2],
    sides: [Side; 2],
) -> Wire {
    let [source, target] = lanes.map(|lane| GroupId(lane as u32).into());
    Wire {
        ends: std::array::from_fn(|end| End::Lane {
            index: lanes[end],
            hint: hints[end],
            side: sides[end],
            inward: false,
        }),
        spec: EdgeSpec::new(source, target),
        route: None,
        contacts: std::array::from_fn(|end| {
            let rect = shells[lanes[end]].0;
            let side = sides[end];
            let offset = match hints[end] {
                PortSideHint::FixedOffset { offset, .. } => offset,
                _ => 0.0,
            };
            Some(Contact {
                at: face(rect, side, cross(side, rect.center()) + offset),
                side,
            })
        }),
    }
}

fn boundary_shell(x: f64, y: f64, width: f64, height: f64) -> (Rect, Option<Point>) {
    (
        Rect {
            x,
            y,
            width,
            height,
        },
        None,
    )
}

fn boundary_track(from: Point, to: Point) -> EdgeGeometry {
    EdgeGeometry {
        points: [from, to]
            .map(|at| crate::RoutePoint::new(at.x, at.y, Axis::Horizontal))
            .to_vec(),
        ports: (Side::Right, Side::Left),
        label_center: None,
        start_label_center: None,
        end_label_center: None,
        shared_bus: false,
        corridor_clearance: 0.0,
        reversed_for_ranking: false,
    }
}

#[test]
fn ordinary_shell_corridor_checks_committed_shafts_excluding_its_owner() {
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = BoundaryRoutes::new();
    let mut spec = EdgeSpec::new(GroupId(0).into(), GroupId(1).into());
    spec.shaft_width = 50.0;
    let options = orthogonal();
    let contacts = |y| {
        [
            (Point { x: 0.0, y }, Side::Right),
            (Point { x: 100.0, y }, Side::Left),
        ]
    };
    let [from, to] = contacts(0.0).map(|(at, _)| at);
    router
        .record(0, &boundary_track(from, to), &spec, &mut work)
        .unwrap();

    assert!(matches!(
        router.draw(
            1,
            &spec,
            contacts(57.0),
            std::iter::empty(),
            &options,
            &mut work
        ),
        Err(LayoutError::Unroutable(_)),
    ));
    router
        .draw(
            0,
            &spec,
            contacts(0.0),
            std::iter::empty(),
            &options,
            &mut work,
        )
        .unwrap();
    router
        .draw(
            1,
            &spec,
            contacts(64.0),
            std::iter::empty(),
            &options,
            &mut work,
        )
        .unwrap();
}

#[test]
fn strict_bypass_checks_closed_lanes_outside_its_endpoint_span() {
    let graph = swimlane(&[0, 1, 2, 3], &[]);
    let shells = [
        boundary_shell(-22.0, -30.0, 20.0, 160.0),
        boundary_shell(0.0, 0.0, 44.0, 100.0),
        boundary_shell(46.0, -30.0, 20.0, 160.0),
        boundary_shell(110.0, 0.0, 44.0, 100.0),
    ];
    let options = Options {
        strict_lane_routing: true,
        ..orthogonal()
    };
    let wire = || {
        let mut wire = boundary_wire(
            &shells,
            [1, 3],
            [
                PortSideHint::Auto,
                PortSideHint::FixedOffset {
                    side: Side::Top,
                    offset: 0.0,
                },
            ],
            [Side::Right, Side::Top],
        );
        wire.spec.shaft_width = 50.0;
        wire.spec.start_marker = MarkerMetrics {
            length: 10.0,
            width: 50.0,
        };
        wire
    };
    let owners = [0, 1, 2, 3];
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let closed = routing::ClosedLanes::new(&graph, &owners, &mut work).unwrap();
    let interior_only = routing::ClosedLanes::new(&graph, &[2], &mut work).unwrap();
    let mut bypass = bypass::Bypass::new(&graph, &[], &shells, &options);

    let mut unchecked = wire();
    let interior = interior_only.excluding_endpoints(&unchecked, &owners);
    let edge = bypass
        .draw(
            0,
            &mut unchecked,
            interior,
            &mut BoundaryRoutes::new(),
            &mut work,
        )
        .unwrap();
    assert_eq!(edge.ports.0, Side::Left);
    let foreign = closed.excluding_endpoints(&unchecked, &owners);
    assert!(
        !routing::clears_closed_lanes(
            edge.points.iter().copied().map(point),
            foreign,
            &shells,
            25.0,
            [None; 2],
            &mut work,
        )
        .unwrap()
    );

    assert!(matches!(
        bypass.draw(
            0,
            &mut wire(),
            foreign,
            &mut BoundaryRoutes::new(),
            &mut work
        ),
        Err(NO_LANE_EXIT),
    ));
}

fn strict_bypass_contact_with_existing_track(track_extent: [f64; 2]) -> Contact {
    let graph = swimlane(&[0, 1], &[]);
    let shells = [
        boundary_shell(-60.0, -42.0, 60.0, 84.0),
        boundary_shell(80.0, 74.0, 40.0, 40.0),
    ];
    let mut options = Options {
        strict_lane_routing: true,
        ..orthogonal()
    };
    options.caps.max_ortho_grid_nodes = 0;
    let mut wire = boundary_wire(
        &shells,
        [0, 1],
        [
            PortSideHint::Side(Side::Right),
            PortSideHint::FixedOffset {
                side: Side::Top,
                offset: 0.0,
            },
        ],
        [Side::Right, Side::Top],
    );
    wire.spec.shaft_width = 3.0;
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut router = BoundaryRoutes::new();
    router
        .obstacle(boundary_shell(12.0, 40.0, 6.0, 10.0).0, &mut work)
        .unwrap();
    let [from, to] = track_extent.map(|x| Point { x, y: 4.0 });
    router
        .record(0, &boundary_track(from, to), &wire.spec, &mut work)
        .unwrap();
    let mut bypass = bypass::Bypass::new(&graph, &[], &shells, &options);
    let route = bypass
        .draw(
            1,
            &mut wire,
            routing::ForeignLanes::default(),
            &mut router,
            &mut work,
        )
        .unwrap();
    let contact = wire.contacts[0].unwrap();
    assert_eq!(point(route.points[0]), contact.at);
    assert_eq!(contact.side, Side::Right);
    contact
}

#[test]
fn strict_bypass_probes_the_entire_first_leg_without_a_marker() {
    let contact = strict_bypass_contact_with_existing_track([5.0, 13.0]);
    assert_eq!(contact.at, Point { x: 0.0, y: -13.0 });
}

#[test]
fn strict_bypass_retries_the_same_face_after_a_middle_trail_conflict() {
    let contact = strict_bypass_contact_with_existing_track([20.0, 70.0]);
    assert_eq!(contact.at, Point { x: 0.0, y: -30.0 });
}

#[test]
fn shell_lead_reservations_keep_fixed_ports_clear_of_unmarked_wide_shafts() {
    let graph = swimlane(&[0, 1], &[]);
    let shells = [
        boundary_shell(-60.0, -80.0, 60.0, 160.0),
        boundary_shell(120.0, -80.0, 60.0, 160.0),
    ];
    let fixed = |side, offset| PortSideHint::FixedOffset { side, offset };
    let mut wires = [
        boundary_wire(
            &shells,
            [0, 1],
            [PortSideHint::Side(Side::Right), fixed(Side::Left, -50.0)],
            [Side::Right, Side::Left],
        ),
        boundary_wire(
            &shells,
            [0, 1],
            [fixed(Side::Right, 0.0), fixed(Side::Left, 50.0)],
            [Side::Right, Side::Left],
        ),
    ];
    for wire in &mut wires {
        wire.spec.shaft_width = 40.0;
    }
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    reserve_shell_leads(
        &mut wires,
        &[],
        (&shells, &[false; 2]),
        &graph,
        &orthogonal(),
        &mut BoundaryRoutes::new(),
        &mut work,
    )
    .unwrap();
    let [slide, pinned] = wires.each_ref().map(|wire| wire.contacts[0].unwrap().at);
    assert_eq!(pinned, Point::default());
    assert_eq!(slide.x, pinned.x);
    assert!((slide.y - pinned.y).abs() >= 40.0 + orthogonal().spacing.edge * 0.5);
}

#[test]
fn apron_gate_checks_the_marker_box_against_an_enclosed_lane() {
    use super::apron::{ApronState, ApronTracks, route_apron};
    use super::scene::LaneScene;

    let mut graph = swimlane(&[0, 2, 1], &[(0, 1)]);
    let options = orthogonal();
    let fixed = PortSideHint::FixedOffset {
        side: Side::Bottom,
        offset: 0.0,
    };
    graph.edges[0].source_port = fixed;
    graph.edges[0].target_port = fixed;
    let nodes = [
        boundary_shell(25.0, 40.0, 20.0, 30.0).0,
        boundary_shell(130.0, 40.0, 20.0, 30.0).0,
        boundary_shell(65.0, 10.0, 20.0, 20.0).0,
    ];
    let lanes = route::Lanes {
        axes: Axes::new(Direction::Down),
        owners: &[0, 2, 1],
        rects: vec![
            boundary_shell(0.0, 0.0, 50.0, 100.0),
            boundary_shell(50.0, 0.0, 50.0, 100.0),
            boundary_shell(100.0, 0.0, 60.0, 100.0),
        ],
        feedback: &[],
    };
    let mut wire = Wire {
        ends: [0, 1].map(|slot| End::Item {
            slot,
            hint: fixed,
            child: None,
        }),
        spec: graph.edges[0],
        route: None,
        contacts: [0, 1].map(|slot| {
            Some(Contact {
                side: Side::Bottom,
                at: face(nodes[slot], Side::Bottom, nodes[slot].center().x),
            })
        }),
    };
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let closed = route::ClosedLanes::new(&graph, lanes.owners, &mut work).unwrap();
    let mut scene =
        LaneScene::for_test(&graph, &nodes, &options.spacing, 2, &[], &mut work).unwrap();
    let apron_is_clear = |scene: &LaneScene<'_>, wire: &Wire, work: &mut Work<'_>| {
        route_apron(
            scene,
            (0, wire),
            [0, 1],
            (&lanes, &options),
            &mut ApronTracks::default(),
            ApronState {
                needed: &mut [[0.0; 2]; 3],
                current: &[[0.0; 2]; 3],
                side_used: &[[0; 2]; 3],
                can_retry: false,
                foreign: closed.excluding_endpoints(wire, lanes.owners),
            },
            work,
        )
        .unwrap()
        .is_some()
    };
    for (width, expect_clear) in [(20.0, true), (36.0, false)] {
        wire.spec.start_marker = MarkerMetrics {
            length: 12.0,
            width,
        };
        assert_eq!(
            apron_is_clear(&scene, &wire, &mut work),
            expect_clear,
            "marker width {width}"
        );
    }
    wire.spec.start_marker.width = 20.0;
    let contact = wire.contacts[0].unwrap();
    let footprint = crate::geom::Bounds::marker(contact.at, contact.side, wire.spec.start_marker);
    let sibling = scene::Paint::Marker {
        end: (0, 0),
        at: contact.at,
    };
    let _ = scene
        .replace_wire(1, [(footprint, sibling)], &mut work)
        .unwrap();
    assert!(!apron_is_clear(&scene, &wire, &mut work));
}

#[test]
fn parallel_strict_proxies_keep_distinct_contacts_and_shafts() {
    let (mut graph, options) = strict_proxy_bypass(2);
    for edge in &mut graph.edges {
        edge.shaft_width = 3.0;
    }
    let drawing = layout(&graph, &options).unwrap();
    let [first, second] = drawing.edges.as_slice() else {
        panic!("both proxy occurrences must survive");
    };
    let [a, b] = [point(first.points[0]), point(second.points[0])];
    assert!((a.x - b.x).hypot(a.y - b.y) > 3.0, "{a:?} {b:?}");
    assert_ne!(
        point(*first.points.last().unwrap()),
        point(*second.points.last().unwrap())
    );
    for route in [first, second] {
        assert!(
            rect_clearance(route, drawing.groups[1].rect) > 0.0,
            "{route:?}"
        );
    }
    let runs = |route: &EdgeGeometry| {
        route
            .points
            .windows(2)
            .filter_map(|p| crate::ortho::OrthoSegment::between(p[0], p[1]))
            .collect::<Vec<_>>()
    };
    for a in runs(first) {
        assert!(
            runs(second).into_iter().all(|b| {
                a.axis != b.axis
                    || (a.fixed - b.fixed).abs() >= 3.0 + options.spacing.edge
                    || a.max.min(b.max) <= a.min.max(b.min)
            }),
            "parallel proxy did not leave enough ink clearance: {first:?}\n{second:?}"
        );
    }
    assert_eq!(layout(&graph, &options).unwrap(), drawing);
}

#[test]
fn strict_lane_apron_connects_fixed_ports_on_opposite_end_walls() {
    let mut graph = swimlane(&[0, 1, 2], &[(0, 2)]);
    let options = Options {
        strict_lane_routing: true,
        ..orthogonal()
    };
    for direction in DIRECTIONS {
        graph.direction = direction;
        let axes = Axes::new(direction);
        graph.edges[0].source_port = PortSideHint::FixedOffset {
            side: axes.finish,
            offset: 6.0,
        };
        graph.edges[0].target_port = PortSideHint::FixedOffset {
            side: axes.start,
            offset: -6.0,
        };
        let drawing = layout(&graph, &options).unwrap();
        let route = &drawing.edges[0];
        assert_eq!(route.ports, (axes.finish, axes.start));
        for (slot, knot, side, offset) in [
            (0, route.points[0], axes.finish, 6.0),
            (2, *route.points.last().unwrap(), axes.start, -6.0),
        ] {
            let rect = drawing.nodes[slot];
            assert_eq!(
                point(knot),
                face(rect, side, cross(side, rect.center()) + offset)
            );
        }
        assert!(
            route.points.windows(2).all(|pair| !fit::blocks(
                drawing.groups[1].rect,
                point(pair[0]),
                point(pair[1]),
            )),
            "{direction:?}: route pierced the middle lane: {route:?}"
        );
        clear_nodes(route, &drawing);
    }
}

#[test]
fn non_adjacent_cross_lane_explicit_side_hint_requests_margin_on_hinted_side() {
    // 3 vertical lanes: L0 (0 -> 1 -> 2), L1 (3 -> 4 -> 5), L2 (6 -> 7 -> 8).
    // Node 1 (middle of L0) connects to Node 7 (middle of L2), so both Top and Bottom
    // direct apron exits from 1 are blocked by 0 and 2. Default pref_side for L0 (owner == 0)
    // is Left (base = 0), but we explicitly request PortSideHint::Side(Side::Right) (alt = 1).
    let mut graph = swimlane(
        &[0, 0, 0, 1, 1, 1, 2, 2, 2],
        &[(0, 1), (1, 2), (3, 4), (4, 5), (6, 7), (7, 8), (1, 7)],
    );
    graph.edges[6].source_port = PortSideHint::Side(Side::Right);
    graph.edges[6].label = Some(Size {
        width: 40.0,
        height: 16.0,
    });
    let drawing = layout(&graph, &orthogonal()).unwrap();
    let route = &drawing.edges[6];
    assert_eq!(
        route.ports.0,
        Side::Right,
        "explicit Side::Right hint must be preserved"
    );
    clear_nodes(route, &drawing);
    let mid_lane = drawing.groups[1].rect;
    for seg in route.points.windows(2) {
        let [a, b] = [point(seg[0]), point(seg[1])];
        assert!(
            !fit::blocks(mid_lane, a, b),
            "non-adjacent explicit Side(Right) wire cut through foreign lane 1: {route:?}"
        );
    }
}

#[test]
fn second_non_adjacent_wire_uses_unshifted_track_two_with_anchor_y() {
    // 3 vertical lanes with TWO non-adjacent wires from middle nodes of L0 to middle nodes of L2,
    // forcing Track-2 on L0's left margin while the second source node pins `anchor_y`.
    let mut graph = swimlane(
        &[0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2],
        &[
            (0, 1),
            (1, 2),
            (2, 3),
            (4, 5),
            (5, 6),
            (6, 7),
            (8, 9),
            (9, 10),
            (10, 11),
            (1, 9),
            (2, 10),
        ],
    );
    graph.nodes[2].anchor_y = Some(14.0);
    let drawing = layout(&graph, &orthogonal()).unwrap();
    let mid_lane = drawing.groups[1].rect;
    for ei in [9, 10] {
        let route = &drawing.edges[ei];
        clear_nodes(route, &drawing);
        for seg in route.points.windows(2) {
            let [a, b] = [point(seg[0]), point(seg[1])];
            assert!(
                !fit::blocks(mid_lane, a, b),
                "non-adjacent wire {ei} cut through foreign lane 1: {route:?}"
            );
        }
    }
    let pinned_start = point(drawing.edges[10].points[0]);
    if matches!(drawing.edges[10].ports.0, Side::Left | Side::Right) {
        assert!(
            (pinned_start.y - (drawing.nodes[2].y + 14.0)).abs() < 1e-6,
            "Track-2 contact must preserve anchor_y: {pinned_start:?} vs {}",
            drawing.nodes[2].y + 14.0
        );
    }
}

#[test]
fn large_swimlane_above_256_edges_keeps_a_clear_interior_handoff() {
    // The non-adjacent handoff should work even when large layouts skip convergence.
    let mut owners = vec![0, 0, 2, 2];
    let mut edges = vec![(0, 1), (2, 3), (1, 3)];
    // Add 260 parallel/chain edges in lane 2 below node 3 so total edges > 256.
    let extra_start = owners.len() as u32;
    owners.extend(std::iter::repeat_n(2_u32, 20));
    for i in 0..19_u32 {
        edges.push((extra_start + i, extra_start + i + 1));
    }
    edges.push((3, extra_start));
    // Add extra multi-edges between adjacent chain pairs in lane 2 to exceed 256 total edges cheaply.
    let mut count = edges.len();
    'fill: for i in 0..19_u32 {
        for _ in 0..15 {
            edges.push((extra_start + i, extra_start + i + 1));
            count += 1;
            if count > 260 {
                break 'fill;
            }
        }
    }
    let graph = swimlane(&owners, &edges);
    assert!(graph.edges.len() > 256);
    let drawing = layout(&graph, &orthogonal()).unwrap();
    let route = &drawing.edges[2];
    clear_nodes(route, &drawing);
    assert_eq!(route.points.len(), 3, "{route:?}");
}

#[test]
fn feedback_rails_preserve_minimum_title_width() {
    let mut graph = swimlane(
        &[0, 0, 0, 0, 1, 1],
        &[
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (2, 0),
            (1, 0),
            (4, 5),
            (1, 4),
        ],
    );
    graph.groups[0].title = Some(Size {
        width: 180.0,
        height: 20.0,
    });
    graph.groups[0].padding = crate::Insets {
        top: 28.0,
        right: 8.0,
        bottom: 8.0,
        left: 8.0,
    };
    let drawing = layout(&graph, &orthogonal()).unwrap();
    let shell = drawing.groups[0].rect;
    assert!(
        shell.width >= 180.0 + 16.0 - 1e-6,
        "titled lane shrunk below title width + padding after reserve_feedback: {shell:?}"
    );
    let title_center = drawing.groups[0].title_center.unwrap();
    assert!(
        title_center.x - 90.0 >= shell.x - 1e-6
            && title_center.x + 90.0 <= shell.x + shell.width + 1e-6,
        "title must remain contained inside lane shell: center={title_center:?}, shell={shell:?}"
    );
}

#[test]
fn direct_clear_requests_margin_when_sibling_sits_within_edge_spacing() {
    // Lane 0 has nodes 0 and 1 on rank 0 separated by spacing.node = 14, and node 2
    // centered below them on rank 1 (plus node 3 below 2 blocking the bottom apron).
    // A zero-width vertical ray up from 2 passes between 0 and 1 (7px clearance),
    // which is LESS than spacing.edge = 12px. `direct_clear` must inflate by
    // spacing.edge so margins are requested and the non-adjacent wire (2 -> 7) clears
    // both sibling nodes and the foreign middle lane 1 cleanly.
    let graph = swimlane(
        &[0, 0, 0, 0, 1, 1, 1, 2, 2, 2],
        &[
            (0, 2),
            (1, 2),
            (2, 3),
            (4, 5),
            (5, 6),
            (7, 8),
            (8, 9),
            (2, 7),
        ],
    );
    let mut options = orthogonal();
    options.spacing.node = 14.0;
    options.spacing.edge = 12.0;
    let drawing = layout(&graph, &options).unwrap();
    let route = &drawing.edges[7];
    clear_nodes(route, &drawing);
    let mid_lane = drawing.groups[1].rect;
    for seg in route.points.windows(2) {
        let [a, b] = [point(seg[0]), point(seg[1])];
        assert!(
            !fit::blocks(mid_lane, a, b),
            "wire 7 must clear foreign middle lane 1 via apron margin: {route:?}"
        );
    }
    // Verify no segment passes within `< spacing.edge` of sibling nodes 0 or 1.
    for &sib in &[0_usize, 1] {
        let expanded = Rect {
            x: drawing.nodes[sib].x - options.spacing.edge + 1e-3,
            y: drawing.nodes[sib].y - options.spacing.edge + 1e-3,
            width: drawing.nodes[sib].width + 2.0 * (options.spacing.edge - 1e-3),
            height: drawing.nodes[sib].height + 2.0 * (options.spacing.edge - 1e-3),
        };
        for seg in route.points.windows(2) {
            let [a, b] = [point(seg[0]), point(seg[1])];
            assert!(
                !fit::blocks(expanded, a, b),
                "wire 7 squeezed within spacing.edge of sibling {sib} ({:?}): {route:?}",
                drawing.nodes[sib]
            );
        }
    }
}

#[test]
fn astra_two_lane_lr_cycle_deferred_reversal_matches_final_node_ranks() {
    // Astra's 4-node 2-lane LR cycle:
    //   Lane 0: [D (0), A (1)]
    //   Lane 1: [B (2), C (3)]
    //   C -> B (wide caption), A -> B ("ok", retired cross-lane), B -> A, C -> D
    // Native `deferred: &[bool]` preserves original declaration order and weight during
    // acyclic orientation and ranking so `reversed_for_ranking` always agrees with final ranks.
    let mut graph = swimlane(&[0, 0, 1, 1], &[(3, 2), (1, 2), (2, 1), (3, 0)]);
    graph.direction = Direction::Right;
    graph.edges[0].label = Some(Size {
        width: 140.0,
        height: 18.0,
    });
    graph.edges[1].label = Some(Size {
        width: 24.0,
        height: 18.0,
    });
    let endpoints = [(3usize, 2usize), (1, 2), (2, 1), (3, 0)];
    for options in [
        Options {
            compact_ranks: true,
            ..orthogonal()
        },
        Options {
            compact_ranks: true,
            width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width: 420.0,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
                ..crate::FitWidthOptions::new(420.0)
            }),
            ..orthogonal()
        },
    ] {
        let drawing = layout(&graph, &options).unwrap();
        assert_eq!(drawing.node_ranks.len(), graph.nodes.len());
        for (ei, &(from, to)) in endpoints.iter().enumerate() {
            let route = &drawing.edges[ei];
            if route.reversed_for_ranking {
                assert!(
                    drawing.node_ranks[from] > drawing.node_ranks[to],
                    "edge {ei} ({from}->{to}) marked reversed but rank[{}]={} <= rank[{}]={}",
                    from,
                    drawing.node_ranks[from],
                    to,
                    drawing.node_ranks[to]
                );
                assert!(
                    drawing.nodes[from].center().x > drawing.nodes[to].center().x,
                    "LR reversed edge {ei} ({from}->{to}) must go right-to-left"
                );
            } else {
                assert!(
                    drawing.node_ranks[from] < drawing.node_ranks[to],
                    "edge {ei} ({from}->{to}) marked forward but rank[{}]={} >= rank[{}]={}",
                    from,
                    drawing.node_ranks[from],
                    to,
                    drawing.node_ranks[to]
                );
                assert!(
                    drawing.nodes[from].center().x < drawing.nodes[to].center().x,
                    "LR forward edge {ei} ({from}->{to}) must go left-to-right"
                );
            }
            clear_nodes(route, &drawing);
        }
    }
}

#[test]
fn sol_weighted_retired_cross_lane_edge_preserves_target_rank() {
    // Sol's weighted 3-node scenario (with lane-0 rank anchors M1..M3 occupying ranks 1..3 so
    // raw rank 1 vs raw rank 3 stays directly observable in dense `node_ranks`):
    //   A (0, lane 0) -> B (1, lane 1) weight 10 (labeled -> retired cross-lane)
    //   B (1, lane 1) -> C (2, lane 1) weight 2  (same-lane)
    //   A (0, lane 0) -> C (2, lane 1) min_rank_span 4
    //   A (0) -> M1 (3) -> M2 (4) -> M3 (5) -> C (2) in lane 0 (occupying ranks 0..=4)
    // Because `A -> B` retains its weight 10 in `Ranking::new` instead of being rewritten
    // to a zero-weight `RankConstraint`, `B` must stay pinned at rank 1 next to `M1`
    // rather than being pulled down to rank 3 next to `M3` and `C`.
    let mut graph = swimlane(
        &[0, 1, 1, 0, 0, 0],
        &[(0, 1), (1, 2), (0, 2), (0, 3), (3, 4), (4, 5), (5, 2)],
    );
    graph.edges[0].weight = 10.0;
    graph.edges[0].label = Some(Size {
        width: 36.0,
        height: 14.0,
    });
    graph.edges[1].weight = 2.0;
    graph.edges[2].min_rank_span = 4;
    let base = Options {
        rank_policy: crate::RankPolicy::BoundedNetworkSimplex { max_pivots: 64 },
        ..orthogonal()
    };
    let unretired = layout(&graph, &base).unwrap();
    assert_eq!(unretired.node_ranks[0], 0);
    assert_eq!(
        unretired.node_ranks[1], unretired.node_ranks[3],
        "unretired baseline must align B with rank-1 anchor M1: {:?}",
        unretired.node_ranks
    );
    for options in [
        Options {
            compact_ranks: true,
            ..base
        },
        Options {
            compact_ranks: true,
            width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width: 240.0,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
                ..crate::FitWidthOptions::new(240.0)
            }),
            ..base
        },
    ] {
        let drawing = layout(&graph, &options).unwrap();
        assert_eq!(
            drawing.node_ranks[0], 0,
            "A must stay at rank 0: {:?}",
            drawing.node_ranks
        );
        assert_eq!(
            drawing.node_ranks[1], 1,
            "retired weighted edge A->B (w=10) must keep B at rank 1 instead of pulling toward C: {:?}",
            drawing.node_ranks
        );
        assert_eq!(
            drawing.node_ranks[1], drawing.node_ranks[3],
            "B must share rank 1 with M1, not drop to M3 (rank {}): {:?}",
            drawing.node_ranks[5], drawing.node_ranks
        );
        assert!(
            drawing.node_ranks[2] > drawing.node_ranks[5],
            "C must remain strictly below M3: {:?}",
            drawing.node_ranks
        );
        assert!(drawing.edges[0].label_center.is_some());
        for route in &drawing.edges {
            clear_nodes(route, &drawing);
        }
    }
}

#[test]
fn s43_style_fit_width_is_monotone_across_700_1000_and_natural() {
    // S43-style 4-lane LR swimlane with labeled cross-lane handoffs and non-adjacent returns.
    // Typed `PendingCandidate { width_floor }` vs `CompletedFrame { actual_width }` prevents
    // uncompacted `raw_width` from beating or pruning completed candidates, keeping widths
    // monotone: FitWidth(700) <= FitWidth(1000) <= Natural.
    let mut graph = Graph {
        direction: Direction::Right,
        groups: [
            Size {
                width: 22.0,
                height: 128.0,
            },
            Size {
                width: 22.0,
                height: 140.0,
            },
            Size {
                width: 22.0,
                height: 124.0,
            },
            Size {
                width: 22.0,
                height: 160.0,
            },
        ]
        .into_iter()
        .enumerate()
        .map(|(i, title)| {
            let mut g = GroupSpec::new(i as u32);
            g.padding = crate::Insets {
                top: 8.0,
                right: 8.0,
                bottom: 8.0,
                left: 8.0,
            };
            g.title = Some(title);
            g
        })
        .collect(),
        lane_order: [0, 1, 2, 3].map(GroupId).into(),
        nodes: [
            (0, 152.0, 41.0),
            (0, 152.0, 56.4),
            (0, 152.0, 56.4),
            (1, 167.0, 167.0),
            (1, 152.0, 41.0),
            (2, 152.0, 41.0),
            (2, 152.0, 56.4),
            (3, 152.0, 41.0),
            (3, 144.0, 68.0),
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, (lane, width, height))| {
            let mut n = NodeSpec::new(Size { width, height }, seq as u32);
            n.parent = Some(GroupId(lane));
            n
        })
        .collect(),
        edges: [
            (0, 3, 96.0),
            (3, 4, 58.0),
            (3, 5, 86.0),
            (3, 6, 62.0),
            (5, 1, 74.0),
            (1, 5, 64.0),
            (5, 7, 66.0),
            (4, 7, 78.0),
            (7, 8, 48.0),
            (7, 2, 44.0),
            (6, 2, 44.0),
        ]
        .into_iter()
        .map(|(s, t, w)| {
            let mut e = EdgeSpec::new(NodeId(s).into(), NodeId(t).into());
            e.label = Some(Size {
                width: w,
                height: 18.0,
            });
            e.end_marker = MarkerMetrics {
                length: 6.0,
                width: 8.0,
            };
            e
        })
        .collect(),
        ..Graph::default()
    };
    graph.nodes[3].contour = crate::ShapeContourHint::Diamond;
    let mut base = Options::default();
    base.spacing.node = 50.0;
    base.spacing.rank = 50.0;
    let natural = layout(&graph, &base).unwrap();
    let fit = |max_width: f64| {
        layout(
            &graph,
            &Options {
                width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
                    max_width,
                    allow_turn: true,
                    turn_breakpoint: 1200.0,
                    fold_wide_ranks: true,
                    ..crate::FitWidthOptions::new(max_width)
                }),
                ..base
            },
        )
        .unwrap()
    };
    let w1000 = fit(1000.0);
    let w700 = fit(700.0);
    assert!(
        w700.bounds.width <= w1000.bounds.width + 1e-6,
        "FitWidth(700) widened past FitWidth(1000): {} > {}",
        w700.bounds.width,
        w1000.bounds.width
    );
    assert!(
        w1000.bounds.width <= natural.bounds.width + 1e-6,
        "FitWidth(1000) widened past Natural: {} > {}",
        w1000.bounds.width,
        natural.bounds.width
    );
}

#[test]
fn three_lane_td_fit_width_420_never_exceeds_natural() {
    let mut graph = swimlane(
        &[0, 0, 1, 1, 2, 2],
        &[(0, 1), (2, 3), (4, 5), (0, 3), (3, 4), (5, 1), (1, 4)],
    );
    graph.direction = Direction::Down;
    for node in &mut graph.nodes {
        node.size = Size {
            width: 112.0,
            height: 42.0,
        };
    }
    for group in &mut graph.groups {
        group.padding = crate::Insets {
            top: 8.0,
            right: 8.0,
            bottom: 8.0,
            left: 8.0,
        };
        group.title = Some(Size {
            width: 84.0,
            height: 20.0,
        });
    }
    for edge in &mut graph.edges[3..] {
        edge.label = Some(Size {
            width: 56.0,
            height: 18.0,
        });
        edge.end_marker = MarkerMetrics {
            length: 6.0,
            width: 8.0,
        };
    }
    let mut base = Options::default();
    base.spacing.node = 50.0;
    base.spacing.rank = 50.0;
    let natural = layout(&graph, &base).unwrap();
    let fitted = layout(
        &graph,
        &Options {
            width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width: 420.0,
                allow_turn: true,
                turn_breakpoint: 640.0,
                fold_wide_ranks: true,
                ..crate::FitWidthOptions::new(420.0)
            }),
            ..base
        },
    )
    .unwrap();
    assert!(
        natural.bounds.width > 420.0,
        "test fixture should overflow 420px in Natural: {}",
        natural.bounds.width
    );
    assert!(
        fitted.bounds.width <= natural.bounds.width + 1e-6,
        "3-lane TD FitWidth(420) widened past Natural: {} > {}",
        fitted.bounds.width,
        natural.bounds.width
    );
}

#[test]
fn apron_exit_slots_clear_earlier_label_ink_in_each_flow_direction() {
    use super::scene::{LaneScene, Paint};
    use crate::geom::Bounds;

    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let graph = Graph::default();
    let spacing = crate::Spacing::default();
    for direction in DIRECTIONS {
        let axes = Axes::new(direction);
        let mut scene = LaneScene::for_test(&graph, &[], &spacing, 2, &[], &mut work).unwrap();
        let plate = Bounds::between(axes.physical(20.0, 85.0), axes.physical(80.0, 105.0));
        let _ = scene
            .replace_wire(0, [(plate, Paint::Box)], &mut work)
            .unwrap();

        let tracks = scene
            .free_shaft_tracks(axes, ([0.0, 100.0], [40.0, 140.0]), 1, [0, 1], &mut work)
            .unwrap();
        assert_eq!(
            tracks,
            [[0.0, 20.0_f64.next_down()], [80.0_f64.next_up(), 100.0]]
        );
    }
}

#[test]
fn lane_scene_checks_thick_parallel_clearance_against_ranked_and_live_shafts() {
    use super::scene::{LaneScene, Paint};
    use crate::geom::Bounds;

    let mut graph = swimlane(&[0, 1], &[(0, 1), (0, 1)]);
    for edge in &mut graph.edges {
        edge.shaft_width = 50.0;
    }
    let spacing = crate::Spacing::default();
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let shaft = |y| [Point { x: 10.0, y }, Point { x: 100.0, y }];
    let [start, end] = shaft(0.0);
    let mut scene =
        LaneScene::for_test(&graph, &[], &spacing, 2, &[(0, start, end)], &mut work).unwrap();
    let probe = |scene: &LaneScene<'_>, y, work: &mut Work<'_>| {
        let [a, b] = shaft(y);
        scene
            .segment_clearance(a, b, 1, [usize::MAX; 2], [None; 2], work)
            .unwrap()
    };
    let assert_clearance = |scene: &LaneScene<'_>, y, work: &mut Work<'_>| {
        assert_eq!(probe(scene, y + 8.0, work), None);
        assert_eq!(probe(scene, y + 56.0, work), None);
        assert_eq!(probe(scene, y + 57.0, work), Some(0));
    };
    assert_clearance(&scene, 0.0, &mut work);
    let [start, end] = shaft(200.0);
    let occupied = (
        Bounds::between(start, end),
        Paint::segment(start, end, [None; 2], 25.0),
    );
    let _ = scene.replace_wire(0, [occupied], &mut work).unwrap();
    assert_eq!(probe(&scene, 8.0, &mut work), Some(0));
    assert_clearance(&scene, 200.0, &mut work);
    let axes = Axes::new(Direction::Right);
    let tracks = scene
        .free_shaft_tracks(axes, ([100.0, 300.0], [10.0, 100.0]), 1, [0, 1], &mut work)
        .unwrap();
    assert_eq!(
        tracks,
        [[100.0, 143.0_f64.next_down()], [257.0_f64.next_up(), 300.0]]
    );
}

#[test]
fn lane_scene_keeps_studio_parallel_spacing_at_eight_and_three_quarters() {
    use super::scene::LaneScene;

    let mut graph = swimlane(&[0, 1], &[(0, 1), (0, 1)]);
    for edge in &mut graph.edges {
        edge.shaft_width = 1.75;
    }
    let spacing = crate::Spacing::default();
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let track = |y| [Point { x: 0.0, y }, Point { x: 100.0, y }];
    let [from, to] = track(0.0);
    let scene = LaneScene::for_test(&graph, &[], &spacing, 2, &[(0, from, to)], &mut work).unwrap();
    for (y, expected) in [(8.75_f64.next_down(), None), (8.75, Some(0))] {
        let [from, to] = track(y);
        assert_eq!(
            scene
                .segment_clearance(from, to, 1, [usize::MAX; 2], [None; 2], &mut work)
                .unwrap(),
            expected,
        );
    }
}

#[test]
fn lane_scene_blocks_label_ink_overlapping_a_ranked_diagonal_stroke() {
    use super::scene::LaneScene;
    use crate::geom::Bounds;

    let mut graph = swimlane(&[0, 1], &[(0, 1)]);
    graph.edges[0].shaft_width = 50.0;
    let spacing = crate::Spacing::default();
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);
    let scene = LaneScene::for_test(
        &graph,
        &[],
        &spacing,
        1,
        &[(0, Point::default(), Point { x: 100.0, y: 100.0 })],
        &mut work,
    )
    .unwrap();
    let ink = Bounds {
        x: [16.0, 20.0],
        y: [-12.0, -8.0],
    };
    assert!(!scene.strict_clear(ink, &[], |_| false, &mut work).unwrap());
}

#[test]
fn apron_gate_table_preserves_declarative_priority_and_classifications() {
    use super::apron::{APRON_GATES, GateKind, GatePass, GateSide};

    let base_gates: Vec<_> = APRON_GATES
        .iter()
        .copied()
        .filter(|g| g.is_base())
        .collect();
    assert_eq!(base_gates.len(), 3);
    assert_eq!(base_gates[0].side, GateSide::EndWall);
    assert_eq!(base_gates[0].kind, GateKind::DirectEndCenter);
    assert_eq!(base_gates[1].side, GateSide::LaneBefore);
    assert_eq!(base_gates[1].kind, GateKind::LateralOuterCenter);
    assert_eq!(base_gates[2].side, GateSide::LaneAfter);
    assert_eq!(base_gates[2].kind, GateKind::LateralOuterCenter);

    // Priority rank must be non-decreasing across the table:
    // EndWall (0) -> LateralOuter (1) -> LateralInner (2).
    let mut prev_tier = 0usize;
    for gate in APRON_GATES {
        let tier = if !gate.is_lateral() {
            assert!(!gate.uses_inner_track());
            assert!(gate.lateral_inset_factor().is_none());
            0
        } else if !gate.uses_inner_track() {
            assert_eq!(gate.lateral_inset_factor(), Some(0.5));
            1
        } else {
            assert_eq!(gate.lateral_inset_factor(), Some(1.02));
            assert_eq!(gate.pass, GatePass::Retry);
            2
        };
        assert!(
            tier >= prev_tier,
            "APRON_GATES priority tier regressed at {gate:?}: {tier} < {prev_tier}"
        );
        prev_tier = tier;
    }
}

#[test]
fn lane_scene_incremental_replace_and_rollback_handles_chunked_live_bvh() {
    use super::scene::{LaneScene, Paint};
    use crate::geom::Bounds;

    let graph = Graph::default();
    let spacing = crate::Spacing::default();
    let nodes = [
        Rect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 20.0,
        },
        Rect {
            x: 200.0,
            y: 0.0,
            width: 40.0,
            height: 20.0,
        },
    ];
    let base_y = 60.0;
    let moved_y = 140.0;
    let mut control = crate::NoopWorkControl;
    let mut work = Work::new(&mut control);

    let mut scene = LaneScene::for_test(
        &graph,
        &nodes,
        &spacing,
        3,
        &[(
            0,
            Point { x: 20.0, y: base_y },
            Point {
                x: 220.0,
                y: base_y,
            },
        )],
        &mut work,
    )
    .unwrap();

    let probe = |scene: &LaneScene<'_>, y: f64, work: &mut Work<'_>| {
        let a = Point { x: 40.0, y };
        let b = Point { x: 200.0, y };
        scene
            .segment_clearance(a, b, 2, [usize::MAX; 2], [None, None], work)
            .unwrap()
            .is_some()
    };

    // Initially base wire 0 blocks `base_y` and leaves `moved_y` clear.
    assert!(!probe(&scene, base_y, &mut work));
    assert!(probe(&scene, moved_y, &mut work));

    // Replacing wire 0 supersedes its base footprint atomically.
    let snap0 = scene
        .replace_wire(
            0,
            [(
                Bounds::between(
                    Point {
                        x: 20.0,
                        y: moved_y,
                    },
                    Point {
                        x: 220.0,
                        y: moved_y,
                    },
                ),
                Paint::segment(
                    Point {
                        x: 20.0,
                        y: moved_y,
                    },
                    Point {
                        x: 220.0,
                        y: moved_y,
                    },
                    [None, None],
                    0.0,
                ),
            )],
            &mut work,
        )
        .unwrap();
    assert!(scene.is_wire_live(0));
    assert!(probe(&scene, base_y, &mut work));
    assert!(!probe(&scene, moved_y, &mut work));

    // Replace wire 1 with 80 footprints (> LIVE_CHUNK_SIZE=64) to exercise chunked live BVH
    // freezing, querying, and rollback.
    let chunk_y = 300.0;
    let mark = scene.live_mark();
    let many_fps = (0..80).map(|i| {
        let y = chunk_y + i as f64 * 20.0;
        let a = Point { x: 20.0, y };
        let b = Point { x: 220.0, y };
        (
            Bounds::between(a, b),
            Paint::segment(a, b, [None, None], 0.0),
        )
    });
    let snap1 = scene.replace_wire(1, many_fps, &mut work).unwrap();
    assert!(!probe(&scene, chunk_y, &mut work));
    assert!(!probe(&scene, chunk_y + 79.0 * 20.0, &mut work));
    let since_blocked = !scene
        .live_clearance_since(
            mark,
            (
                Bounds::between(
                    Point {
                        x: 40.0,
                        y: chunk_y,
                    },
                    Point {
                        x: 200.0,
                        y: chunk_y,
                    },
                ),
                Paint::segment(
                    Point {
                        x: 40.0,
                        y: chunk_y,
                    },
                    Point {
                        x: 200.0,
                        y: chunk_y,
                    },
                    [None, None],
                    0.0,
                ),
            ),
            2,
            &mut work,
        )
        .unwrap();
    assert!(since_blocked);

    // Rolling back wire 1 clears the frozen chunk and tail completely.
    scene.rollback(snap1);
    assert!(!scene.is_wire_live(1));
    assert!(probe(&scene, chunk_y, &mut work));
    assert!(probe(&scene, chunk_y + 79.0 * 20.0, &mut work));

    // Rolling back wire 0 restores its original base footprint.
    scene.rollback(snap0);
    assert!(!scene.is_wire_live(0));
    assert!(!probe(&scene, base_y, &mut work));
    assert!(probe(&scene, moved_y, &mut work));
}

#[test]
fn lane_scene_replace_wire_is_atomic_on_error_and_scales_logarithmically() {
    use super::scene::{LaneScene, Paint};
    use crate::geom::Bounds;
    use crate::{WorkControl, WorkError};

    struct Meter {
        used: u64,
        limit: Option<u64>,
    }
    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            let next = self.used.saturating_add(units);
            if self.limit.is_some_and(|limit| next > limit) {
                return Err(WorkError::Interrupted);
            }
            self.used = next;
            Ok(())
        }
    }

    let graph = Graph::default();
    let spacing = crate::Spacing::default();
    let nodes = [Rect {
        x: 0.0,
        y: 0.0,
        width: 40.0,
        height: 20.0,
    }];
    let wire_count = 300usize;
    let mut setup_control = crate::NoopWorkControl;
    let mut setup_work = Work::new(&mut setup_control);
    let mut scene =
        LaneScene::for_test(&graph, &nodes, &spacing, wire_count, &[], &mut setup_work).unwrap();

    // Part 1: Interrupted `replace_wire` leaves `live` length and wire generation untouched,
    // both when `size_hint().0 == 0` (`from_fn`) and when `size_hint().0 > 0`.
    let before_len = scene.live_len();
    let mut unhinted_idx = 0usize;
    let unhinted_fps = std::iter::from_fn(|| {
        if unhinted_idx >= 10 {
            return None;
        }
        let i = unhinted_idx;
        unhinted_idx += 1;
        let a = Point {
            x: 100.0,
            y: i as f64 * 20.0,
        };
        let b = Point {
            x: 200.0,
            y: i as f64 * 20.0,
        };
        Some((
            Bounds::between(a, b),
            Paint::segment(a, b, [None, None], 0.0),
        ))
    });
    let mut tight = Meter {
        used: 0,
        limit: Some(3),
    };
    let mut tight_work = Work::new(&mut tight);
    assert!(matches!(
        scene.replace_wire(0, unhinted_fps, &mut tight_work),
        Err(LayoutError::Work(WorkError::Interrupted))
    ));
    assert_eq!(
        scene.live_len(),
        before_len,
        "interrupted unhinted replace_wire must not leave partial footprints in scene.live"
    );
    assert!(!scene.is_wire_live(0));

    let hinted_fps = (0..10).map(|i| {
        let a = Point {
            x: 100.0,
            y: i as f64 * 20.0,
        };
        let b = Point {
            x: 200.0,
            y: i as f64 * 20.0,
        };
        (
            Bounds::between(a, b),
            Paint::segment(a, b, [None, None], 0.0),
        )
    });
    let mut tight2 = Meter {
        used: 0,
        limit: Some(3),
    };
    let mut tight_work2 = Work::new(&mut tight2);
    assert!(matches!(
        scene.replace_wire(0, hinted_fps, &mut tight_work2),
        Err(LayoutError::Work(WorkError::Interrupted))
    ));
    assert_eq!(
        scene.live_len(),
        before_len,
        "interrupted hinted replace_wire must not leave partial footprints in scene.live"
    );
    assert!(!scene.is_wire_live(0));

    // Part 2: Committing 256 disjoint wires (16 footprints each = 4,096 footprints = 64 chunks)
    // collapses into a single binary-counter BVH tree (`live_tree_count <= log2(chunks) + 1`),
    // keeping disjoint clearance queries O(log R) instead of O(R) linear chunk scans.
    let mut snapshots = Vec::new();
    for wire_id in 0..256usize {
        let fps = (0..16).map(|k| {
            let y = 100.0 + (wire_id * 16 + k) as f64 * 20.0;
            let a = Point { x: 100.0, y };
            let b = Point { x: 200.0, y };
            (
                Bounds::between(a, b),
                Paint::segment(a, b, [None, None], 0.0),
            )
        });
        let snap = scene.replace_wire(wire_id, fps, &mut setup_work).unwrap();
        snapshots.push(snap);
        assert!(
            scene.live_tree_count() <= 8,
            "binary-counter forest exceeded O(log R) trees at wire {wire_id}: {}",
            scene.live_tree_count()
        );
    }
    assert_eq!(
        scene.live_tree_count(),
        1,
        "64 chunks = 2^6 should form 1 tree"
    );

    // Probe far away from all 4,096 committed footprints: visits only O(1) root node!
    let mut probe_meter = Meter {
        used: 0,
        limit: None,
    };
    {
        let mut probe_work = Work::new(&mut probe_meter);
        let far_a = Point {
            x: 10_000.0,
            y: 0.0,
        };
        let far_b = Point {
            x: 10_100.0,
            y: 0.0,
        };
        let clear = scene
            .segment_clearance(
                far_a,
                far_b,
                299,
                [usize::MAX; 2],
                [None, None],
                &mut probe_work,
            )
            .unwrap();
        assert_eq!(clear, Some(0));
        probe_work.finish().unwrap();
    }
    assert!(
        probe_meter.used <= 16,
        "disjoint probe against 4,096 footprints should visit O(log R) nodes, used {} units",
        probe_meter.used
    );

    // Probe directly on a committed wire (wire 128, footprint 7) still detects the collision.
    let hit_y = 100.0 + (128 * 16 + 7) as f64 * 20.0;
    let hit_a = Point { x: 120.0, y: hit_y };
    let hit_b = Point { x: 180.0, y: hit_y };
    let blocked = scene
        .segment_clearance(
            hit_a,
            hit_b,
            299,
            [usize::MAX; 2],
            [None, None],
            &mut setup_work,
        )
        .unwrap();
    assert_eq!(blocked, None);

    // Rollback across a power-of-two merge boundary (64 -> 63 chunks) restores exact prior trees.
    let last_snap = snapshots.pop().unwrap();
    scene.rollback(last_snap);
    assert_eq!(
        scene.live_tree_count(),
        6,
        "63 chunks = 0b111111 should restore 6 trees"
    );
    assert!(!scene.is_wire_live(255));
    assert!(scene.is_wire_live(254));
    let still_blocked = scene
        .segment_clearance(
            hit_a,
            hit_b,
            299,
            [usize::MAX; 2],
            [None, None],
            &mut setup_work,
        )
        .unwrap();
    assert_eq!(still_blocked, None);
}
