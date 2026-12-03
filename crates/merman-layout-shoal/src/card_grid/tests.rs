use super::{CardGridGeometryProfile, CardGridLayout, CardGridOptions, layout, place};
use crate::grid::{Hierarchy, Metrics};
use crate::work::Work;
use crate::{
    EdgeId, EdgeSpec, Graph, GroupId, GroupSpec, LayoutError, LayoutOutput, MarkerMetrics, NodeId,
    NodeSpec, NoopWorkControl, Options, Point, PortSideHint, Rect, RoutePoint, Side, Size,
    WidthPolicy, WorkControl, WorkError,
};
use std::num::NonZeroU32;

pub(crate) fn geometry(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
    control: &mut impl WorkControl,
) -> Result<crate::LayoutGeometry, LayoutError> {
    let CardGridLayout::Placed(candidate) = layout(graph, options, hints, control)? else {
        panic!("the test did not request port span checks");
    };
    Ok(candidate.geometry)
}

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

fn placement(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
) -> (LayoutOutput, Vec<[Vec<f64>; 2]>) {
    placement_with_expansion(graph, options, hints, &[])
}

fn placement_with_expansion(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
    scope_expansion: &[f64],
) -> (LayoutOutput, Vec<[Vec<f64>; 2]>) {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut hierarchy = Hierarchy::new(graph, &mut work).unwrap();
    place::group_items(&mut hierarchy, &mut work).unwrap();
    let mut metrics = Metrics::new(options);
    let projections = hierarchy
        .edges_for_cards(graph, &mut metrics, hints.profile, &mut work)
        .unwrap();
    let demands = place::caption_demands(
        graph,
        &hierarchy,
        &projections,
        metrics,
        options,
        hints.profile,
        &mut work,
    )
    .unwrap();
    let place::Placement {
        drawing, gutters, ..
    } = place::place(
        graph,
        &hierarchy,
        &projections,
        &demands,
        metrics,
        options,
        hints,
        scope_expansion,
        &mut work,
    )
    .unwrap();
    (drawing, gutters)
}

#[test]
fn classic_single_card_boundary_keeps_baseline_geometry() {
    let mut graph = cards(1);
    graph.nodes[0].size.width = 216.0;
    graph.nodes[0].parent = Some(GroupId(0));
    let mut group = GroupSpec::new(0);
    group.title = Some(Size {
        width: 96.0,
        height: 18.0,
    });
    graph.groups.push(group);
    let hints = CardGridOptions::default().with_geometry_profile(CardGridGeometryProfile::Classic);
    let layout = geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
    assert_eq!(layout.groups[0].rect.width, 272.0);
    assert_eq!(layout.groups[0].rect.height, 146.0);
    assert_eq!(
        layout.groups[0].title_center,
        Some(Point { x: 136.0, y: 37.0 })
    );
    assert_eq!(
        layout.bounds,
        Size {
            width: 272.0,
            height: 146.0
        }
    );
}

#[test]
fn default_card_profile_rejects_a_foreign_runway_across_the_middle() {
    let mut graph = cards(4);
    graph.nodes[2].size.width = 120.0;
    let relation = |from, to| {
        let mut relation = edge(from, to);
        relation.source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 0.0,
        };
        relation.target_port = PortSideHint::FixedOffset {
            side: Side::Left,
            offset: 0.0,
        };
        relation
    };
    let mut blocker = relation(2, 3);
    blocker.start_marker = MarkerMetrics {
        length: 4.0,
        width: 4096.0,
    };
    graph.edges.extend([relation(0, 1), blocker]);
    let options = Options {
        routing: crate::RoutingStyle::Orthogonal,
        ..Default::default()
    };
    let solve = |hints| geometry(&graph, &options, hints, &mut NoopWorkControl);
    assert!(matches!(
        solve(CardGridOptions::default()),
        Err(LayoutError::Unroutable(_))
    ));
    assert_eq!(
        solve(CardGridOptions::default()),
        solve(CardGridOptions::default().with_geometry_profile(CardGridGeometryProfile::Native))
    );
    let classic =
        CardGridOptions::default().with_geometry_profile(CardGridGeometryProfile::Classic);
    let legacy = solve(classic).unwrap();
    let mark = legacy.edges[1].points[0];
    let [first, last] = [legacy.edges[0].points[1], legacy.edges[0].points[2]];
    assert!(first.x < mark.x && mark.x + blocker.start_marker.length < last.x);
}

#[test]
fn corridor_expansion_is_local_to_the_requested_scope() {
    let mut graph = cards(3);
    graph.groups.extend([GroupSpec::new(0), GroupSpec::new(1)]);
    graph.groups[0].padding.right = 60.0;
    graph.nodes[0].parent = Some(GroupId(0));
    graph.nodes[1].parent = Some(GroupId(0));
    graph.nodes[2].parent = Some(GroupId(1));

    let options = Options::default();
    let hints = CardGridOptions::with_column_limits(NonZeroU32::new(2), NonZeroU32::new(2))
        .prefer_columns(true, true);
    let (base, base_gutters) = placement(&graph, &options, hints);
    let (expanded, expanded_gutters) = placement_with_expansion(&graph, &options, hints, &[12.0]);
    let [first, second] = [base.groups[0].rect, expanded.groups[0].rect];
    assert_eq!(second.width - first.width, 36.0);
    assert_eq!(second.height - first.height, 24.0);
    assert_eq!(base.groups[1].rect.width, expanded.groups[1].rect.width);
    assert_eq!(base.groups[1].rect.height, expanded.groups[1].rect.height);
    assert_eq!(expanded.bounds.width - base.bounds.width, 36.0);
    assert_eq!(
        (expanded_gutters[0][0][0] - second.x) - (base_gutters[0][0][0] - first.x),
        6.0
    );
    assert_eq!(
        base_gutters[1][0][0] - base.groups[1].rect.x,
        expanded_gutters[1][0][0] - expanded.groups[1].rect.x
    );
    let card_gap =
        |drawing: &LayoutOutput| drawing.nodes[1].x - drawing.nodes[0].x - drawing.nodes[0].width;
    assert_eq!(card_gap(&expanded) - card_gap(&base), 12.0);
}

#[test]
fn native_boundary_tracks_clear_the_inner_turn_and_card_halo() {
    let mut graph = cards(2);
    for node in &mut graph.nodes {
        node.parent = Some(GroupId(0));
    }
    let mut group = GroupSpec::new(0);
    group.title = Some(Size {
        width: 96.0,
        height: 18.0,
    });
    graph.groups.push(group);
    let mut relation = edge(0, 1);
    relation.end_marker = MarkerMetrics {
        length: 5.5,
        width: 5.5,
    };
    graph.edges.push(relation);

    for (profile, separation) in [
        (CardGridGeometryProfile::Native, 8.0),
        (CardGridGeometryProfile::NativeHandDrawn, 10.0),
    ] {
        let mut options = Options::default();
        options.spacing.edge = separation;
        options.spacing.min_port_pitch = separation;
        let hints = CardGridOptions::default().with_geometry_profile(profile);
        let (drawing, gutters) = placement(&graph, &options, hints);
        let boundary = drawing.groups[0].rect;
        let [columns, rows] = &gutters[0];
        let [first, last] = [drawing.nodes[0], drawing.nodes[1]];
        let right_track = columns[columns.len() - 1];
        let bottom_track = rows[rows.len() - 1];
        let turn = profile.boundary_turn(separation);
        let clearance = profile.node_clearance(separation);
        assert_eq!(columns[0] - boundary.x, turn + separation);
        assert_eq!(boundary.x + boundary.width - right_track, turn + separation);
        assert!(rows[0] - boundary.y >= turn + separation);
        assert_eq!(
            boundary.y + boundary.height - bottom_track,
            turn + separation
        );
        assert!(first.x - columns[0] >= clearance);
        assert!(right_track - last.x - last.width >= clearance);
        assert!(first.y - rows[0] >= clearance);
        assert!(bottom_track - first.y - first.height >= clearance);
    }
}

#[test]
fn boundary_contacts_only_reserve_caption_room_on_the_shared_face() {
    let mut graph = cards(3);
    graph.nodes[0].seq = 1;
    graph.nodes[1].seq = 2;
    graph.nodes[2].seq = 0;
    graph.nodes[0].parent = Some(GroupId(0));
    graph.nodes[1].parent = Some(GroupId(0));
    graph.nodes[2].parent = Some(GroupId(1));
    graph.groups.extend([GroupSpec::new(0), GroupSpec::new(1)]);
    let mut caption = edge(0, 1);
    caption.label = Some(Size {
        width: 104.0,
        height: 20.0,
    });
    graph.edges.push(caption);
    let mut options = Options::default();
    options.spacing.edge = 8.0;
    let hints = CardGridOptions::with_column_limits(NonZeroU32::new(2), NonZeroU32::new(2))
        .prefer_columns(true, true);
    let gap = |graph: &Graph| {
        let (drawing, _) = placement(graph, &options, hints);
        drawing.nodes[1].x - drawing.nodes[0].x - drawing.nodes[0].width
    };
    let normal = gap(&graph);

    graph.edges.push(edge(2, 0));
    assert_eq!(gap(&graph), normal);

    graph.nodes[2].seq = 3;
    let caption_room = 104.0 + 2.0 * options.spacing.end_label_across;
    assert_eq!(gap(&graph), normal + caption_room);

    graph.edges[1].target_port = PortSideHint::Side(Side::Left);
    assert_eq!(gap(&graph), normal);
}

#[test]
fn blocked_vertical_exit_reserves_its_bypass_gutter() {
    let mut graph = cards(7);
    graph.groups.push(GroupSpec::new(0));
    for node in &mut graph.nodes[3..] {
        node.parent = Some(GroupId(0));
    }
    let mut caption = edge(3, 4);
    caption.label = Some(Size {
        width: 104.0,
        height: 20.0,
    });
    graph.edges.push(caption);
    let mut options = Options::default();
    options.spacing.edge = 8.0;
    let gap = |graph: &Graph| {
        let (drawing, _) = placement(graph, &options, CardGridOptions::default());
        drawing.nodes[4].x - drawing.nodes[3].x - drawing.nodes[3].width
    };
    let normal = gap(&graph);

    let mut transit = edge(5, 0);
    transit.source_port = PortSideHint::Side(Side::Top);
    graph.edges.push(transit);
    assert_eq!(gap(&graph), normal);

    graph.edges[1].target = NodeId(2).into();
    let caption_room = 104.0 + 2.0 * options.spacing.end_label_across;
    assert_eq!(gap(&graph), normal + caption_room);
}

#[test]
fn stacked_row_keeps_authored_order_when_targets_pull_the_other_way() {
    let mut graph = cards(6);
    for node in &mut graph.nodes[2..] {
        node.parent = Some(GroupId(0));
    }
    graph.groups.push(GroupSpec::new(0));
    graph
        .edges
        .extend([edge(0, 3), edge(0, 5), edge(1, 2), edge(1, 4)]);
    let hints = CardGridOptions::default().compact_mixed_scopes(true);
    let (drawing, _) = placement(&graph, &Options::default(), hints);
    let [first, second] = [drawing.nodes[0], drawing.nodes[1]];
    let boundary = drawing.groups[0].rect;
    assert_eq!(first.y, second.y);
    assert!(first.x + first.width <= second.x);
    assert!(first.y + first.height < boundary.y);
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
    let without = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    graph.edges[0].label = Some(Size {
        width: 38.0,
        height: 20.0,
    });
    let with = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert!(with.edges[0].label_center.is_some());
    assert_eq!(with.groups[0].rect.height, without.groups[0].rect.height);
}

#[test]
fn a_wide_caption_reserves_only_its_crossed_gutter() {
    let mut graph = cards(9);
    graph.edges.push(edge(0, 1));
    let options = Options::default();
    let without = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    graph.edges[0].label = Some(Size {
        width: 100.0,
        height: 20.0,
    });
    let with = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    let gap = |nodes: &[Rect], left: usize| nodes[left + 1].x - nodes[left].x;
    assert!(gap(&with.nodes, 0) > gap(&without.nodes, 0));
    assert_eq!(gap(&with.nodes, 1), gap(&without.nodes, 1));
    let row_gap = |nodes: &[Rect]| nodes[3].y - nodes[0].y;
    assert_eq!(row_gap(&with.nodes), row_gap(&without.nodes));
}

#[test]
fn parallel_caption_shelves_only_increase_their_column_pairs_row_gap() {
    let caption = |from, to| {
        let mut relation = edge(from, to);
        relation.label = Some(Size {
            width: 104.0,
            height: 42.0,
        });
        relation.end_marker = MarkerMetrics {
            length: 11.0,
            width: 11.0,
        };
        relation
    };
    let mut options = Options::default();
    options.spacing.edge = 8.0;
    let native_hints =
        CardGridOptions::with_column_limits(NonZeroU32::new(2), None).prefer_columns(true, false);
    for (measured_runway, expected_runway) in [(0.0, 22.0), (19.0, 19.0)] {
        let mut graph = cards(4);
        let captioned = |from, to| {
            let mut relation = caption(from, to);
            relation.set_marker_runways([0.0, measured_runway]);
            relation
        };
        let gaps = |graph: &Graph| {
            let layout = geometry(graph, &options, native_hints, &mut NoopWorkControl).unwrap();
            let [a, b, c, _] = layout.nodes.as_slice() else {
                panic!("expected four cards");
            };
            (b.x - a.x - a.width, c.y - a.y - a.height)
        };
        graph.edges.extend([captioned(0, 1), captioned(0, 2)]);
        let (x, y) = gaps(&graph);
        assert_eq!(
            x,
            104.0 + 2.0 * options.spacing.end_label_across + expected_runway + 8.0
        );

        // These captions fit beside one another in different columns of the same gutter.
        graph.edges.extend([captioned(1, 0), captioned(1, 3)]);
        assert_eq!(gaps(&graph), (x, y));

        // These two vertical captions share a column and need separate shelves.
        graph.edges.push(captioned(2, 0));
        assert_eq!(
            gaps(&graph),
            (x, y + 42.0 + 2.0 * options.spacing.end_label_across)
        );
    }
}

#[test]
fn automatic_card_rows_avoid_a_three_card_orphan_and_balance_four_cards() {
    let mut options = Options {
        capture_node_ranks: true,
        ..Options::default()
    };
    let ranks = |count, options: &Options, hints| {
        geometry(&cards(count), options, hints, &mut NoopWorkControl)
            .unwrap()
            .node_ranks
    };
    let auto = CardGridOptions::default();
    assert_eq!(ranks(3, &options, auto), [0, 0, 0]);
    assert_eq!(ranks(4, &options, auto), [0, 0, 1, 1]);
    let explicit =
        CardGridOptions::with_column_limits(NonZeroU32::new(2), None).prefer_columns(true, false);
    assert_eq!(ranks(3, &options, explicit), [0, 0, 1]);

    for (width, expected) in [(385.0, [0, 0, 0]), (280.0, [0, 0, 1])] {
        options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(width)
        });
        assert_eq!(ranks(3, &options, auto), expected);
    }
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
    let one = geometry(
        &graph,
        &options,
        CardGridOptions::with_column_limits(NonZeroU32::new(1), NonZeroU32::new(1)),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(one.node_ranks, [0, 1, 2, 0, 1, 2, 0, 1, 2]);
    assert!(
        one.groups
            .windows(2)
            .all(|pair| pair[0].rect.y < pair[1].rect.y)
    );
    let two = geometry(
        &graph,
        &options,
        CardGridOptions::with_column_limits(NonZeroU32::new(2), NonZeroU32::new(1)),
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
fn clearing_preferred_column_limits_restores_the_natural_rows() {
    let mut boundaries = Graph::default();
    boundaries.groups.extend((0..4).map(|seq| {
        let mut group = GroupSpec::new(seq);
        group.min_size = Size {
            width: 300.0,
            height: 80.0,
        };
        group
    }));
    let options = Options {
        capture_node_ranks: true,
        ..Options::default()
    };
    for (graph, cards) in [(cards(4), true), (boundaries, false)] {
        let solve = |hints| geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
        let natural = solve(CardGridOptions::default());
        let mut preferred =
            CardGridOptions::with_column_limits(NonZeroU32::new(4), NonZeroU32::new(4))
                .prefer_columns(cards, !cards);
        assert_ne!(solve(preferred), natural);
        if cards {
            preferred.card_columns = None;
        } else {
            preferred.boundary_columns = None;
        }
        assert_eq!(solve(preferred), natural);
    }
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
    let hints = CardGridOptions::with_column_limits(NonZeroU32::new(4), NonZeroU32::new(1))
        .prefer_columns(true, true);
    let wide = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert_eq!(wide.node_ranks, [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2]);
    assert!(wide.groups[0].rect.y > wide.nodes[11].y + wide.nodes[11].height);
    assert!(wide.groups[1].rect.y > wide.groups[0].rect.y + wide.groups[0].rect.height);

    options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 280.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: true,
        ..crate::FitWidthOptions::new(280.0)
    });
    let narrow = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert!(narrow.bounds.width <= 280.0);
    assert_eq!(narrow.node_ranks, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
    assert!(narrow.groups[1].rect.y > narrow.groups[0].rect.y + narrow.groups[0].rect.height);
}

fn dominant_boundary() -> Graph {
    let mut graph = cards(7);
    let mut group = GroupSpec::new(0);
    group.min_size = Size {
        width: 800.0,
        height: 560.0,
    };
    graph.groups.push(group);
    for node in &mut graph.nodes[..4] {
        node.size.height = 100.0;
    }
    for node in &mut graph.nodes[4..] {
        node.parent = Some(GroupId(0));
        node.size.height = 400.0;
    }
    for (from, to) in [(0, 4), (5, 3)] {
        let mut relation = edge(from, to);
        relation.label = Some(Size {
            width: 90.0,
            height: 20.0,
        });
        graph.edges.push(relation);
    }
    graph
}

#[test]
fn natural_mixed_scope_packs_a_card_column_beside_a_dominant_boundary() {
    let graph = dominant_boundary();
    let options = Options {
        capture_node_ranks: true,
        ..Options::default()
    };
    let layout = |options, hints| geometry(&graph, options, hints, &mut NoopWorkControl).unwrap();
    let hints = CardGridOptions::default();
    let stacked = layout(&options, hints);
    let compact = layout(&options, hints.compact_mixed_scopes(true));
    assert!(
        compact.bounds.width * compact.bounds.height
            <= stacked.bounds.width * stacked.bounds.height * 0.95
    );
    assert_eq!(&compact.node_ranks[..4], &[0, 1, 2, 3]);
    let boundary = compact.groups[0].rect;
    for card in &compact.nodes[..4] {
        assert!(card.x + card.width + 90.0 < boundary.x);
        assert!(card.y > boundary.y);
        assert!(card.y + card.height < boundary.y + boundary.height);
    }
    for (route, card) in compact.edges.iter().zip([0, 3]) {
        assert!(route.points.iter().any(|point| point.x == boundary.x));
        assert!(route.points.windows(2).all(|leg| {
            compact.nodes[..4]
                .iter()
                .enumerate()
                .all(|(index, &wall)| index == card || !crosses(wall, [leg[0], leg[1]]))
        }));
    }

    for (cards, boundaries) in [(true, false), (false, true)] {
        let explicit = CardGridOptions::with_column_limits(NonZeroU32::new(2), NonZeroU32::new(1))
            .prefer_columns(cards, boundaries);
        assert_eq!(
            layout(&options, explicit),
            layout(&options, explicit.compact_mixed_scopes(true))
        );
    }
    let fit = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 480.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(480.0)
        }),
        ..options
    };
    assert_eq!(
        layout(&fit, hints),
        layout(&fit, hints.compact_mixed_scopes(true))
    );
}

#[test]
fn clearing_a_preferred_limit_reenables_mixed_scope_compaction() {
    let graph = dominant_boundary();
    let options = Options::default();
    let solve = |hints| geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    let natural = solve(CardGridOptions::default().compact_mixed_scopes(true));
    for (card, boundary) in [(Some(2), None), (None, Some(1))] {
        let mut preferred = CardGridOptions::with_column_limits(
            card.and_then(NonZeroU32::new),
            boundary.and_then(NonZeroU32::new),
        )
        .prefer_columns(true, true)
        .compact_mixed_scopes(true);
        assert_ne!(solve(preferred), natural);
        preferred.card_columns = None;
        preferred.boundary_columns = None;
        assert_eq!(solve(preferred), natural);
    }
}

#[test]
fn positive_row_and_column_gaps_must_survive_card_grid_rounding() {
    const LARGE: f64 = (1_u64 << 60) as f64;
    for profile in [
        CardGridGeometryProfile::Classic,
        CardGridGeometryProfile::Native,
    ] {
        for (columns, first) in [
            (
                1,
                Size {
                    width: 1024.0,
                    height: LARGE,
                },
            ),
            (
                2,
                Size {
                    width: LARGE,
                    height: 1024.0,
                },
            ),
        ] {
            let graph = Graph {
                nodes: vec![
                    NodeSpec::new(first, 0),
                    NodeSpec::new(
                        Size {
                            width: 1024.0,
                            height: 1024.0,
                        },
                        1,
                    ),
                ],
                ..Default::default()
            };
            let hints = CardGridOptions::with_column_limits(NonZeroU32::new(columns), None)
                .prefer_columns(true, false)
                .with_geometry_profile(profile);
            assert!(
                matches!(
                    geometry(&graph, &Options::default(), hints, &mut NoopWorkControl),
                    Err(LayoutError::Precision(_)),
                ),
                "{profile:?}, {columns} columns"
            );
        }
    }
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
    let drawing = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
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
    let natural = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(natural.node_ranks, [0, 0, 0, 1, 1, 1, 2, 2, 2]);
    assert_eq!(natural.nodes[0].center().x, natural.nodes[3].center().x);
    assert_eq!(natural.nodes[0].center().y, natural.nodes[1].center().y);

    options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 240.0,
        allow_turn: false,
        turn_breakpoint: 640.0,
        fold_wide_ranks: true,
        ..crate::FitWidthOptions::new(240.0)
    });
    let narrow = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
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
        geometry(
            &graph,
            &options,
            CardGridOptions::default(),
            &mut NoopWorkControl
        )
        .unwrap()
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
    let output = geometry(
        &graph,
        &Options::default(),
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();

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
        let hints = CardGridOptions::with_column_limits(NonZeroU32::new(3), None)
            .prefer_columns(true, false);
        let layout = geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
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
    let hints = CardGridOptions::with_column_limits(NonZeroU32::new(3), NonZeroU32::new(2))
        .prefer_columns(true, true);
    let layout = geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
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
        let hints = CardGridOptions::with_column_limits(NonZeroU32::new(3), None)
            .prefer_columns(true, false);
        for with_branch in [false, true] {
            graph.edges.clear();
            graph.edges.push(wide_gap);
            if with_branch {
                graph.edges.push(adjacent);
            }
            graph.edges.push(skip);
            let layout =
                geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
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
    let hints =
        CardGridOptions::with_column_limits(NonZeroU32::new(2), None).prefer_columns(true, false);
    let output = geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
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
    let output = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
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

    let output = geometry(
        &graph,
        &Options::default(),
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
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
            output.edges[0].points[stitch.point as usize],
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

        fn charge(&mut self, _units: u64) -> Result<(), WorkError> {
            Err(WorkError::Interrupted)
        }
    }

    assert_eq!(
        geometry(
            &cards(9),
            &Options::default(),
            CardGridOptions::default(),
            &mut RefuseCharges
        ),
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
    let output = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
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
fn fit_width_keeps_two_cards_within_the_unframed_root_budget() {
    let mut graph = cards(2);
    for card in &mut graph.nodes {
        card.size.width = 100.0;
    }
    let options = Options {
        capture_node_ranks: true,
        ..Default::default()
    };
    let natural = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(natural.bounds.width, 244.0);
    assert_eq!(natural.node_ranks, [0, 0]);

    let options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 250.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(250.0)
        }),
        ..options
    };
    let fitted = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(fitted, natural);

    graph.groups.push(GroupSpec::new(0));
    for card in &mut graph.nodes {
        card.parent = Some(GroupId(0));
    }
    let enclosed = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert!(enclosed.bounds.width <= 250.0);
    assert_eq!(enclosed.node_ranks, [0, 1]);
}

fn width_trial_cards() -> (Graph, Options) {
    let mut graph = cards(2);
    for card in &mut graph.nodes {
        card.size.width = 100.0;
    }
    let options = Options {
        capture_node_ranks: true,
        spacing: crate::Spacing {
            node: 44.0,
            ..Default::default()
        },
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 250.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(250.0)
        }),
        ..Default::default()
    };
    (graph, options)
}

#[test]
fn fit_width_keeps_a_routed_card_row_within_its_ink_budget() {
    let (mut graph, options) = width_trial_cards();
    let mut relation = edge(0, 1);
    relation.shaft_width = 2.0;
    relation.end_marker = crate::MarkerMetrics {
        length: 8.0,
        width: 6.0,
    };
    graph.edges.push(relation);

    let drawing = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(drawing.node_ranks, [0, 0]);
    assert_eq!(drawing.bounds.width, 244.0);
    assert!(
        drawing.edges[0]
            .points
            .iter()
            .all(|p| (0.0..=244.0).contains(&p.x))
    );
}

#[test]
fn fit_width_retries_when_the_exterior_shaft_ink_exceeds_the_budget() {
    let (mut graph, mut options) = width_trial_cards();
    let mut relation = edge(0, 0);
    let port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: 0.0,
    };
    relation.source_port = port;
    relation.target_port = port;
    relation.shaft_width = 16.0;
    graph.edges.push(relation);
    let natural = geometry(
        &graph,
        &Options {
            width_policy: WidthPolicy::Natural,
            ..options
        },
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(natural.node_ranks, [0, 0]);
    options.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: natural.bounds.width + 4.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: true,
        ..crate::FitWidthOptions::new(natural.bounds.width + 4.0)
    });
    let CardGridLayout::Placed(candidate) = layout(
        &graph,
        &options,
        CardGridOptions::default().with_port_span_checks(true),
        &mut NoopWorkControl,
    )
    .unwrap() else {
        panic!("fixed loop ports should fit on the card")
    };
    assert_eq!(candidate.geometry.node_ranks, [0, 1]);
    assert_eq!(
        candidate.painted_width,
        candidate.geometry.bounds.width + 8.0
    );
}

#[test]
fn fit_width_retries_when_a_routed_loop_overhangs_the_card_row() {
    let (mut graph, options) = width_trial_cards();
    let mut relation = edge(0, 0);
    let port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: 0.0,
    };
    relation.source_port = port;
    relation.target_port = port;
    graph.edges.push(relation);
    let natural = Options {
        width_policy: WidthPolicy::Natural,
        ..options
    };
    let layout = geometry(
        &graph,
        &natural,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(layout.node_ranks, [0, 0]);
    assert_eq!(layout.bounds.width, 272.0);

    let fitted = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(fitted.node_ranks, [0, 1]);
    assert_eq!(fitted.bounds.width, 128.0);
    assert!(
        fitted.edges[0]
            .points
            .iter()
            .any(|point| point.x < fitted.nodes[0].x)
    );
}

#[test]
fn fit_width_retries_with_painted_node_outsets() {
    let (mut graph, options) = width_trial_cards();
    graph.fit_width_node_outsets = vec![[10.0, 0.0], [0.0, 10.0]];
    let CardGridLayout::Placed(candidate) = layout(
        &graph,
        &options,
        CardGridOptions::default().with_port_span_checks(true),
        &mut NoopWorkControl,
    )
    .unwrap() else {
        panic!("an edgeless card grid does not need port growth");
    };
    let fitted = candidate.geometry;
    assert_eq!(fitted.node_ranks, [0, 1]);
    assert_eq!(fitted.bounds.width, 100.0);
    assert_eq!(candidate.painted_width, 120.0);
}

#[test]
fn card_grid_rejects_invalid_fit_width_node_outsets() {
    let (mut graph, options) = width_trial_cards();
    for outsets in [
        vec![[1.0, 2.0]],
        vec![[f64::NAN, 0.0]; 2],
        vec![[0.0, -1.0]; 2],
    ] {
        graph.fit_width_node_outsets = outsets;
        assert!(matches!(
            geometry(
                &graph,
                &options,
                CardGridOptions::default(),
                &mut NoopWorkControl
            ),
            Err(LayoutError::InvalidInput("invalid FitWidth node outsets"))
        ));
    }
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
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 480.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(480.0)
        }),
        ..Options::default()
    };
    let hints =
        CardGridOptions::with_column_limits(NonZeroU32::new(4), None).prefer_columns(true, false);
    let drawing = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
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
        CardGridOptions::with_column_limits(NonZeroU32::new(20), None).prefer_columns(true, false);
    let many_drawing = geometry(&many, &options, many_hints, &mut NoopWorkControl).unwrap();
    assert!(
        many_drawing.bounds.width <= 480.0,
        "many width={}",
        many_drawing.bounds.width
    );
    let first_row = many_drawing.node_ranks.iter().filter(|&&r| r == 0).count();
    assert!(
        (3..=5).contains(&first_row),
        "expected 3-5 columns via exact column search, got {first_row}"
    );
}

#[test]
fn fit_width_finds_non_monotonic_column_count_counterexample() {
    // Non-monotonic counterexample: widths = 500 at indices 0 and 10, 50 elsewhere,
    // gap = 20, available = 1200 (max_width = 1216 with 8px margin on each side).
    // At c = 9, indices 0 and 10 land in columns 0 and 1 (total = 1510 > 1200).
    // At c = 10, indices 0 and 10 collide in column 0 (total = 1130 <= 1200).
    // With natural = 18 (> 17), binary search probed mid = 9, failed, and missed c = 10.
    let mut graph = Graph::default();
    for seq in 0..20u32 {
        graph.nodes.push(NodeSpec::new(
            Size {
                width: if seq == 0 || seq == 10 { 500.0 } else { 50.0 },
                height: 40.0,
            },
            seq,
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
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 1216.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(1216.0)
        }),
        ..Options::default()
    };
    let hints =
        CardGridOptions::with_column_limits(NonZeroU32::new(18), None).prefer_columns(true, false);
    let drawing = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert!(
        drawing.bounds.width <= 1216.0,
        "width={}",
        drawing.bounds.width
    );
    let first_row = drawing.node_ranks.iter().filter(|&&r| r == 0).count();
    assert_eq!(first_row, 10, "exact search must find c = 10");

    // When even c = 1 exceeds available width, fall back cleanly to 1 column.
    let too_narrow = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 200.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(200.0)
        }),
        ..options
    };
    let single = geometry(&graph, &too_narrow, hints, &mut NoopWorkControl).unwrap();
    assert_eq!(single.node_ranks.iter().filter(|&&r| r == 0).count(), 1);
}

#[test]
fn tight_c4_boundary_with_wide_caption_does_not_panic() {
    // Reproduces P0-1: labeled edge inside a tight scoped C4 container where
    // along_room clips cand.span into an empty interval (span[0] > span[1]).
    let mut graph = cards(2);
    graph.groups.push(GroupSpec::new(0));
    for node in &mut graph.nodes {
        node.parent = Some(GroupId(0));
    }
    let mut rel = edge(0, 1);
    rel.label = Some(Size {
        width: 260.0,
        height: 36.0,
    });
    graph.edges.push(rel);
    let options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 220.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(220.0)
        }),
        ..Options::default()
    };
    let solved = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert_eq!(solved.edges.len(), 1);
}

#[test]
fn g10_dynamic_birel_stacks_external_systems_above_the_boundary() {
    // Mirrors G10_c4_dynamic_birel_legend.mmd.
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
    let output = geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();

    let b1 = output.groups[0].rect;
    for card in [output.nodes[0], output.nodes[4]] {
        assert!(card.y + card.height < b1.y);
    }
    assert_eq!(output.nodes[0].y + 68.0, output.nodes[4].center().y);
    let row = &output.nodes[1..4];
    assert!(row.windows(2).all(|pair| pair[0].x < pair[1].x));
    assert!(row.iter().all(|card| card.y == row[0].y));
    for edge in [EdgeId(0), EdgeId(2)] {
        let stitch = output
            .border_stitches
            .iter()
            .find(|stitch| stitch.edge == edge && stitch.group == GroupId(0))
            .unwrap();
        assert_eq!(stitch.side, Side::Top);
    }
}

#[test]
fn four_nested_c4_boundaries_emit_no_micro_hairpin_uturns() {
    fn has_micro_hairpin(pts: &[RoutePoint], max_width: f64) -> Option<f64> {
        let mut clean = Vec::<RoutePoint>::new();
        for &p in pts {
            if clean
                .last()
                .is_some_and(|l| (l.x - p.x).abs() < 1e-9 && (l.y - p.y).abs() < 1e-9)
            {
                continue;
            }
            if clean.len() >= 2 {
                let a = clean[clean.len() - 2];
                let b = clean[clean.len() - 1];
                let same_x = (a.x - b.x).abs() < 1e-9 && (b.x - p.x).abs() < 1e-9;
                let same_y = (a.y - b.y).abs() < 1e-9 && (b.y - p.y).abs() < 1e-9;
                if (same_x && (b.y - a.y) * (p.y - b.y) > 0.0)
                    || (same_y && (b.x - a.x) * (p.x - b.x) > 0.0)
                {
                    clean.pop();
                }
            }
            clean.push(p);
        }
        for w in clean.windows(4) {
            let [a, b, c, d] = [w[0], w[1], w[2], w[3]];
            let (ab, bc, cd) = (
                (b.x - a.x, b.y - a.y),
                (c.x - b.x, c.y - b.y),
                (d.x - c.x, d.y - c.y),
            );
            let h = |v: (f64, f64)| v.1.abs() < 1e-9 && v.0.abs() > 1e-9;
            let v = |v: (f64, f64)| v.0.abs() < 1e-9 && v.1.abs() > 1e-9;
            if (h(ab) && v(bc) && h(cd) && ab.0 * cd.0 < 0.0)
                || (v(ab) && h(bc) && v(cd) && ab.1 * cd.1 < 0.0)
            {
                let width = bc.0.hypot(bc.1);
                if width <= max_width {
                    return Some(width);
                }
            }
        }
        None
    }

    let arrow = MarkerMetrics {
        length: 11.0,
        width: 10.0,
    };
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut rng = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state >> 32
    };
    let mut opts = Options::default();
    opts.spacing.node = 50.0;
    opts.spacing.rank = 50.0;
    opts.spacing.component = 50.0;
    let max_hairpin = opts.spacing.edge * 0.5;
    let hints = CardGridOptions::default().compact_mixed_scopes(true);

    // Deterministically sweep 4-nested C4 graphs with multi-edge border congestion.
    for case in 0..80 {
        let mut graph = Graph::default();
        for g in 0..4u32 {
            let mut grp = GroupSpec::new(g);
            if g > 0 {
                grp.parent = Some(GroupId(g - 1));
            }
            if case % 4 != 0 {
                grp.title = Some(Size {
                    width: 80.0 + (rng() % 120) as f64,
                    height: 22.0,
                });
            }
            grp.padding = crate::Insets {
                left: 20.0,
                top: 20.0,
                right: 20.0,
                bottom: 20.0,
            };
            graph.groups.push(grp);
        }
        let n_nodes = 4 + (case % 8) as u32;
        for i in 0..n_nodes {
            let mut n = NodeSpec::new(
                Size {
                    width: 216.0,
                    height: 110.0,
                },
                i,
            );
            n.parent = match i {
                0 => None,
                1 => Some(GroupId(3)),
                2 => Some(GroupId(2)),
                3 => Some(GroupId(1)),
                _ => {
                    let r = rng() % 5;
                    if r == 4 {
                        None
                    } else {
                        Some(GroupId(r as u32))
                    }
                }
            };
            graph.nodes.push(n);
        }
        let n_edges = 4 + (rng() % 12) as usize;
        for _ in 0..n_edges {
            let a = (rng() as usize) % (n_nodes as usize);
            let b = (rng() as usize) % (n_nodes as usize);
            if a == b {
                continue;
            }
            let mut e = edge(a as u32, b as u32);
            e.end_marker = arrow;
            if rng() % 3 == 0 {
                e.start_marker = arrow;
            }
            if rng() % 2 == 0 {
                e.label = Some(Size {
                    width: 80.0 + (rng() % 80) as f64,
                    height: 24.0,
                });
            }
            graph.edges.push(e);
        }
        let out = geometry(&graph, &opts, hints, &mut NoopWorkControl).unwrap();
        for (ei, e) in out.edges.iter().enumerate() {
            assert!(
                has_micro_hairpin(&e.points, max_hairpin).is_none(),
                "case {case} edge {ei} emitted a micro-hairpin U-turn (<= {max_hairpin}px): {:?}",
                e.points
            );
        }
    }
}

#[test]
fn indexed_flanking_places_many_external_cards_accurately_and_respects_work_budget() {
    struct Budget {
        used: u64,
        limit: Option<u64>,
    }

    impl WorkControl for Budget {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.used = self
                .used
                .checked_add(units)
                .ok_or(WorkError::ArithmeticOverflow)?;
            if self.limit.is_some_and(|limit| self.used > limit) {
                return Err(WorkError::Interrupted);
            }
            Ok(())
        }
    }

    // Build a tall dominant boundary with left and right interior columns, plus 12 external
    // cards (6 wired to the left interior column, 6 wired to the right interior column).
    let mut graph = Graph::default();
    let mut boundary = GroupSpec::new(0);
    boundary.padding.top = 350.0;
    boundary.min_size = Size {
        width: 640.0,
        height: 800.0,
    };
    graph.groups.push(boundary);

    // Interior cards 0..4 (2 columns x 2 rows spanning the boundary width).
    for seq in 0..4u32 {
        let mut inner = NodeSpec::new(
            Size {
                width: 216.0,
                height: 60.0,
            },
            seq,
        );
        inner.parent = Some(GroupId(0));
        graph.nodes.push(inner);
    }
    // External cards 4..16 (even indices connect to left column card 0, odd to right column card 1).
    for seq in 4..16u32 {
        graph.nodes.push(NodeSpec::new(
            Size {
                width: 80.0,
                height: 88.0,
            },
            seq,
        ));
        let target = if seq % 2 == 0 { 0 } else { 1 };
        graph.edges.push(edge(seq, target));
    }

    let hints = CardGridOptions::default().compact_mixed_scopes(true);
    let output = geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
    let b_rect = output.groups[0].rect;
    for (seq, &card) in output.nodes.iter().enumerate().take(16).skip(4) {
        if seq % 2 == 0 {
            assert!(
                card.x + card.width < b_rect.x,
                "left-wired card {seq} must flank left of boundary: card={card:?}, boundary={b_rect:?}"
            );
        } else {
            assert!(
                card.x > b_rect.x + b_rect.width,
                "right-wired card {seq} must flank right of boundary: card={card:?}, boundary={b_rect:?}"
            );
        }
        assert!(card.y >= b_rect.y && card.y + card.height <= b_rect.y + b_rect.height);
    }
    assert_eq!(
        output,
        geometry(&graph, &Options::default(), hints, &mut NoopWorkControl).unwrap()
    );

    // The same contacts save less than five percent beside a taller boundary.
    let mut taller = graph.clone();
    taller.groups[0].min_size.height = 900.0;
    let stacked = |graph| {
        geometry(
            graph,
            &Options::default(),
            CardGridOptions::default(),
            &mut NoopWorkControl,
        )
        .unwrap()
    };
    let compact =
        |graph| geometry(graph, &Options::default(), hints, &mut NoopWorkControl).unwrap();
    assert_eq!(compact(&taller), stacked(&taller));

    // The original area advantage is irrelevant once the boundary has its own child boundary.
    let mut nested = graph;
    let mut child = GroupSpec::new(1);
    child.parent = Some(GroupId(0));
    nested.groups.push(child);
    assert_eq!(compact(&nested), stacked(&nested));

    // Multi-scope many-card flanking graph: nested chain of 6 boundaries, each flanked by
    // 10 local sibling cards connected into the inner boundary, verifying deterministic
    // cancellation under a low work budget.
    let mut nested = Graph::default();
    let scopes = 6u32;
    for g in 0..scopes {
        let mut grp = GroupSpec::new(g);
        if g > 0 {
            grp.parent = Some(GroupId(g - 1));
        }
        grp.min_size = Size {
            width: 480.0,
            height: 600.0,
        };
        nested.groups.push(grp);
    }
    let mut seq = 0u32;
    // Two leaf nodes spanning the innermost boundary width.
    let inner_left = seq;
    for _ in 0..2 {
        let mut n = NodeSpec::new(
            Size {
                width: 216.0,
                height: 40.0,
            },
            seq,
        );
        n.parent = Some(GroupId(scopes - 1));
        nested.nodes.push(n);
        seq += 1;
    }
    let inner_right = inner_left + 1;
    // Add 10 external sibling cards per enclosing scope (root and groups 0..scopes-1).
    for scope_idx in 0..scopes {
        let parent = (scope_idx > 0).then(|| GroupId(scope_idx - 1));
        for k in 0..10u32 {
            let mut n = NodeSpec::new(
                Size {
                    width: 60.0,
                    height: 30.0,
                },
                seq,
            );
            n.parent = parent;
            nested.nodes.push(n);
            let target = if k % 2 == 0 { inner_left } else { inner_right };
            nested.edges.push(edge(seq, target));
            seq += 1;
        }
    }

    let mut measure = Budget {
        used: 0,
        limit: None,
    };
    let full = geometry(&nested, &Options::default(), hints, &mut measure).unwrap();
    assert!(measure.used > 0);
    // Low budget must interrupt cleanly during flanking / placement.
    let mut tight = Budget {
        used: 0,
        limit: Some(measure.used / 8),
    };
    assert_eq!(
        geometry(&nested, &Options::default(), hints, &mut tight),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
    // Unrestricted re-run still reproduces the exact same layout.
    assert_eq!(
        geometry(&nested, &Options::default(), hints, &mut NoopWorkControl).unwrap(),
        full
    );
}

#[test]
fn classic_perimeter_track_does_not_shift_under_loop_reserve() {
    let mut graph = cards(3);
    graph.groups.push(GroupSpec::new(0));
    for node in &mut graph.nodes {
        node.parent = Some(GroupId(0));
    }
    graph.edges.push(edge(0, 2));
    for _ in 0..2 {
        let mut loop_edge = edge(1, 1);
        loop_edge.source_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset: 0.0,
        };
        loop_edge.target_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset: 0.0,
        };
        graph.edges.push(loop_edge);
    }
    let options = Options::default();
    let hints = CardGridOptions::with_column_limits(NonZeroU32::new(3), None)
        .prefer_columns(true, false)
        .with_geometry_profile(CardGridGeometryProfile::Classic);
    let (drawing, gutters) = placement(&graph, &options, hints);
    let group_rect = drawing.groups[0].rect;
    // Classic perimeter track stays at base (root_wall / 2.0 == margin / 2.0 == 14.0),
    // unaffected by loop_reserve expansion.
    assert_eq!(gutters[0][1][0] - group_rect.y, 14.0);
    let routed = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert_eq!(routed.edges.len(), 3);
}

#[test]
fn native_curved_route_preserves_fixed_ports_beside_a_centered_title() {
    let mut graph = cards(1);
    graph.nodes[0].size = Size {
        width: 200.0,
        height: 80.0,
    };
    graph.nodes[0].parent = Some(GroupId(0));
    let mut group = GroupSpec::new(0);
    group.title = Some(Size {
        width: 40.0,
        height: 12.0,
    });
    group.title_position = crate::TitlePosition::TopCenter;
    graph.groups.push(group);
    let port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: -25.0,
    };
    let mut relation = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
    relation.source_port = port;
    relation.target_port = port;
    graph.edges.push(relation);
    let mut options = Options {
        routing: crate::RoutingStyle::Curved,
        ..Options::default()
    };
    options.spacing.edge = 8.0;

    let layout = geometry(
        &graph,
        &options,
        CardGridOptions::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    let group = &layout.groups[0];
    let card = layout.nodes[0];
    let points = &layout.edges[0].points;
    let x = group.rect.center().x - 25.0;
    assert_eq!(card.center().x - 25.0, x);
    assert_eq!(group.title_center.unwrap().x - 25.0, x);
    assert_eq!(points.first().unwrap().y, group.rect.y);
    assert_eq!(points.last().unwrap().y, card.y);
    assert!(points.iter().all(|point| point.x == x));
    assert!(points.windows(2).all(|pair| pair[0].y < pair[1].y));
}

#[test]
fn native_reserved_leads_allow_short_diverging_fixed_ports() {
    let mut graph = cards(2);
    let mut top = edge(0, 1);
    top.source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: -3.5,
    };
    top.target_port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: -20.0,
    };
    let mut bottom = edge(0, 1);
    bottom.source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 3.5,
    };
    bottom.target_port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: 20.0,
    };
    graph.edges.extend([top, bottom]);
    let mut options = Options::default();
    options.spacing.edge = 5.0;
    let hints =
        CardGridOptions::with_column_limits(NonZeroU32::new(2), None).prefer_columns(true, false);
    let routed = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert_eq!(routed.edges.len(), 2);
}

#[test]
fn native_card_grid_narrows_columns_when_wider_column_count_is_unroutable() {
    let mut graph = Graph::default();
    graph.nodes.push(NodeSpec::new(
        Size {
            width: 60.0,
            height: 40.0,
        },
        0,
    ));
    graph.nodes.push(NodeSpec::new(
        Size {
            width: 400.0,
            height: 40.0,
        },
        1,
    ));
    let mut loop_edge = edge(0, 0);
    loop_edge.source_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 0.0,
    };
    loop_edge.target_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 0.0,
    };
    loop_edge.start_marker = MarkerMetrics {
        length: 6.0,
        width: 200.0,
    };
    graph.edges.push(loop_edge);
    let options = Options {
        width_policy: WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 550.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(550.0)
        }),
        ..Options::default()
    };
    let hints =
        CardGridOptions::with_column_limits(NonZeroU32::new(2), None).prefer_columns(true, false);
    let routed = geometry(&graph, &options, hints, &mut NoopWorkControl).unwrap();
    assert!(routed.nodes[0].y < routed.nodes[1].y);
    assert!(routed.bounds.width <= 550.0);
}
