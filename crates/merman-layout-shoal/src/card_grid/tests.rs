use super::{CardGridOptions, layout_with_control, layout_with_hints};
use crate::{
    EdgeId, EdgeSpec, Graph, GroupId, GroupSpec, LayoutError, MarkerMetrics, NodeId, NodeSpec,
    NoopWorkControl, Options, Point, PortSideHint, Rect, RoutePoint, Side, Size, WidthPolicy,
    WorkControl, WorkError,
};

fn cards(count: u32) -> Graph {
    let mut graph = Graph::default();
    graph.nodes.extend((0..count).map(|seq| {
        NodeSpec::new(
            Size {
                width: 80.0,
                height: 44.0,
            },
            seq,
        )
    }));
    graph
}

fn edge(from: u32, to: u32) -> EdgeSpec {
    EdgeSpec::new(NodeId(from).into(), NodeId(to).into())
}

#[test]
fn a_local_caption_does_not_add_an_empty_boundary_row() {
    let mut graph = cards(2);
    graph.groups.push(GroupSpec::new(0));
    for node in &mut graph.nodes {
        node.parent = Some(GroupId(0));
    }
    graph.edges.push(edge(0, 1));
    let options = Options::default();
    let without = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    graph.edges[0].label = Some(Size {
        width: 38.0,
        height: 20.0,
    });
    let with = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    assert!(with.edges[0].label_center.is_some());
    assert_eq!(with.groups[0].rect.height, without.groups[0].rect.height);
}

#[test]
fn a_wide_caption_reserves_only_its_crossed_gutter() {
    let mut graph = cards(9);
    graph.edges.push(edge(0, 1));
    let options = Options::default();
    let without = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    graph.edges[0].label = Some(Size {
        width: 100.0,
        height: 20.0,
    });
    let with = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    let gap = |nodes: &[Rect], left: usize| nodes[left + 1].x - nodes[left].x;
    assert!(gap(&with.nodes, 0) > gap(&without.nodes, 0));
    assert_eq!(gap(&with.nodes, 1), gap(&without.nodes, 1));
    let row_gap = |nodes: &[Rect]| nodes[3].y - nodes[0].y;
    assert_eq!(row_gap(&with.nodes), row_gap(&without.nodes));
}

#[test]
fn card_and_boundary_columns_have_separate_limits() {
    let mut graph = cards(9);
    graph.groups.extend((0..3).map(GroupSpec::new));
    for (i, node) in graph.nodes.iter_mut().enumerate() {
        node.parent = Some(GroupId((i / 3) as u32));
    }
    let options = Options {
        capture_node_ranks: true,
        ..Options::default()
    };
    let one = layout_with_hints(
        &graph,
        &options,
        CardGridOptions::with_column_limits(Some(1), Some(1)),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(one.node_ranks, [0, 1, 2, 0, 1, 2, 0, 1, 2]);
    assert!(
        one.groups
            .windows(2)
            .all(|pair| pair[0].rect.y < pair[1].rect.y)
    );
    let two = layout_with_hints(
        &graph,
        &options,
        CardGridOptions::with_column_limits(Some(2), Some(1)),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(two.node_ranks, [0, 0, 1, 0, 0, 1, 0, 0, 1]);
    assert!(
        two.groups
            .windows(2)
            .all(|pair| pair[0].rect.y < pair[1].rect.y)
    );
}

#[test]
fn mixed_scopes_use_requested_columns_for_each_item_kind() {
    let mut graph = cards(12);
    graph.groups.extend((0..2).map(|seq| {
        let mut group = GroupSpec::new(seq);
        group.min_size = Size {
            width: 120.0,
            height: 60.0,
        };
        group
    }));
    let mut options = Options {
        capture_node_ranks: true,
        ..Options::default()
    };
    let hints = CardGridOptions::with_column_limits(Some(4), Some(1)).prefer_columns(true, true);
    let wide = layout_with_hints(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert_eq!(wide.node_ranks, [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2]);
    assert!(wide.groups[0].rect.y > wide.nodes[11].y + wide.nodes[11].height);
    assert!(wide.groups[1].rect.y > wide.groups[0].rect.y + wide.groups[0].rect.height);

    options.width_policy = WidthPolicy::FitWidth {
        max_width: 280.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: true,
    };
    let narrow = layout_with_hints(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert!(narrow.bounds.width <= 280.0);
    assert_eq!(narrow.node_ranks, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
    assert!(narrow.groups[1].rect.y > narrow.groups[0].rect.y + narrow.groups[0].rect.height);
}

#[test]
fn natural_mixed_scope_packs_a_card_column_beside_a_dominant_boundary() {
    let mut graph = cards(5);
    let mut group = GroupSpec::new(0);
    group.min_size = Size {
        width: 520.0,
        height: 320.0,
    };
    graph.groups.push(group);
    for node in &mut graph.nodes[3..] {
        node.parent = Some(GroupId(0));
    }
    for (from, to) in [(0, 3), (4, 2)] {
        let mut relation = edge(from, to);
        relation.label = Some(Size {
            width: 90.0,
            height: 20.0,
        });
        graph.edges.push(relation);
    }
    let options = Options {
        capture_node_ranks: true,
        ..Options::default()
    };
    let layout =
        |options, hints| layout_with_hints(&graph, options, hints, &mut NoopWorkControl).unwrap();
    let hints = CardGridOptions::default();
    let stacked = layout(&options, hints);
    let compact = layout(&options, hints.compact_mixed_scopes(true));
    assert!(compact.bounds.height < stacked.bounds.height);
    assert_eq!(&compact.node_ranks[..3], &[0, 1, 2]);
    let boundary = compact.groups[0].rect;
    for card in &compact.nodes[..3] {
        assert!(card.x + card.width + 90.0 < boundary.x);
        assert!(card.y > boundary.y);
        assert!(card.y + card.height < boundary.y + boundary.height);
    }
    for (route, card) in compact.edges.iter().zip([0, 2]) {
        assert!(route.points.iter().any(|point| point.x == boundary.x));
        assert!(route.points.windows(2).all(|leg| {
            compact.nodes[..3]
                .iter()
                .enumerate()
                .all(|(index, &wall)| index == card || !crosses(wall, [leg[0], leg[1]]))
        }));
    }

    for (cards, boundaries) in [(true, false), (false, true)] {
        let explicit =
            CardGridOptions::with_column_limits(Some(2), Some(1)).prefer_columns(cards, boundaries);
        assert_eq!(
            layout(&options, explicit),
            layout(&options, explicit.compact_mixed_scopes(true))
        );
    }
    let fit = Options {
        width_policy: WidthPolicy::FitWidth {
            max_width: 480.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
        },
        ..options
    };
    assert_eq!(
        layout(&fit, hints),
        layout(&fit, hints.compact_mixed_scopes(true))
    );
}

#[test]
fn automatic_marker_leaves_room_for_a_fixed_contact_at_the_adjacent_corner() {
    let mut graph = cards(3);
    graph.nodes[0].anchor_y = Some(1.0);
    graph.nodes[0].perpendicular_port_span = Some(40.0);
    let marker = MarkerMetrics {
        length: 11.0,
        width: 10.0,
    };
    let mut right = edge(1, 0);
    right.end_marker = marker;
    right.target_port = PortSideHint::Side(Side::Right);
    let mut top = edge(2, 0);
    top.end_marker = marker;
    top.target_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 39.0,
    };
    graph.edges.extend([right, top]);

    let options = Options::default();
    let drawing = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    let right = drawing.edges[0].points.last().unwrap();
    let top = drawing.edges[1].points.last().unwrap();
    assert_eq!(top.x - drawing.nodes[0].center().x, 39.0);
    assert!(on_face(drawing.nodes[0], *right, Side::Right));
    assert!((right.x - top.x).hypot(right.y - top.y) >= options.spacing.port_pitch);
}

#[test]
fn card_chain_wraps_deterministically_and_folds_to_available_width() {
    let mut graph = cards(9);
    graph.groups.push(GroupSpec::new(0));
    for node in &mut graph.nodes {
        node.parent = Some(GroupId(0));
    }
    graph.edges.extend((0..8).map(|i| edge(i, i + 1)));
    let mut options = Options {
        capture_node_ranks: true,
        spacing: crate::Spacing {
            node: 30.0,
            rank: 30.0,
            edge: 4.0,
            ..crate::Spacing::default()
        },
        ..Options::default()
    };
    let natural = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    assert_eq!(natural.node_ranks, [0, 0, 0, 1, 1, 1, 2, 2, 2]);
    assert_eq!(natural.nodes[0].center().x, natural.nodes[3].center().x);
    assert_eq!(natural.nodes[0].center().y, natural.nodes[1].center().y);

    options.width_policy = WidthPolicy::FitWidth {
        max_width: 240.0,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: true,
    };
    let narrow = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    assert!(narrow.bounds.width <= 240.0, "{:?}", narrow.bounds);
    assert_eq!(narrow.node_ranks, [0, 0, 1, 1, 2, 2, 3, 3, 4]);
    assert_eq!(narrow.edges.len(), graph.edges.len());
    let boundary = narrow.groups[0].rect;
    assert!(narrow.nodes.iter().all(|node| {
        boundary.x < node.x
            && node.x + node.width < boundary.x + boundary.width
            && boundary.y < node.y
            && node.y + node.height < boundary.y + boundary.height
    }));
    assert_eq!(
        narrow,
        layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap()
    );
}

fn crosses(rect: Rect, [a, b]: [RoutePoint; 2]) -> bool {
    if a.x == b.x {
        return rect.x < a.x
            && a.x < rect.x + rect.width
            && a.y.max(b.y) > rect.y
            && a.y.min(b.y) < rect.y + rect.height;
    }
    assert_eq!(a.y, b.y, "route leg must be orthogonal");
    rect.y < a.y
        && a.y < rect.y + rect.height
        && a.x.max(b.x) > rect.x
        && a.x.min(b.x) < rect.x + rect.width
}

#[test]
fn aligned_routes_stay_straight_or_detour_into_distinct_channels() {
    let mut graph = cards(9);
    let mut blocked = edge(3, 5);
    blocked.end_marker = MarkerMetrics {
        length: 11.0,
        width: 8.0,
    };
    graph.edges.extend([edge(0, 1), blocked, blocked]);
    let output = layout_with_control(&graph, &Options::default(), &mut NoopWorkControl).unwrap();

    let straight = &output.edges[0];
    assert_eq!(straight.ports, (Side::Right, Side::Left));
    assert!(straight.points.iter().all(|p| p.y == straight.points[0].y));
    let blocker = output.nodes[4];
    for detour in &output.edges[1..] {
        assert!(detour.points.iter().any(|p| p.y != detour.points[0].y));
        assert!(
            detour
                .points
                .windows(2)
                .all(|leg| !crosses(blocker, [leg[0], leg[1]])),
            "{:?}",
            detour.points
        );
    }
    let track = |points: &[RoutePoint]| {
        let center = blocker.center().x;
        points
            .windows(2)
            .find_map(|leg| {
                let [a, b] = [leg[0], leg[1]];
                (a.x.min(b.x) < center && center < a.x.max(b.x)).then_some(a.y)
            })
            .unwrap()
    };
    assert_ne!(
        track(&output.edges[1].points),
        track(&output.edges[2].points)
    );
}

fn skip_shaft(points: &[RoutePoint], card: Rect, vertical: bool) -> f64 {
    let along = |p: RoutePoint| if vertical { p.y } else { p.x };
    let across = |p: RoutePoint| if vertical { p.x } else { p.y };
    let center = if vertical {
        card.center().y
    } else {
        card.center().x
    };
    points
        .windows(2)
        .find_map(|leg| {
            let [a, b] = [along(leg[0]), along(leg[1])];
            (a.min(b) < center && center < a.max(b) && across(leg[0]) == across(leg[1]))
                .then_some(across(leg[0]))
        })
        .expect("a shaft passes the middle card")
}

#[test]
fn skip_routes_use_the_perimeter_even_with_a_nearer_internal_gutter() {
    for vertical in [false, true] {
        let index = |row: u32, col: u32| {
            if vertical {
                col * 3 + row
            } else {
                row * 3 + col
            }
        };
        let mut graph = cards(9);
        let mut group = GroupSpec::new(0);
        if vertical {
            group.padding.left = 180.0;
        } else {
            group.padding.top = 180.0;
        }
        graph.groups.push(group);
        for card in &mut graph.nodes {
            card.parent = Some(GroupId(0));
        }
        let [a, b, c] = [index(0, 0), index(0, 1), index(0, 2)];
        let mut skip = if vertical { edge(c, a) } else { edge(a, c) };
        let marker = MarkerMetrics {
            length: 11.0,
            width: 10.0,
        };
        skip.start_marker = marker;
        skip.end_marker = marker;
        graph.edges.extend([skip, edge(b, c)]);
        let hints = CardGridOptions::with_column_limits(Some(3), None).prefer_columns(true, false);
        let layout =
            layout_with_hints(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
        let [skip, adjacent] = layout.edges.as_slice() else {
            unreachable!()
        };
        let blocker = layout.nodes[b as usize];
        let track = skip_shaft(&skip.points, blocker, vertical);
        let outside = if vertical { blocker.x } else { blocker.y };
        assert!(
            track < outside,
            "{vertical}: {track} vs {outside}, {:?}",
            skip.points
        );
        for leg in skip.points.windows(2) {
            assert!(
                layout
                    .nodes
                    .iter()
                    .all(|&card| !crosses(card, [leg[0], leg[1]]))
            );
        }
        let across = |p: RoutePoint| if vertical { p.x } else { p.y };
        let direct = across(adjacent.points[0]);
        assert!(adjacent.points.iter().all(|&p| across(p) == direct));
        assert!(skip.points.iter().all(|&p| across(p) <= direct));
        let last = skip.points.len() - 1;
        for [a, b] in [
            [skip.points[0], skip.points[1]],
            [skip.points[last], skip.points[last - 1]],
        ] {
            assert!((a.x - b.x).hypot(a.y - b.y) >= marker.length + crate::MIN_MARKER_LEAD);
        }
    }
}

#[test]
fn skip_routes_use_the_card_perimeter_in_a_mixed_scope() {
    let mut graph = cards(9);
    for (seq, width) in [312.0, 88.0].into_iter().enumerate() {
        let mut boundary = GroupSpec::new(seq as u32);
        boundary.min_size = Size {
            width,
            height: 60.0,
        };
        graph.groups.push(boundary);
    }
    let mut skip = edge(2, 8);
    skip.end_marker = MarkerMetrics {
        length: 11.0,
        width: 10.0,
    };
    graph.edges.extend([edge(2, 5), skip]);
    let hints = CardGridOptions::with_column_limits(Some(3), Some(2)).prefer_columns(true, true);
    let layout =
        layout_with_hints(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
    let blocker = layout.nodes[5];
    let [left, right] = [layout.groups[0].rect, layout.groups[1].rect];
    let boundary_gutter = (left.x + left.width).midpoint(right.x);
    assert!(blocker.center().x < boundary_gutter);
    assert!(boundary_gutter < blocker.x + blocker.width);
    let adjacent = &layout.edges[0].points;
    let adjacent_x = adjacent[0].x;
    assert!(adjacent.iter().all(|point| point.x == adjacent_x));
    let points = &layout.edges[1].points;
    let track = skip_shaft(points, blocker, true);
    assert!(track > blocker.x + blocker.width, "{points:?}");
    assert!(points[0].x > adjacent_x, "{points:?}");
    assert!(
        points.iter().all(|point| point.x >= adjacent_x),
        "{points:?}"
    );
    assert!(points.windows(2).all(|leg| {
        layout
            .nodes
            .iter()
            .copied()
            .chain([left, right])
            .all(|wall| !crosses(wall, [leg[0], leg[1]]))
    }));
}

#[test]
fn internal_skip_scores_a_real_adjacent_branch_before_track_distance() {
    for vertical in [false, true] {
        let index = |row: u32, col: u32| {
            if vertical {
                col * 3 + row
            } else {
                row * 3 + col
            }
        };
        let mut graph = cards(9);
        let [a, b, c] = [index(1, 0), index(1, 1), index(1, 2)];
        // Make the lower or right gutter wider without putting a shaft through the skip span.
        let mut wide_gap = edge(a, index(2, 0));
        wide_gap.label = Some(Size {
            width: 70.0,
            height: 70.0,
        });
        let adjacent = edge(index(0, 1), b);
        let skip = edge(a, c);
        let hints = CardGridOptions::with_column_limits(Some(3), None).prefer_columns(true, false);
        for with_branch in [false, true] {
            graph.edges.clear();
            graph.edges.push(wide_gap);
            if with_branch {
                graph.edges.push(adjacent);
            }
            graph.edges.push(skip);
            let layout =
                layout_with_hints(&graph, &Options::default(), hints, &mut NoopWorkControl)
                    .unwrap();
            let across = |rect: Rect| {
                if vertical {
                    [rect.x, rect.x + rect.width]
                } else {
                    [rect.y, rect.y + rect.height]
                }
            };
            let [before, after] = across(layout.nodes[b as usize]);
            let upper = across(layout.nodes[index(0, 1) as usize])[1];
            let lower = across(layout.nodes[index(2, 1) as usize])[0];
            assert!(before - upper < lower - after);
            if with_branch {
                let along = |p: RoutePoint| if vertical { p.y } else { p.x };
                let branch = &layout.edges[1].points;
                assert!(branch.iter().all(|&p| along(p) == along(branch[0])));
            }
            let track = skip_shaft(
                &layout.edges.last().unwrap().points,
                layout.nodes[b as usize],
                vertical,
            );
            let gutter = if with_branch {
                after..lower
            } else {
                upper..before
            };
            assert!(
                gutter.contains(&track),
                "{vertical}/{with_branch}: {track} not in {gutter:?}"
            );
        }
    }
}

#[test]
fn diagonal_relation_uses_one_elbow_at_the_empty_cell() {
    let mut graph = cards(3);
    graph.edges.push(edge(1, 2));
    let output = layout_with_control(&graph, &Options::default(), &mut NoopWorkControl).unwrap();
    let route = &output.edges[0];
    assert_eq!(route.ports, (Side::Bottom, Side::Right));
    assert_eq!(
        route
            .points
            .windows(3)
            .filter(|leg| leg[1].axis != leg[2].axis)
            .count(),
        1
    );
    assert!(
        route
            .points
            .windows(2)
            .all(|leg| !crosses(output.nodes[0], [leg[0], leg[1]]))
    );
}

#[test]
fn visibility_cap_falls_back_to_clear_card_gutters() {
    let mut graph = cards(15);
    for node in &mut graph.nodes {
        node.size.width = 100.0 + f64::from(node.seq % 7) * 3.0;
        node.size.height = 50.0 + f64::from(node.seq % 11) * 7.0;
    }
    let mut relation = edge(14, 0);
    relation.end_marker = MarkerMetrics {
        length: 11.0,
        width: 11.0,
    };
    graph.edges.push(relation);
    let mut options = Options::default();
    options.caps.max_ortho_grid_nodes = 0;
    let output = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    let route = &output.edges[0];
    assert!(route.points.windows(2).all(|leg| {
        output
            .nodes
            .iter()
            .all(|&card| !crosses(card, [leg[0], leg[1]]))
    }));
}

fn on_face(rect: Rect, p: RoutePoint, side: Side) -> bool {
    let dx = p.x - rect.x;
    let dy = p.y - rect.y;
    let epsilon = 1e-8;
    let (face_delta, cross, length) = match side {
        Side::Top => (dy, dx, rect.width),
        Side::Right => (dx - rect.width, dy, rect.height),
        Side::Bottom => (dy - rect.height, dx, rect.width),
        Side::Left => (dx, dy, rect.height),
    };
    face_delta.abs() < epsilon && cross > 0.0 && cross < length
}

#[test]
fn nested_titles_and_routes_keep_their_input_occurrences() {
    let mut graph = cards(3);
    let mut outer = GroupSpec::new(0);
    outer.title = Some(Size {
        width: 100.0,
        height: 18.0,
    });
    let mut inner = outer;
    inner.seq = 1;
    inner.parent = Some(GroupId(0));
    graph.groups.extend([outer, inner]);
    graph.nodes[1].parent = Some(GroupId(1));
    let mut forward = edge(0, 1);
    forward.label = Some(Size {
        width: 32.0,
        height: 12.0,
    });
    let back = EdgeSpec::new(NodeId(1).into(), GroupId(0).into());
    graph.edges.extend([forward, back]);

    let output = layout_with_control(&graph, &Options::default(), &mut NoopWorkControl).unwrap();
    assert_eq!(output.groups[1].parent, Some(GroupId(0)));
    for (group, inner_top) in output
        .groups
        .iter()
        .zip([output.groups[1].rect.y, output.nodes[1].y])
    {
        let Point { x, y } = group.title_center.unwrap();
        assert_eq!(x, group.rect.center().x);
        assert!(group.rect.y < y && y + 9.0 < inner_top);
    }
    assert!(output.edges[0].label_center.is_some());
    let stitches: Vec<_> = output
        .border_stitches
        .iter()
        .filter(|s| s.edge == EdgeId(0))
        .collect();
    assert_eq!(stitches.len(), 2);
    assert_eq!(stitches[0].group, GroupId(0));
    assert_eq!(stitches[1].group, GroupId(1));
    assert!(stitches[0].point < stitches[1].point);
    for stitch in stitches {
        assert!(on_face(
            output.groups[stitch.group.0 as usize].rect,
            output.edges[0].points[stitch.point],
            stitch.side,
        ));
    }
    let back = &output.edges[1];
    assert!(on_face(output.nodes[1], back.points[0], back.ports.0));
    assert!(on_face(
        output.groups[0].rect,
        *back.points.last().unwrap(),
        back.ports.1,
    ));
}

#[test]
fn work_control_can_stop_card_grid_placement() {
    struct RefuseCharges;

    impl WorkControl for RefuseCharges {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, _units: usize) -> Result<(), WorkError> {
            Err(WorkError::Interrupted)
        }
    }

    assert_eq!(
        layout_with_control(&cards(9), &Options::default(), &mut RefuseCharges),
        Err(LayoutError::Work(WorkError::Interrupted)),
    );
}

#[test]
fn same_row_person_cards_keep_direct_neighbor_straight_and_avoid_crossing() {
    let mut graph = Graph::default();
    for (seq, height, anchor_y) in [
        (0, 78.0, Some(43.0)),
        (1, 78.0, Some(43.0)),
        (2, 70.0, None),
        (3, 70.0, None),
        (4, 300.0, None),
    ] {
        let mut node = NodeSpec::new(
            Size {
                width: 216.0,
                height,
            },
            seq,
        );
        node.anchor_y = anchor_y;
        graph.nodes.push(node);
    }
    graph.edges.extend([edge(0, 2), edge(1, 2)]);
    let options = Options {
        packing: crate::PackingPolicy::AspectTargeted { target_ratio: 3.0 },
        ..Options::default()
    };
    let output = layout_with_control(&graph, &options, &mut NoopWorkControl).unwrap();
    // Confirm cards 0, 1, 2 sit on the same top row with aligned horizontal anchors.
    assert!(output.nodes[0].x < output.nodes[1].x && output.nodes[1].x < output.nodes[2].x);
    let direct = &output.edges[1].points;
    let direct_y = direct[0].y;
    assert!(
        direct.iter().all(|p| (p.y - direct_y).abs() < 1e-6),
        "adjacent Person -> System should stay dead straight horizontally, got {direct:?}"
    );
    let detour = &output.edges[0].points;
    let detour_end_y = detour.last().unwrap().y;
    assert!(
        detour_end_y < direct_y,
        "the perimeter detour should enter above the straight neighbor ({detour_end_y} vs {direct_y})"
    );
    assert!(
        detour.iter().all(|p| p.y <= direct_y + 1e-6),
        "detouring edge must stay above the direct neighbor: {detour:?}"
    );
}

#[test]
fn fit_width_with_heterogeneous_cards_uses_exact_column_search() {
    let mut graph = Graph::default();
    for (seq, width) in [240.0, 80.0, 80.0, 80.0, 80.0, 80.0]
        .into_iter()
        .enumerate()
    {
        graph.nodes.push(NodeSpec::new(
            Size {
                width,
                height: 44.0,
            },
            seq as u32,
        ));
    }
    let options = Options {
        capture_node_ranks: true,
        spacing: crate::Spacing {
            node: 20.0,
            rank: 20.0,
            edge: 4.0,
            ..crate::Spacing::default()
        },
        width_policy: WidthPolicy::FitWidth {
            max_width: 480.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
        },
        ..Options::default()
    };
    let hints = CardGridOptions::with_column_limits(Some(4), None).prefer_columns(true, false);
    let drawing = layout_with_hints(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    // 3 columns fit (240 + 80 + 80 + 40 + padding <= 480), whereas the old widest-card
    // heuristic collapsed straight to 1 column.
    assert!(
        drawing.bounds.width <= 480.0,
        "width={}",
        drawing.bounds.width
    );
    assert_eq!(drawing.node_ranks, [0, 0, 0, 1, 1, 1]);

    // Also exercise the binary search path (natural > 17).
    let mut many = Graph::default();
    for seq in 0..24u32 {
        many.nodes.push(NodeSpec::new(
            Size {
                width: if seq == 0 { 240.0 } else { 60.0 },
                height: 40.0,
            },
            seq,
        ));
    }
    let many_hints =
        CardGridOptions::with_column_limits(Some(20), None).prefer_columns(true, false);
    let many_drawing =
        layout_with_hints(&many, &options, many_hints, &mut NoopWorkControl).unwrap();
    assert!(
        many_drawing.bounds.width <= 480.0,
        "many width={}",
        many_drawing.bounds.width
    );
    let first_row = many_drawing.node_ranks.iter().filter(|&&r| r == 0).count();
    assert!(
        (3..=5).contains(&first_row),
        "expected 3-5 columns via binary search, got {first_row}"
    );
}

fn legs_cross(a: [RoutePoint; 2], b: [RoutePoint; 2]) -> bool {
    let seg = |[p, q]: [RoutePoint; 2]| {
        if p.x == q.x {
            Some((true, p.x, p.y.min(q.y), p.y.max(q.y)))
        } else if p.y == q.y {
            Some((false, p.y, p.x.min(q.x), p.x.max(q.x)))
        } else {
            None
        }
    };
    let (Some((va, fa, loa, hia)), Some((vb, fb, lob, hib))) = (seg(a), seg(b)) else {
        return false;
    };
    if va == vb {
        fa == fb && loa.max(lob) < hia.min(hib)
    } else {
        loa < fb && fb < hia && lob < fa && fa < hib
    }
}

#[test]
fn g10_dynamic_birel_exits_boundary_at_row_1_without_crossing_row_0() {
    // Mirrors G10_c4_dynamic_birel_legend.mmd:
    // Root cards `user` (Row 0) and `psp` (Row 1) beside boundary `b1` containing `spa`, `api`, `db`.
    let mut graph = Graph::default();
    let mut user = NodeSpec::new(
        Size {
            width: 216.0,
            height: 120.0,
        },
        0,
    );
    user.anchor_y = Some(68.0);
    let mut spa = NodeSpec::new(
        Size {
            width: 216.0,
            height: 110.0,
        },
        1,
    );
    spa.parent = Some(GroupId(0));
    let mut api = NodeSpec::new(
        Size {
            width: 216.0,
            height: 110.0,
        },
        2,
    );
    api.parent = Some(GroupId(0));
    let mut db = NodeSpec::new(
        Size {
            width: 216.0,
            height: 110.0,
        },
        3,
    );
    db.parent = Some(GroupId(0));
    let psp = NodeSpec::new(
        Size {
            width: 216.0,
            height: 110.0,
        },
        4,
    );
    graph.nodes.extend([user, spa, api, db, psp]);
    let mut b1 = GroupSpec::new(0);
    b1.title = Some(Size {
        width: 160.0,
        height: 22.0,
    });
    graph.groups.push(b1);

    let arrow = MarkerMetrics {
        length: 11.0,
        width: 10.0,
    };
    let label = Some(Size {
        width: 110.0,
        height: 24.0,
    });
    let rel = |from, to, bi| {
        let mut e = edge(from, to);
        e.end_marker = arrow;
        if bi {
            e.start_marker = arrow;
        }
        e.label = label;
        e
    };
    graph.edges.extend([
        rel(0, 1, false), // edge 0: user -> spa ("1. Taps Pay")
        rel(1, 2, false), // edge 1: spa -> api ("2. POST /authorize")
        rel(2, 4, true),  // edge 2: api <-> psp ("3. Authorize & Webhook")
        rel(2, 3, false), // edge 3: api -> db ("4. Persist hold")
        rel(2, 1, false), // edge 4: api -> spa ("5. 200 OK Receipt")
    ]);

    let hints = CardGridOptions::default().compact_mixed_scopes(true);
    let output =
        layout_with_hints(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();

    // Verify user (Row 0) and psp (Row 1) are stacked left of b1.
    let b1_rect = output.groups[0].rect;
    assert!(output.nodes[0].x + output.nodes[0].width < b1_rect.x);
    assert!(output.nodes[4].x + output.nodes[4].width < b1_rect.x);
    assert!(output.nodes[0].y + output.nodes[0].height < output.nodes[4].y);

    // 1. Edge 0 ("1. Taps Pay") is dead straight horizontally.
    let e0 = &output.edges[0].points;
    let y0 = e0[0].y;
    assert!(
        e0.iter().all(|p| (p.y - y0).abs() < 1e-6),
        "edge 0 (1. Taps Pay) must be dead straight horizontally, got {e0:?}"
    );

    // 2. Edge 2 ("3. Authorize & Webhook") exits b1:Left at Row 1 (psp's contact Y)
    //    and runs straight from b1:Left to psp:Right.
    let e2 = &output.edges[2].points;
    let stitch = output
        .border_stitches
        .iter()
        .find(|s| s.edge == EdgeId(2) && s.group == GroupId(0))
        .expect("edge 2 must stitch at b1");
    assert_eq!(stitch.side, Side::Left);
    let stitch_pt = e2[stitch.point];
    let psp_contact = *e2.last().unwrap();
    assert!(
        (stitch_pt.y - psp_contact.y).abs() < 1e-6,
        "edge 2 must exit b1:Left at psp's Row 1 Y ({}), got stitch={stitch_pt:?}, e2={e2:?}",
        psp_contact.y
    );

    // 3. Edge 2 has 0 crossings with edge 0 ("1. Taps Pay").
    for l0 in e0.windows(2) {
        for l2 in e2.windows(2) {
            assert!(
                !legs_cross([l0[0], l0[1]], [l2[0], l2[1]]),
                "edge 2 must not cross edge 0: l0={l0:?}, l2={l2:?}"
            );
        }
    }
}
