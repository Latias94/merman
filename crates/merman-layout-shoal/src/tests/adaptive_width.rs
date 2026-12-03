use crate::ComponentPacking;
use crate::{
    Axis, Direction, EdgeSpec, Endpoint, Graph, GroupId, GroupSpec, Insets, KnotKind, LayoutError,
    LayoutGeometry, LayoutOutput, LayoutScratch, MarkerMetrics, NodeId, NodeSpec, Options,
    OrderHint, PackingPolicy, PortSideHint, Rect, RoutePoint, RoutingStyle, Side, Size,
    WidthPolicy, WorkControl, WorkError, layout, layout_geometry_with_control, layout_with_control,
};

fn size(width: f64, height: f64) -> Size {
    Size { width, height }
}

fn graph(count: u32, measured: Size) -> Graph {
    let mut graph = Graph::default();
    graph.nodes = (0..count)
        .map(|sequence| NodeSpec::new(measured, sequence))
        .collect();
    graph
}

fn edge(from: u32, to: u32) -> EdgeSpec {
    EdgeSpec::new(NodeId(from).into(), NodeId(to).into())
}

fn fit(max_width: f64, allow_turn: bool, fold_wide_ranks: bool) -> WidthPolicy {
    WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width,
        allow_turn,
        turn_breakpoint: 640.0,
        fold_wide_ranks,
        ..crate::FitWidthOptions::new(max_width)
    })
}

#[test]
fn connected_components_wrap_before_spacing_changes() {
    let mut graph = graph(4, size(70.0, 40.0));
    graph.edges = vec![edge(1, 0), edge(3, 2)];
    graph.nodes[0].seq = 3;
    graph.nodes[3].seq = 0;
    let mut options = Options::default();
    options.packing = PackingPolicy::Strip;
    let natural = layout(&graph, &options).unwrap();
    assert!(natural.bounds.width > 100.0);

    options.width_policy = fit(100.0, false, false);
    let fitted = layout(&graph, &options).unwrap();
    assert_eq!(fitted.bounds.width, 70.0);
    assert_eq!(
        fitted.nodes[0].y - fitted.nodes[1].y,
        40.0 + options.spacing.rank
    );
    assert_eq!(
        fitted.nodes[2].y - fitted.nodes[3].y,
        40.0 + options.spacing.rank
    );
    assert!(fitted.node_ranks.is_empty());

    options.capture_node_ranks = true;
    let mut ranked = layout(&graph, &options).unwrap();
    assert_eq!(ranked.node_ranks, [1, 0, 1, 0]);
    ranked.node_ranks.clear();
    assert_eq!(ranked, fitted);
}

#[test]
fn compaction_scales_spacing_and_only_the_plain_part_of_group_padding() {
    let mut fork = graph(3, size(100.0, 40.0));
    fork.edges = vec![edge(0, 1), edge(0, 2)];
    let mut options = Options::default();
    options.width_policy = fit(230.0, false, false);
    let compact = layout(&fork, &options).unwrap();
    assert_eq!(
        compact.bounds,
        size(
            200.0 + options.spacing.node * 0.5,
            80.0 + options.spacing.rank * 0.75
        )
    );
    assert_eq!(
        compact.nodes[1].y - compact.nodes[0].y,
        40.0 + options.spacing.rank * 0.75
    );

    let mut grouped = graph(1, size(100.0, 40.0));
    let mut group = GroupSpec::new(0);
    group.title = Some(size(80.0, 30.0));
    group.padding = Insets {
        top: 50.0,
        right: 40.0,
        bottom: 20.0,
        left: 40.0,
    };
    grouped.groups.push(group);
    grouped.nodes[0].parent = Some(GroupId(0));
    options.width_policy = fit(160.0, false, false);
    let compact = layout(&grouped, &options).unwrap();
    assert_eq!(compact.bounds, size(148.0, 94.0));
    assert_eq!(compact.nodes[0].y, 30.0 + 20.0 * 0.6);
    assert_eq!(compact.groups[0].title_center.unwrap().y, 21.0);
}

#[test]
fn narrow_horizontal_flow_turns_without_rotating_boxes_or_physical_ports() {
    for direction in [Direction::Right, Direction::Left] {
        let mut graph = graph(4, size(140.0, 36.0));
        graph.direction = direction;
        graph.edges = vec![edge(0, 1), edge(1, 2), edge(2, 3)];
        graph.edges[0].source_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset: 22.0,
        };
        graph.edges[0].target_port = PortSideHint::FixedOffset {
            side: Side::Top,
            offset: -16.0,
        };
        let mut options = Options::default();
        options.width_policy = fit(240.0, true, false);
        let drawing = layout(&graph, &options).unwrap();
        assert_eq!(drawing.direction, Direction::Down);
        assert!(drawing.bounds.width <= 240.0);
        assert!(
            drawing
                .nodes
                .iter()
                .all(|node| { (node.width, node.height) == (140.0, 36.0) })
        );
        let edge = &drawing.edges[0];
        assert_eq!(edge.ports, (Side::Bottom, Side::Top));
        assert_eq!(edge.points[0].x, drawing.nodes[0].center().x + 22.0);
        assert_eq!(
            edge.points.last().unwrap().x,
            drawing.nodes[1].center().x - 16.0
        );

        options.width_policy = fit(240.0, false, false);
        let unturned = layout(&graph, &options).unwrap();
        assert_eq!(unturned.direction, direction);
        assert!(unturned.bounds.width > 240.0);

        options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 240.0,
            allow_turn: true,
            turn_breakpoint: 240.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(240.0)
        });
        assert_eq!(layout(&graph, &options).unwrap(), unturned);
    }
}

#[test]
fn flat_width_floor_uses_the_same_measurements_as_natural_placement() {
    let mut graph = graph(4, size(12.0, 160.0));
    graph.direction = Direction::Right;
    graph.edges = vec![edge(0, 1), edge(1, 2), edge(2, 3)];
    for node in &mut graph.nodes {
        node.flow_relative_axis = Some(Axis::Vertical);
    }
    let mut options = Options::default();
    options.spacing.rank = 12.0;
    let natural = layout(&graph, &options).unwrap();
    assert!(natural.bounds.width < 160.0);
    options.width_policy = fit(natural.bounds.width + 1.0, true, false);
    assert_eq!(layout(&graph, &options).unwrap(), natural);
}

#[test]
fn horizontal_turn_preserves_explicit_crossed_group_direction_and_stitches() {
    let mut graph = graph(7, size(120.0, 36.0));
    graph.direction = Direction::Left;
    for node in &mut graph.nodes[..2] {
        node.parent = Some(GroupId(0));
    }
    let mut group = GroupSpec::new(0);
    group.direction = Some(Direction::Up);
    group.padding = Insets {
        top: 12.0,
        right: 12.0,
        bottom: 12.0,
        left: 12.0,
    };
    graph.groups.push(group);
    graph.edges = (0..6).map(|from| edge(from, from + 1)).collect();
    let mut options = Options::default();
    options.width_policy = fit(415.0, true, false);
    let turned = layout(&graph, &options).unwrap();
    assert_eq!(turned.direction, Direction::Down);
    assert_eq!(turned.groups[0].effective_direction, Direction::Up);
    assert!(turned.nodes[0].y > turned.nodes[1].y);
    assert_eq!(turned.border_stitches.len(), 1);
    let stitch = turned.border_stitches[0];
    let knot = turned.edges[stitch.edge.0 as usize].points[stitch.point as usize];
    let group = turned.groups[0].rect;
    assert!((group.x..=group.x + group.width).contains(&knot.x));
    assert_eq!(knot.y, group.y + group.height);
}

#[test]
fn horizontal_turn_uses_the_measured_perpendicular_port_span() {
    let mut graph = graph(6, size(96.0, 60.0));
    graph.direction = Direction::Right;
    graph.nodes[0].port_span = Some(48.0);
    graph.nodes[0].perpendicular_port_span = Some(0.0);
    graph.edges = vec![
        edge(0, 1),
        edge(0, 2),
        edge(1, 3),
        edge(2, 3),
        edge(3, 4),
        edge(4, 5),
    ];
    let mut options = Options::default();
    options.width_policy = fit(450.0, true, false);
    let turned = layout(&graph, &options).unwrap();
    assert_eq!(turned.direction, Direction::Down);
    for edge in &turned.edges[..2] {
        assert_eq!(edge.ports.0, Side::Bottom);
        assert_eq!(edge.points[0].x, turned.nodes[0].center().x);
    }
}

#[test]
fn horizontal_turn_rotates_flow_relative_bars_and_keeps_their_ports_apart() {
    let mut graph = graph(6, size(96.0, 60.0));
    graph.direction = Direction::Right;
    for id in [0, 3] {
        let bar = &mut graph.nodes[id];
        bar.size = size(4.0, 72.0);
        bar.flow_relative_axis = Some(Axis::Horizontal);
        bar.port_span = Some(48.0);
        bar.perpendicular_port_span = Some(0.0);
    }
    graph.edges = vec![
        edge(0, 1),
        edge(0, 2),
        edge(1, 3),
        edge(2, 3),
        edge(3, 4),
        edge(4, 5),
    ];
    let mut options = Options::default();
    options.width_policy = fit(400.0, true, false);
    let turned = layout(&graph, &options).unwrap();
    assert_eq!(turned.direction, Direction::Down);
    assert_eq!((turned.nodes[0].width, turned.nodes[0].height), (72.0, 4.0));
    assert_eq!(
        (turned.nodes[1].width, turned.nodes[1].height),
        (96.0, 60.0)
    );
    assert_eq!((turned.nodes[3].width, turned.nodes[3].height), (72.0, 4.0));
    assert_eq!(turned.edges[0].ports.0, Side::Bottom);
    assert_eq!(turned.edges[1].ports.0, Side::Bottom);
    assert!((turned.edges[0].points[0].x - turned.edges[1].points[0].x).abs() >= 16.0);
    assert_eq!(turned.edges[2].ports.1, Side::Top);
    assert_eq!(turned.edges[3].ports.1, Side::Top);
    let first = turned.edges[2].points.last().unwrap();
    let second = turned.edges[3].points.last().unwrap();
    assert!((first.x - second.x).abs() >= 16.0);
}

fn enters(rect: Rect, from: RoutePoint, to: RoutePoint) -> bool {
    let (mut near, mut far) = (0.0_f64, 1.0_f64);
    for (start, end, low, high) in [
        (from.x, to.x, rect.x, rect.x + rect.width),
        (from.y, to.y, rect.y, rect.y + rect.height),
    ] {
        let (low, high) = (low + 1e-8, high - 1e-8);
        if start == end {
            if start <= low || start >= high {
                return false;
            }
        } else {
            let first = (low - start) / (end - start);
            let last = (high - start) / (end - start);
            near = near.max(first.min(last));
            far = far.min(first.max(last));
        }
    }
    near < far
}

fn overlaps(left: Rect, right: Rect) -> bool {
    left.x.max(right.x) + 1e-8 < (left.x + left.width).min(right.x + right.width)
        && left.y.max(right.y) + 1e-8 < (left.y + left.height).min(right.y + right.height)
}

fn marker_rect(contact: RoutePoint, side: Side, marker: MarkerMetrics) -> Rect {
    match side {
        Side::Top | Side::Bottom => Rect {
            x: contact.x - marker.width * 0.5,
            y: if side == Side::Top {
                contact.y - marker.length
            } else {
                contact.y
            },
            width: marker.width,
            height: marker.length,
        },
        Side::Left | Side::Right => Rect {
            x: if side == Side::Left {
                contact.x - marker.length
            } else {
                contact.x
            },
            y: contact.y - marker.width * 0.5,
            width: marker.length,
            height: marker.width,
        },
    }
}

fn check_boxes_and_markers(graph: &Graph, drawing: &LayoutOutput) {
    for (index, &node) in drawing.nodes.iter().enumerate() {
        assert!(
            drawing.nodes[..index]
                .iter()
                .all(|&other| !overlaps(node, other))
        );
    }
    for (index, (spec, route)) in graph.edges.iter().zip(&drawing.edges).enumerate() {
        let [Endpoint::Node(start), Endpoint::Node(end)] = [spec.source, spec.target] else {
            unreachable!();
        };
        let markers = [
            marker_rect(route.points[0], route.ports.0, spec.start_marker),
            marker_rect(
                *route.points.last().unwrap(),
                route.ports.1,
                spec.end_marker,
            ),
        ];
        for (id, &node) in drawing.nodes.iter().enumerate() {
            assert!(
                route
                    .points
                    .windows(2)
                    .all(|leg| !enters(node, leg[0], leg[1])),
                "route {index} enters node {id}"
            );
            if id != start.0 as usize && id != end.0 as usize {
                assert!(
                    markers
                        .into_iter()
                        .all(|footprint| !overlaps(footprint, node)),
                    "marker of route {index} overlaps node {id}"
                );
            }
        }
    }
}

fn wide_marker_components() -> Graph {
    let mut graph = graph(3, size(40.0, 30.0));
    graph.nodes[2].size.height = 100.0;
    let mut relation = edge(0, 1);
    relation.start_marker = MarkerMetrics {
        width: 180.0,
        length: 12.0,
    };
    graph.edges.push(relation);
    graph
}

#[test]
fn fit_width_wraps_an_isolate_clear_of_a_wide_start_marker() {
    let graph = wide_marker_components();
    let mut options = Options::default();
    options.packing_override = Some(ComponentPacking::FitWidth { max_width: 140.0 });
    let legacy = layout(&graph, &options).unwrap();
    assert_eq!(legacy.bounds.width, 130.0);
    assert_eq!(legacy.nodes[2].x, 90.0);

    options.width_policy = fit(140.0, false, false);
    let fitted = layout(&graph, &options).unwrap();
    let route = &fitted.edges[0];
    let marker = marker_rect(route.points[0], route.ports.0, graph.edges[0].start_marker);
    assert_eq!(
        fitted.bounds.width, 180.0,
        "{marker:?}, {:?}",
        fitted.nodes[2]
    );
    assert_eq!(marker.x, 0.0);
    assert!(!overlaps(marker, fitted.nodes[2]));
    check_boxes_and_markers(&graph, &fitted);
}

#[test]
fn fit_width_includes_the_physical_marker_envelope_in_a_compound_tile() {
    let mut graph = wide_marker_components();
    graph.groups.push(GroupSpec::new(0));
    for node in &mut graph.nodes[..2] {
        node.parent = Some(GroupId(0));
    }
    let mut options = Options::default();
    options.width_policy = fit(140.0, false, false);
    let drawing = layout(&graph, &options).unwrap();
    let route = &drawing.edges[0];
    let marker = marker_rect(route.points[0], route.ports.0, graph.edges[0].start_marker);
    let group = drawing.groups[0].rect;
    assert_eq!(drawing.bounds.width, 180.0, "{marker:?}, {group:?}");
    assert_eq!((group.x, group.width), (0.0, 180.0));
    assert_eq!(marker.x, group.x);
    assert!(!overlaps(marker, drawing.nodes[2]));
}

#[test]
fn folded_width_reports_the_wide_marker_at_the_shared_hub() {
    let mut graph = graph(13, size(90.0, 40.0));
    graph.edges = (1..13)
        .map(|leaf| {
            let mut relation = edge(leaf, 0);
            relation.end_marker = MarkerMetrics {
                width: 500.0,
                length: 12.0,
            };
            relation
        })
        .collect();
    let mut options = Options::default();
    options.width_policy = fit(425.0, false, true);
    let drawing = layout(&graph, &options).unwrap();
    assert!(
        drawing.nodes[1..]
            .windows(2)
            .any(|row| row[0].y != row[1].y)
    );
    assert_eq!(drawing.bounds.width, 500.0);
    for route in &drawing.edges {
        let tip = route.points.last().unwrap();
        assert_eq!(tip.x, 250.0);
        assert_eq!(tip.y, drawing.nodes[0].y);
    }
    check_boxes_and_markers(&graph, &drawing);
}

#[test]
fn native_fan_rows_fit_with_every_leaf_and_marker_clear() {
    let mut graph = graph(250, size(152.0, 45.0));
    graph.edges = (1..250)
        .map(|leaf| {
            let mut relation = edge(leaf, 0);
            relation.start_marker = MarkerMetrics {
                length: 10.0,
                width: 8.0,
            };
            relation.end_marker = MarkerMetrics {
                length: 12.0,
                width: 10.0,
            };
            relation
        })
        .collect();
    let mut options = Options::default();
    let natural = layout(&graph, &options).unwrap();
    assert_eq!(
        natural.bounds.width,
        249.0 * 152.0 + 248.0 * options.spacing.node
    );
    options.width_policy = fit(1_200.0, false, true);
    options.capture_node_ranks = true;
    let drawing = layout(&graph, &options).unwrap();
    assert!(drawing.bounds.width <= 1_200.0, "{:?}", drawing.bounds);
    assert_eq!(drawing.nodes.len(), graph.nodes.len());
    assert_eq!(drawing.edges.len(), graph.edges.len());
    assert!(
        drawing.nodes[1..]
            .windows(2)
            .any(|row| row[0].y != row[1].y)
    );
    assert_eq!(drawing.node_ranks[0], 1);
    assert_eq!(drawing.node_ranks[1..], [0; 249]);
    assert_eq!(drawing.stats.routed_crossings, 0);
    for (index, leaf) in drawing.nodes[1..].iter().enumerate() {
        let route = &drawing.edges[index];
        let start = route.points[0];
        let next = route.points[1];
        let end = *route.points.last().unwrap();
        let prior = route.points[route.points.len() - 2];
        assert_eq!(route.ports, (Side::Bottom, Side::Top));
        assert_eq!(start.x, leaf.center().x);
        assert_eq!(start.y, leaf.y + leaf.height);
        assert_eq!(end.y, drawing.nodes[0].y);
        assert_eq!((next.x, prior.x), (start.x, end.x));
        assert!(next.y - start.y >= 10.0);
        assert!(end.y - prior.y >= 12.0);
        assert_eq!(end, *drawing.edges[0].points.last().unwrap());
    }
    check_boxes_and_markers(&graph, &drawing);
}

#[test]
fn fan_folds_beside_ordinary_labelled_cross_rank_edges() {
    let leaf_count = 42;
    let mut graph = graph(leaf_count + 6, size(90.0, 40.0));
    graph.edges = (1..=leaf_count).map(|leaf| edge(leaf, 0)).collect();
    graph.edges.extend([
        edge(leaf_count + 1, leaf_count + 2),
        edge(leaf_count + 2, 0),
        edge(leaf_count + 2, leaf_count + 3),
        edge(0, leaf_count + 4),
        edge(leaf_count + 3, leaf_count + 5),
        edge(leaf_count + 4, leaf_count + 5),
    ]);
    let ordinary_id = leaf_count as usize + 1;
    let ordinary = &mut graph.edges[ordinary_id];
    ordinary.min_rank_span = 2;
    ordinary.label = Some(size(111.0, 32.0));
    ordinary.start_label = Some(size(43.0, 15.0));
    let mut options = Options::default();
    options.width_policy = fit(540.0, false, false);
    assert!(layout(&graph, &options).unwrap().bounds.width > 540.0);

    options.width_policy = fit(540.0, false, true);
    let drawing = layout(&graph, &options).unwrap();
    assert!(drawing.bounds.width <= 540.0, "{:?}", drawing.bounds);
    assert!(
        drawing.edges[..leaf_count as usize]
            .iter()
            .all(|edge| edge.label_center.is_none())
    );
    let route = &drawing.edges[ordinary_id];
    for (at, size) in [
        (route.label_center.unwrap(), size(111.0, 32.0)),
        (route.start_label_center.unwrap(), size(43.0, 15.0)),
    ] {
        let label = Rect {
            x: at.x - size.width * 0.5,
            y: at.y - size.height * 0.5,
            width: size.width,
            height: size.height,
        };
        assert!(drawing.nodes.iter().all(|&node| !overlaps(label, node)));
        assert!(drawing.edges[..leaf_count as usize].iter().all(|edge| {
            edge.points
                .windows(2)
                .all(|leg| !enters(label, leg[0], leg[1]))
        }));
    }
    check_boxes_and_markers(&graph, &drawing);

    options.caps.max_dummies = 0;
    let capped = layout(&graph, &options).unwrap();
    assert_eq!(capped.stats.dummy_nodes, 0);
    assert!(capped.stats.direct_fallback_edges > 0);
    assert!(capped.edges[ordinary_id].label_center.is_some());
    assert!(capped.edges[ordinary_id].start_label_center.is_some());
    check_boxes_and_markers(&graph, &capped);
}

#[test]
fn fan_out_reflects_and_keeps_each_fixed_leaf_port() {
    let mut graph = graph(22, size(94.0, 34.0));
    graph.direction = Direction::Up;
    graph.edges = (1..22)
        .map(|leaf| {
            let mut spec = edge(0, leaf);
            spec.source_port = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: -11.0,
            };
            spec.target_port = PortSideHint::FixedOffset {
                side: Side::Bottom,
                offset: 15.0,
            };
            spec.start_marker = MarkerMetrics {
                length: 12.0,
                width: 9.0,
            };
            spec.end_marker = spec.start_marker;
            spec
        })
        .collect();
    let mut options = Options::default();
    options.routing = RoutingStyle::Orthogonal;
    options.width_policy = fit(425.0, false, true);
    let drawing = layout(&graph, &options).unwrap();
    assert!(drawing.bounds.width <= 425.0);
    for (leaf, edge) in drawing.nodes[1..].iter().zip(&drawing.edges) {
        assert_eq!(edge.ports, (Side::Top, Side::Bottom));
        assert_eq!(edge.points[0].x, drawing.nodes[0].center().x - 11.0);
        assert!(edge.points[0].y - edge.points[1].y >= 12.0);
        let [.., prior, end] = edge.points.as_slice() else {
            unreachable!()
        };
        assert_eq!(end.x, leaf.center().x + 15.0);
        assert_eq!(prior.x, end.x);
        assert!(prior.y - end.y >= 12.0);
        assert!(
            edge.points
                .windows(2)
                .all(|leg| leg[0].x == leg[1].x || leg[0].y == leg[1].y)
        );
    }
    check_boxes_and_markers(&graph, &drawing);
}

#[test]
fn a_fan_with_terminal_captions_reports_the_actual_overflow() {
    let mut graph = graph(14, size(94.0, 34.0));
    graph.edges = (1..14)
        .map(|leaf| {
            let mut spec = edge(leaf, 0);
            spec.label = Some(size(51.0, 13.0));
            spec.start_label = Some(size(37.0, 13.0));
            spec
        })
        .collect();
    let mut options = Options::default();
    options.width_policy = fit(425.0, false, false);
    let regular = layout(&graph, &options).unwrap();
    options.width_policy = fit(425.0, false, true);
    let folded = layout(&graph, &options).unwrap();
    assert!(folded.bounds.width > 425.0);
    assert_eq!(folded, regular);
    assert!(
        folded
            .edges
            .iter()
            .all(|route| route.label_center.is_some() && route.start_label_center.is_some())
    );
}

#[test]
fn folded_fan_captions_clear_the_other_leaves_and_shafts() {
    for (direction, incoming) in [
        (Direction::Down, false),
        (Direction::Down, true),
        (Direction::Up, false),
        (Direction::Up, true),
    ] {
        let mut graph = graph(14, size(94.0, 34.0));
        graph.direction = direction;
        graph.edges = (1..14)
            .map(|leaf| {
                let mut spec = if incoming {
                    edge(leaf, 0)
                } else {
                    edge(0, leaf)
                };
                spec.label = Some(size(if leaf % 2 == 0 { 120.0 } else { 51.0 }, 13.0));
                spec.start_marker = MarkerMetrics {
                    length: 14.0,
                    width: 12.0,
                };
                spec.end_marker = spec.start_marker;
                spec
            })
            .collect();
        let mut options = Options::default();
        options.width_policy = fit(425.0, false, true);
        let drawing = layout(&graph, &options).unwrap();
        assert!(
            drawing.bounds.width <= 425.0,
            "{direction:?}/{incoming}: {:?}",
            drawing.bounds
        );
        assert!(
            drawing.nodes[1..]
                .windows(2)
                .any(|pair| pair[0].y != pair[1].y)
        );
        let is_shared = |point: &&RoutePoint| {
            drawing
                .edges
                .iter()
                .all(|route| route.points.contains(point))
        };
        let route = &drawing.edges[0].points;
        let last_trunk_point = if incoming {
            route.iter().find(is_shared)
        } else {
            route.iter().rev().find(is_shared)
        };
        assert_eq!(last_trunk_point.unwrap().kind, KnotKind::GapBoundary);
        for (index, route) in drawing.edges.iter().enumerate() {
            let at = route.label_center.unwrap();
            let label = graph.edges[index].label.unwrap();
            let bounds = Rect {
                x: at.x - label.width * 0.5,
                y: at.y - label.height * 0.5,
                width: label.width,
                height: label.height,
            };
            assert!(drawing.nodes.iter().all(|&node| !overlaps(bounds, node)));
            let tip = if incoming {
                route.points[0]
            } else {
                *route.points.last().unwrap()
            };
            let side = if incoming {
                route.ports.0
            } else {
                route.ports.1
            };
            assert!(!overlaps(
                bounds,
                marker_rect(tip, side, graph.edges[index].start_marker)
            ));
            for (peer, edge) in drawing
                .edges
                .iter()
                .enumerate()
                .filter(|(peer, _)| *peer != index)
            {
                assert!(
                    edge.points
                        .windows(2)
                        .all(|pair| !enters(bounds, pair[0], pair[1])),
                    "{direction:?}/{incoming}: caption {index} hits edge {peer}"
                );
            }
        }
        check_boxes_and_markers(&graph, &drawing);
    }
}

#[derive(Default)]
struct Meter {
    used: u64,
    limit: Option<u64>,
    cancel_at: Option<u64>,
    declined_comparisons: usize,
}

impl WorkControl for Meter {
    fn check(&mut self) -> Result<(), WorkError> {
        if self.cancel_at.is_some_and(|limit| self.used >= limit) {
            return Err(WorkError::Interrupted);
        }
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.used += units;
        if self.limit.is_some_and(|limit| self.used > limit) {
            return Err(WorkError::Interrupted);
        }
        Ok(())
    }

    fn try_charge_optional(&mut self, units: u64, _headroom: u64) -> Result<bool, WorkError> {
        self.check()?;
        assert_eq!(units, 0);
        self.declined_comparisons += 1;
        Ok(false)
    }
}

#[test]
fn width_trials_skip_unused_crossing_counts_without_changing_geometry() {
    let mut graph = graph(16, size(48.0, 26.0));
    graph.edges = (0..8)
        .flat_map(|index| [edge(index, 8 + index), edge(index, 15 - index)])
        .collect();
    let mut options = Options::default();
    options.width_policy = fit(220.0, false, true);
    options.capture_node_ranks = true;
    options.caps.max_ordered_compound_ports = 0;
    let mut scratch = LayoutScratch::default();
    for compound in [false, true] {
        if compound {
            let mut group = GroupSpec::new(0);
            group.padding = Insets {
                top: 20.0,
                right: 20.0,
                bottom: 20.0,
                left: 20.0,
            };
            graph.groups.push(group);
            for node in &mut graph.nodes[..8] {
                node.parent = Some(GroupId(0));
            }
        }
        let mut full_work = Meter::default();
        let full = layout_with_control(&graph, &options, &mut scratch, &mut full_work).unwrap();
        assert!(full.stats.routed_crossings > 0);
        let mut geometry_work = Meter::default();
        let geometry =
            layout_geometry_with_control(&graph, &options, &mut scratch, &mut geometry_work)
                .unwrap();
        assert_eq!(geometry, LayoutGeometry::from(full));
        assert!(geometry_work.used < full_work.used);
    }
}

#[test]
fn compound_editor_crossing_score_is_reused_with_an_exact_work_budget() {
    let mut graph = graph(3, size(48.0, 26.0));
    graph.groups.push(GroupSpec::new(0));
    graph.edges = vec![edge(0, 1), edge(0, 2)];
    for node in &mut graph.nodes {
        node.parent = Some(GroupId(0));
    }
    for (node, cross_key) in graph.nodes[1..].iter_mut().zip([1.0, 0.0]) {
        node.order_hint = Some(OrderHint { rank: 1, cross_key });
        node.order_hint_direction = Some(Direction::Down);
    }
    let mut scratch = LayoutScratch::default();
    let mut options = Options::default();
    options.routing = RoutingStyle::Curved;
    for width_policy in [WidthPolicy::Natural, fit(1000.0, false, false)] {
        options.width_policy = width_policy;
        let mut geometry_work = Meter::default();
        let geometry =
            layout_geometry_with_control(&graph, &options, &mut scratch, &mut geometry_work)
                .unwrap();
        assert!(geometry.nodes[2].x < geometry.nodes[1].x);
        let mut full_work = Meter {
            limit: Some(geometry_work.used),
            ..Default::default()
        };
        let full = layout_with_control(&graph, &options, &mut scratch, &mut full_work).unwrap();
        assert_eq!(full.stats.routed_crossings, 0);
        assert_eq!(LayoutGeometry::from(full), geometry);
        assert_eq!(full_work.used, geometry_work.used);
    }
}

#[test]
fn only_the_selected_compound_width_attempts_refinement() {
    let mut graph = graph(4, size(70.0, 40.0));
    graph.direction = Direction::Right;
    graph.groups = [0, 1].map(GroupSpec::new).to_vec();
    for (index, node) in graph.nodes.iter_mut().enumerate() {
        node.parent = Some(GroupId((index / 2) as u32));
    }
    graph.edges = (0..3).map(|index| edge(index, index + 1)).collect();
    let mut options = Options::default();
    let mut scratch = LayoutScratch::default();
    let mut first = Meter::default();
    options.width_policy = fit(600.0, true, false);
    let wide = layout_geometry_with_control(&graph, &options, &mut scratch, &mut first).unwrap();
    assert_eq!(wide.border_stitches.len(), 2);
    // One frame comparison on the selected drawing.
    assert_eq!(first.declined_comparisons, 1);

    let mut retry = Meter::default();
    let max_width = wide.bounds.width * 0.9;
    options.width_policy = fit(max_width, true, false);
    let narrow = layout_geometry_with_control(&graph, &options, &mut scratch, &mut retry).unwrap();
    assert_eq!(narrow.border_stitches.len(), 2);
    assert!(narrow.bounds.width <= max_width);
    assert!(retry.used > first.used);
    // A rejected width only draws its initial frames. The selected width owns the
    // port-order comparison.
    assert_eq!(retry.declined_comparisons, 1);

    let mut exhausted = Meter::default();
    options.width_policy = fit(1.0, true, false);
    let fallback =
        layout_geometry_with_control(&graph, &options, &mut scratch, &mut exhausted).unwrap();
    assert_eq!(fallback.border_stitches.len(), 2);
    assert!(fallback.bounds.width > 1.0);
    // A width fallback skips frame comparisons.
    assert_eq!(exhausted.declined_comparisons, 0);
}

#[test]
fn fit_width_marker_bounds_consume_the_shared_work_budget() {
    let graph = wide_marker_components();
    let mut options = Options::default();
    options.packing_override = Some(ComponentPacking::FitWidth { max_width: 500.0 });
    let mut scratch = LayoutScratch::default();
    let mut legacy = Meter::default();
    layout_with_control(&graph, &options, &mut scratch, &mut legacy).unwrap();

    options.width_policy = fit(500.0, false, false);
    let mut fit = Meter::default();
    let fitted = layout_with_control(&graph, &options, &mut scratch, &mut fit).unwrap();
    assert!(fit.used > legacy.used);
    let mut denied = Meter {
        limit: Some(legacy.used),
        ..Default::default()
    };
    assert_eq!(
        layout_with_control(&graph, &options, &mut scratch, &mut denied),
        Err(LayoutError::Work(WorkError::Interrupted)),
    );
    let mut enough = Meter {
        limit: Some(fit.used),
        ..Default::default()
    };
    assert_eq!(
        layout_with_control(&graph, &options, &mut scratch, &mut enough).unwrap(),
        fitted,
    );
    assert_eq!(enough.used, fit.used);
}

#[test]
fn width_trials_share_budget_and_cancel_without_poisoning_scratch() {
    let mut graph = graph(24, size(94.0, 34.0));
    graph.edges = (1..24).map(|leaf| edge(leaf, 0)).collect();
    let mut options = Options::default();
    options.packing_override = Some(ComponentPacking::FitWidth { max_width: 425.0 });
    let mut scratch = LayoutScratch::default();
    let mut natural = Meter::default();
    layout_with_control(&graph, &options, &mut scratch, &mut natural).unwrap();

    options.width_policy = fit(425.0, false, true);
    for mut control in [
        Meter {
            limit: Some(natural.used),
            ..Default::default()
        },
        Meter {
            cancel_at: Some(natural.used),
            ..Default::default()
        },
    ] {
        assert_eq!(
            layout_with_control(&graph, &options, &mut scratch, &mut control),
            Err(LayoutError::Work(WorkError::Interrupted)),
        );
        assert!(control.used >= natural.used);
    }
    let mut retried = Meter::default();
    let drawing = layout_with_control(&graph, &options, &mut scratch, &mut retried).unwrap();
    let mut fresh = Meter::default();
    let expected =
        layout_with_control(&graph, &options, &mut LayoutScratch::default(), &mut fresh).unwrap();
    assert!(drawing.bounds.width <= 425.0);
    assert_eq!(drawing, expected);
    assert_eq!(retried.used, fresh.used);
    assert!(retried.used > natural.used);
}

#[test]
fn fit_width_only_admits_finite_width_parameters() {
    let graph = graph(1, size(100.0, 40.0));
    let mut options = Options::default();
    for (max_width, turn_breakpoint) in [
        (0.0, 5.0),
        (f64::NAN, 5.0),
        (5.0, -1.0),
        (5.0, f64::INFINITY),
    ] {
        options.width_policy = WidthPolicy::FitWidth(
            crate::FitWidthOptions::new(max_width).with_turn_breakpoint(turn_breakpoint),
        );
        assert_eq!(
            layout(&graph, &options),
            Err(LayoutError::InvalidInput("invalid width policy")),
        );
    }
    options.width_policy = fit(100.0, false, false);
    assert_eq!(layout(&graph, &options).unwrap().bounds.width, 100.0);
}

#[test]
fn spacing_only_retries_reuse_flat_order_with_fewer_work_units_and_identical_geometry() {
    let dense_layered = |layers: usize, per_layer: usize, direction: Direction| -> Graph {
        let mut g = graph((layers * per_layer) as u32, size(90.0, 36.0));
        g.direction = direction;
        for layer in 0..layers - 1 {
            for i in 0..per_layer {
                let u = (layer * per_layer + i) as u32;
                for shift in [0usize, 1, 2] {
                    let v = ((layer + 1) * per_layer + (i + shift) % per_layer) as u32;
                    g.edges.push(edge(u, v));
                }
            }
        }
        g
    };

    // 1. P02-style dense vertical graph: wrapped -> tight reuses FlatOrder and skips crossing
    //    measurement on the discarded wrapped trial.
    let p02 = dense_layered(5, 5, Direction::Down);
    let mut base_options = Options::default();
    let natural = layout(&p02, &base_options).unwrap();
    let mut tight_options = base_options;
    tight_options.spacing.node *= 0.5;
    tight_options.spacing.rank *= 0.75;
    let cold_tight_nat = layout(&p02, &tight_options).unwrap();
    assert!(cold_tight_nat.bounds.width < natural.bounds.width);
    let max_width = (cold_tight_nat.bounds.width + natural.bounds.width) * 0.5;

    let mut wrapped_opts = base_options;
    wrapped_opts.packing_override = Some(ComponentPacking::FitWidth { max_width });
    let mut tight_packed_opts = tight_options;
    tight_packed_opts.packing_override = Some(ComponentPacking::FitWidth { max_width });

    let mut cold_wrapped_geom = Meter::default();
    layout_geometry_with_control(
        &p02,
        &wrapped_opts,
        &mut LayoutScratch::default(),
        &mut cold_wrapped_geom,
    )
    .unwrap();
    let mut cold_wrapped_full = Meter::default();
    layout_with_control(
        &p02,
        &wrapped_opts,
        &mut LayoutScratch::default(),
        &mut cold_wrapped_full,
    )
    .unwrap();
    let mut cold_tight_geom = Meter::default();
    layout_geometry_with_control(
        &p02,
        &tight_packed_opts,
        &mut LayoutScratch::default(),
        &mut cold_tight_geom,
    )
    .unwrap();
    let mut cold_tight_full = Meter::default();
    let expected_tight = layout_with_control(
        &p02,
        &tight_packed_opts,
        &mut LayoutScratch::default(),
        &mut cold_tight_full,
    )
    .unwrap();

    base_options.width_policy = fit(max_width, false, false);
    let mut fit_meter = Meter::default();
    let fitted = layout_with_control(
        &p02,
        &base_options,
        &mut LayoutScratch::default(),
        &mut fit_meter,
    )
    .unwrap();
    let mut fit_geom_meter = Meter::default();
    let fitted_geom = layout_geometry_with_control(
        &p02,
        &base_options,
        &mut LayoutScratch::default(),
        &mut fit_geom_meter,
    )
    .unwrap();
    assert_eq!(fitted, expected_tight);
    assert_eq!(fitted_geom, LayoutGeometry::from(expected_tight.clone()));
    assert!(
        fit_geom_meter.used < cold_wrapped_geom.used + cold_tight_geom.used,
        "P02 wrapped->tight geometry reuse: fit={} vs cold_sum={} ({} + {})",
        fit_geom_meter.used,
        cold_wrapped_geom.used + cold_tight_geom.used,
        cold_wrapped_geom.used,
        cold_tight_geom.used
    );
    assert!(
        fit_meter.used < cold_wrapped_full.used + cold_tight_full.used,
        "P02 wrapped->tight full reuse: fit={} vs cold_full_sum={} ({} + {})",
        fit_meter.used,
        cold_wrapped_full.used + cold_tight_full.used,
        cold_wrapped_full.used,
        cold_tight_full.used
    );
    println!(
        "P02-style wrapped->tight work: fit_full={} vs cold_full_sum={} (-{:.1}%); fit_geom={} vs cold_geom_sum={} (-{:.1}%)",
        fit_meter.used,
        cold_wrapped_full.used + cold_tight_full.used,
        100.0
            * (1.0
                - fit_meter.used as f64 / (cold_wrapped_full.used + cold_tight_full.used) as f64),
        fit_geom_meter.used,
        cold_wrapped_geom.used + cold_tight_geom.used,
        100.0
            * (1.0
                - fit_geom_meter.used as f64
                    / (cold_wrapped_geom.used + cold_tight_geom.used) as f64),
    );

    // 2. P08-style wide LR graph under early_turn: compact -> normal reuses turned FlatOrder.
    let p08 = dense_layered(12, 3, Direction::Right);
    let mut turned_graph = p08.clone();
    turned_graph.direction = Direction::Down;
    let turned_natural_w = layout(&turned_graph, &Options::default())
        .unwrap()
        .bounds
        .width;
    let turn_width = turned_natural_w + 10.0;
    // Guarantee `longitudinal_width_floor > turn_width` so `early_turn` triggers.
    assert!(12.0 * 90.0 > turn_width + 100.0, "turn_width={turn_width}");
    let mut compact_opts = Options::default();
    compact_opts.packing_override = Some(ComponentPacking::FitWidth {
        max_width: turn_width,
    });
    compact_opts.group_policy.inherit_crossed_direction = false;
    let normal_opts = compact_opts;
    compact_opts.spacing.node *= 0.5;

    let mut cold_compact_geom = Meter::default();
    layout_geometry_with_control(
        &turned_graph,
        &compact_opts,
        &mut LayoutScratch::default(),
        &mut cold_compact_geom,
    )
    .unwrap();
    let mut cold_compact_full = Meter::default();
    layout_with_control(
        &turned_graph,
        &compact_opts,
        &mut LayoutScratch::default(),
        &mut cold_compact_full,
    )
    .unwrap();
    let mut cold_normal_geom = Meter::default();
    layout_geometry_with_control(
        &turned_graph,
        &normal_opts,
        &mut LayoutScratch::default(),
        &mut cold_normal_geom,
    )
    .unwrap();
    let mut cold_normal_full = Meter::default();
    let expected_normal = layout_with_control(
        &turned_graph,
        &normal_opts,
        &mut LayoutScratch::default(),
        &mut cold_normal_full,
    )
    .unwrap();
    assert!(expected_normal.bounds.width <= turn_width);

    let mut p08_opts = Options::default();
    p08_opts.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: turn_width,
        allow_turn: true,
        turn_breakpoint: turn_width + 200.0,
        fold_wide_ranks: false,
        ..crate::FitWidthOptions::new(turn_width)
    });
    let mut p08_fit_meter = Meter::default();
    let p08_fitted = layout_with_control(
        &p08,
        &p08_opts,
        &mut LayoutScratch::default(),
        &mut p08_fit_meter,
    )
    .unwrap();
    let mut p08_fit_geom_meter = Meter::default();
    let p08_fitted_geom = layout_geometry_with_control(
        &p08,
        &p08_opts,
        &mut LayoutScratch::default(),
        &mut p08_fit_geom_meter,
    )
    .unwrap();
    assert_eq!(p08_fitted, expected_normal);
    assert_eq!(p08_fitted_geom, LayoutGeometry::from(expected_normal));
    assert!(
        p08_fit_geom_meter.used < cold_compact_geom.used + cold_normal_geom.used,
        "P08 compact->normal geometry reuse: fit={} vs cold_sum={} ({} + {})",
        p08_fit_geom_meter.used,
        cold_compact_geom.used + cold_normal_geom.used,
        cold_compact_geom.used,
        cold_normal_geom.used
    );
    assert!(
        p08_fit_meter.used < cold_compact_full.used + cold_normal_full.used,
        "P08 compact->normal full reuse: fit={} vs cold_full_sum={} ({} + {})",
        p08_fit_meter.used,
        cold_compact_full.used + cold_normal_full.used,
        cold_compact_full.used,
        cold_normal_full.used
    );
    println!(
        "P08-style early_turn compact->normal work: fit_full={} vs cold_full_sum={} (-{:.1}%); fit_geom={} vs cold_geom_sum={} (-{:.1}%)",
        p08_fit_meter.used,
        cold_compact_full.used + cold_normal_full.used,
        100.0
            * (1.0
                - p08_fit_meter.used as f64
                    / (cold_compact_full.used + cold_normal_full.used) as f64),
        p08_fit_geom_meter.used,
        cold_compact_geom.used + cold_normal_geom.used,
        100.0
            * (1.0
                - p08_fit_geom_meter.used as f64
                    / (cold_compact_geom.used + cold_normal_geom.used) as f64),
    );

    // 3. Multi-component flat graph + labeled edges preserve bit-for-bit geometry on reuse.
    let mut multi = dense_layered(4, 4, Direction::Down);
    let offset = multi.nodes.len() as u32;
    for i in 0..16u32 {
        multi
            .nodes
            .push(NodeSpec::new(size(90.0, 36.0), offset + i));
    }
    let orig_edges = multi.edges.len();
    for i in 0..orig_edges {
        let e = multi.edges[i];
        let (Endpoint::Node(s), Endpoint::Node(t)) = (e.source, e.target) else {
            unreachable!()
        };
        let mut copy = edge(s.0 + offset, t.0 + offset);
        if i % 5 == 0 {
            copy.label = Some(size(38.0, 18.0));
        }
        multi.edges.push(copy);
    }
    let multi_tight_ref = {
        let mut o = Options::default();
        o.spacing.node *= 0.5;
        o.spacing.rank *= 0.75;
        // Pack components vertically (max_width = 1.0) so we measure the widest single
        // component's wrapped vs tight width and choose a threshold strictly between them.
        let mut stacked_wrapped = Options::default();
        stacked_wrapped.packing_override = Some(ComponentPacking::FitWidth { max_width: 1.0 });
        let comp_wrapped_w = layout(&multi, &stacked_wrapped).unwrap().bounds.width;
        let mut stacked_tight = o;
        stacked_tight.packing_override = Some(ComponentPacking::FitWidth { max_width: 1.0 });
        let comp_tight_w = layout(&multi, &stacked_tight).unwrap().bounds.width;
        assert!(comp_tight_w < comp_wrapped_w);
        let target_w = (comp_tight_w + comp_wrapped_w) * 0.5;
        o.packing_override = Some(ComponentPacking::FitWidth {
            max_width: target_w,
        });
        let expected = layout(&multi, &o).unwrap();
        let mut cold_w = Meter::default();
        let mut w_opts = Options::default();
        w_opts.packing_override = Some(ComponentPacking::FitWidth {
            max_width: target_w,
        });
        layout_geometry_with_control(&multi, &w_opts, &mut LayoutScratch::default(), &mut cold_w)
            .unwrap();
        let mut cold_t = Meter::default();
        layout_geometry_with_control(&multi, &o, &mut LayoutScratch::default(), &mut cold_t)
            .unwrap();
        let mut fit_opts = Options::default();
        fit_opts.width_policy = fit(target_w, false, false);
        let mut multi_fit_geom = Meter::default();
        let multi_geom = layout_geometry_with_control(
            &multi,
            &fit_opts,
            &mut LayoutScratch::default(),
            &mut multi_fit_geom,
        )
        .unwrap();
        let multi_full = layout(&multi, &fit_opts).unwrap();
        assert_eq!(multi_full, expected);
        assert_eq!(multi_geom, LayoutGeometry::from(expected));
        assert!(
            multi_fit_geom.used < cold_w.used + cold_t.used,
            "multi-component wrapped->tight reuse: fit={} vs cold_sum={}",
            multi_fit_geom.used,
            cold_w.used + cold_t.used
        );
        (multi_fit_geom.used, cold_w.used + cold_t.used)
    };
    println!(
        "Multi-component+labels wrapped->tight geom work: fit={} vs cold_sum={} (-{:.1}%)",
        multi_tight_ref.0,
        multi_tight_ref.1,
        100.0 * (1.0 - multi_tight_ref.0 as f64 / multi_tight_ref.1 as f64),
    );
}
