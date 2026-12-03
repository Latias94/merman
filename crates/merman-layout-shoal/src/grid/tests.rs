use super::*;
use crate::geom::Bounds;
use crate::{EdgeSpec, GroupSpec, KnotKind, NodeSpec, NoopWorkControl, Rect, RoutingStyle};

fn node(seq: u32, parent: Option<u32>) -> NodeSpec {
    let mut node = NodeSpec::new(
        Size {
            width: 60.0,
            height: 40.0,
        },
        seq,
    );
    node.parent = parent.map(GroupId);
    node
}

fn group(seq: u32, parent: Option<u32>) -> GroupSpec {
    let mut group = GroupSpec::new(seq);
    group.parent = parent.map(GroupId);
    group.title = Some(Size {
        width: 78.0,
        height: 20.0,
    });
    group
}

fn edge(source: u32, target: u32, a: Side, b: Side) -> EdgeSpec {
    let mut edge = EdgeSpec::new(NodeId(source).into(), NodeId(target).into());
    edge.source_port = PortSideHint::Side(a);
    edge.target_port = PortSideHint::Side(b);
    edge
}

fn solve(graph: &Graph, alignments: &[Alignment]) -> LayoutGeometry {
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        ..Default::default()
    };
    layout(
        graph,
        GridOptions {
            alignments,
            ..Default::default()
        },
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap()
}

fn at(knot: crate::RoutePoint) -> Point {
    Point {
        x: knot.x,
        y: knot.y,
    }
}

#[test]
fn grid_admission_rejects_layered_rank_constraints() {
    let graph = Graph {
        nodes: vec![node(0, None), node(1, None)],
        rank_constraints: vec![crate::RankConstraint::new(
            NodeId(0).into(),
            NodeId(1).into(),
            1,
        )],
        ..Default::default()
    };
    let options = Options::default();
    for result in [
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry),
        crate::card_grid::tests::geometry(
            &graph,
            &options,
            Default::default(),
            &mut NoopWorkControl,
        ),
    ] {
        assert!(matches!(result, Err(LayoutError::Unsupported(_))));
    }
}

#[test]
fn grid_admits_edge_projections_before_validating_the_batch() {
    let graph = Graph {
        nodes: vec![node(0, None)],
        edges: vec![edge(0, 1, Side::Right, Side::Left)],
        ..Default::default()
    };
    let mut hierarchy = Hierarchy::new(&graph, &mut Work::new(&mut NoopWorkControl)).unwrap();
    let mut metrics = Metrics::new(&Options::default());
    let mut control = Limit(0);
    let mut work = Work::new(&mut control);
    assert!(matches!(
        hierarchy.edges(&graph, &mut metrics, &mut work),
        Err(LayoutError::Work(WorkError::Interrupted)),
    ));
    assert!(matches!(
        reserve_batch::<Projection>(usize::MAX, &mut work),
        Err(LayoutError::Work(WorkError::ArithmeticOverflow)),
    ));
}

#[test]
fn four_faces_form_a_grid_and_keep_straight_routes() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..5).map(|i| node(i, None)).collect(),
        edges: vec![
            edge(0, 1, Side::Right, Side::Left),
            edge(0, 2, Side::Bottom, Side::Top),
            edge(0, 3, Side::Left, Side::Right),
            edge(0, 4, Side::Top, Side::Bottom),
        ],
        ..Default::default()
    };
    let solved = solve(&graph, &[]);
    let [center, right, bottom, left, top] = solved
        .nodes
        .iter()
        .map(|r| r.center())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert!(left.x < center.x && center.x < right.x && top.y < center.y && center.y < bottom.y);
    assert_eq!(
        (left.y, right.y, top.x, bottom.x),
        (center.y, center.y, center.x, center.x)
    );
    for path in &solved.edges {
        assert_eq!(path.points.len(), 4);
        assert!(path.points.iter().all(|p| p.axis == path.ports.0.axis()));
    }
    assert_eq!(solved, solve(&graph, &[]));
}

#[test]
fn grid_rows_align_asymmetric_node_anchors_and_keep_the_measured_height() {
    let mut service = node(0, None);
    service.size.height = 55.0;
    service.anchor_y = Some(20.0);
    let mut junction = node(1, None);
    junction.size = Size {
        width: 4.0,
        height: 8.0,
    };
    junction.anchor_y = Some(4.0);
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![service, junction],
        edges: vec![edge(0, 1, Side::Right, Side::Left)],
        ..Default::default()
    };

    let layout = solve(&graph, &[]);
    let [service, junction] = [layout.nodes[0], layout.nodes[1]];
    assert_eq!(service.y + 20.0, junction.y + 4.0);
    assert_eq!(layout.bounds.height, 55.0);
    assert!(layout.edges[0].points.iter().all(|p| p.y == 20.0));
}

#[test]
fn positive_node_spans_must_survive_grid_coordinate_rounding() {
    const LARGE: f64 = (1_u64 << 53) as f64;
    for (large, small) in [
        (
            Size {
                width: LARGE,
                height: 40.0,
            },
            Size {
                width: 0.5,
                height: 40.0,
            },
        ),
        (
            Size {
                width: 60.0,
                height: LARGE,
            },
            Size {
                width: 60.0,
                height: 0.5,
            },
        ),
    ] {
        let mut anchor = NodeSpec::new(large, 0);
        anchor.anchor_y = Some(large.height);
        let graph = Graph {
            direction: Direction::Right,
            nodes: vec![anchor, NodeSpec::new(small, 1)],
            ..Default::default()
        };
        let alignment = Alignment {
            first: NodeId(0),
            next: NodeId(1),
            axis: Axis::Horizontal,
        };
        assert_eq!(
            layout(
                &graph,
                GridOptions {
                    alignments: &[alignment],
                    ..Default::default()
                },
                &Options::default(),
                &mut NoopWorkControl
            )
            .map(|result| result.geometry),
            Err(PRECISION),
            "large={large:?}, small={small:?}",
        );
    }
}

#[test]
fn positive_track_gap_must_survive_grid_coordinate_rounding() {
    let mut first = node(0, None);
    first.size.width = (1_u64 << 60) as f64;
    let mut next = node(1, None);
    next.size.width = 1024.0;
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![first, next],
        ..Default::default()
    };
    let alignment = Alignment {
        first: NodeId(0),
        next: NodeId(1),
        axis: Axis::Horizontal,
    };
    let mut options = Options::default();
    options.spacing.rank = 48.0;
    assert_eq!(
        layout(
            &graph,
            GridOptions {
                alignments: &[alignment],
                ..Default::default()
            },
            &options,
            &mut NoopWorkControl
        )
        .map(|result| result.geometry),
        Err(PRECISION)
    );
}

#[test]
fn positive_sibling_group_gap_must_survive_padding_rounding() {
    let padding = (1_u64 << 60) as f64;
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..2)
            .map(|i| {
                let mut service = NodeSpec::new(
                    Size {
                        width: 1024.0,
                        height: 1024.0,
                    },
                    i,
                );
                service.parent = Some(GroupId(i));
                service
            })
            .collect(),
        groups: (0..2)
            .map(|i| {
                let mut group = GroupSpec::new(i);
                group.padding = crate::Insets {
                    left: padding,
                    right: padding,
                    top: padding,
                    bottom: padding,
                };
                group
            })
            .collect(),
        ..Default::default()
    };
    let mut options = Options::default();
    options.spacing.rank = 0.0;
    options.spacing.edge = 8.5;
    assert_eq!(
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl
        )
        .map(|result| result.geometry),
        Err(PRECISION),
    );
}

#[test]
fn automatic_top_title_keeps_the_center_entry_straight_between_two_fans() {
    let mut title = group(0, None);
    title.title = Some(Size {
        width: 40.0,
        height: 20.0,
    });
    title.title_position = crate::TitlePosition::TopAuto;
    title.padding = crate::Insets {
        left: 8.0,
        right: 8.0,
        top: 22.0,
        bottom: 8.0,
    };
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: (0..6)
            .map(|id| {
                let mut item = node(id, (id < 3).then_some(0));
                item.size = Size {
                    width: 16.0,
                    height: 36.0,
                };
                item
            })
            .collect(),
        groups: vec![title],
        ..Default::default()
    };
    for (from, to) in [(4, 1), (3, 0), (5, 2), (3, 0), (5, 2)] {
        let mut branch = edge(from, to, Side::Bottom, Side::Top);
        branch.source_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset: 0.0,
        };
        graph.edges.push(branch);
    }
    let alignments = [
        (0, 1, Axis::Horizontal),
        (1, 2, Axis::Horizontal),
        (3, 4, Axis::Horizontal),
        (4, 5, Axis::Horizontal),
        (3, 0, Axis::Vertical),
        (4, 1, Axis::Vertical),
        (5, 2, Axis::Vertical),
    ]
    .map(|(first, next, axis)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis,
    });
    let options = Options {
        bus_routing: false,
        ..Default::default()
    };
    let solved = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    let x = solved.nodes[1].center().x;
    let route = &solved.edges[0].points;
    assert!(route.iter().all(|knot| knot.x == x), "{route:?}");
    assert!(route.windows(2).all(|pair| pair[0].y < pair[1].y));
    let stitch = solved
        .border_stitches
        .iter()
        .find(|stitch| stitch.edge == crate::EdgeId(0))
        .unwrap();
    assert_eq!(
        (stitch.side, route[stitch.point as usize].y),
        (Side::Top, solved.groups[0].rect.y)
    );
    let title_left = solved.groups[0].title_center.unwrap().x - 20.0;
    let title_right = title_left + 40.0;
    assert!(
        (title_left - x).max(x - title_right) >= options.spacing.edge,
        "automatic title spans {title_left}..{title_right}, spine at {x}"
    );

    graph.groups[0].title_position = crate::TitlePosition::TopCenter;
    let centered = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert_eq!(centered.groups[0].title_center.unwrap().x, x);
    assert!(centered.edges[0].points.iter().any(|knot| knot.x != x));
}

#[test]
fn declared_rows_and_columns_take_precedence_over_conflicting_wires() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..4).map(|i| node(i, Some(0))).collect(),
        groups: vec![group(0, None)],
        edges: vec![
            edge(0, 1, Side::Bottom, Side::Top),
            edge(1, 2, Side::Bottom, Side::Right),
            edge(2, 3, Side::Right, Side::Left),
        ],
        ..Default::default()
    };
    let align = |first, next, axis| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis,
    };
    let solved = solve(
        &graph,
        &[
            align(0, 1, Axis::Horizontal),
            align(2, 3, Axis::Horizontal),
            align(0, 2, Axis::Vertical),
            align(1, 3, Axis::Vertical),
        ],
    );
    let [a, b, c, d] = solved
        .nodes
        .iter()
        .map(|r| r.center())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert!(a.x < b.x && a.y < c.y);
    assert_eq!((a.y, c.y), (b.y, d.y));
    assert_eq!((a.x, b.x), (c.x, d.x));
    assert_eq!(solved.edges[0].ports, (Side::Bottom, Side::Top));
}

#[test]
fn transitive_alignments_keep_both_axes_across_unequal_group_spans() {
    let authored = [
        (1, 5, Axis::Horizontal),
        (6, 4, Axis::Vertical),
        (0, 1, Axis::Horizontal),
        (0, 3, Axis::Vertical),
        (0, 2, Axis::Horizontal),
        (3, 4, Axis::Horizontal),
        (2, 4, Axis::Vertical),
    ];
    for transpose in [false, true] {
        let graph = Graph {
            nodes: [None, Some(0), None, None, Some(1), Some(0), Some(1)]
                .into_iter()
                .enumerate()
                .map(|(seq, parent)| node(seq as u32, parent))
                .collect(),
            groups: vec![group(0, None), group(1, None)],
            ..Default::default()
        };
        let alignments = authored.map(|(first, next, axis)| Alignment {
            first: NodeId(first),
            next: NodeId(next),
            axis: if transpose {
                match axis {
                    Axis::Horizontal => Axis::Vertical,
                    Axis::Vertical => Axis::Horizontal,
                }
            } else {
                axis
            },
        });
        let output = solve(&graph, &alignments);
        for alignment in &alignments {
            let (a, b) = (
                output.nodes[alignment.first.0 as usize].center(),
                output.nodes[alignment.next.0 as usize].center(),
            );
            match alignment.axis {
                Axis::Horizontal => {
                    assert_eq!(a.y, b.y, "{alignment:?}");
                    assert!(a.x < b.x);
                }
                Axis::Vertical => {
                    assert_eq!(a.x, b.x, "{alignment:?}");
                    assert!(a.y < b.y);
                }
            }
        }
        for &outer in &[output.groups[0].rect, output.groups[1].rect] {
            for &id in &[0, 2, 3] {
                assert!(!Bounds::of(outer).overlaps_strictly(Bounds::of(output.nodes[id])));
            }
        }
        assert_eq!(output, solve(&graph, &alignments));
    }
}

#[test]
fn cross_group_alignments_reflow_independently_packed_child_tracks() {
    let graph = Graph {
        nodes: (0..7)
            .map(|seq| node(seq, Some(u32::from(seq >= 3))))
            .collect(),
        groups: vec![group(0, None), group(1, None)],
        ..Default::default()
    };
    let natural = solve(&graph, &[]);
    assert_eq!(natural.nodes[0].center().y, natural.nodes[1].center().y);
    assert!(natural.nodes[3].center().y < natural.nodes[6].center().y);
    let alignments = [(0, 3), (1, 6)].map(|(first, next)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis: Axis::Horizontal,
    });
    let aligned = solve(&graph, &alignments);
    for Alignment { first, next, .. } in alignments {
        let a = aligned.nodes[first.0 as usize].center();
        let b = aligned.nodes[next.0 as usize].center();
        assert_eq!(a.y, b.y);
        assert!(a.x < b.x);
    }
    assert!(
        !Bounds::of(aligned.groups[0].rect).overlaps_strictly(Bounds::of(aligned.groups[1].rect))
    );
    assert_eq!(aligned, solve(&graph, &alignments));
}

#[test]
fn declared_star_alignment_packs_513_nodes_within_its_work_budget() {
    let graph = Graph {
        nodes: (0..513).map(|seq| node(seq, None)).collect(),
        ..Default::default()
    };
    let alignments: Vec<_> = (1..513)
        .map(|next| Alignment {
            first: NodeId(0),
            next: NodeId(next),
            axis: Axis::Horizontal,
        })
        .collect();
    let drawing = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &Options::default(),
        &mut Limit(100_000),
    )
    .map(|result| result.geometry)
    .unwrap();
    assert_eq!(drawing.nodes.len(), 513);
    for pair in drawing.nodes.windows(2) {
        assert_eq!(pair[0].center().y, pair[1].center().y);
        assert!(pair[0].x + pair[0].width <= pair[1].x);
    }
}

#[test]
fn cross_group_alignment_reverses_an_infeasible_sibling_separation() {
    let graph = Graph {
        nodes: [Some(0), Some(0), Some(1), Some(1), None]
            .into_iter()
            .enumerate()
            .map(|(seq, parent)| node(seq as u32, parent))
            .collect(),
        groups: vec![group(0, None), group(1, None)],
        ..Default::default()
    };
    let alignments = [
        (0, 2, Axis::Vertical),
        (1, 4, Axis::Vertical),
        (4, 3, Axis::Horizontal),
    ]
    .map(|(first, next, axis)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis,
    });
    let drawing = solve(&graph, &alignments);
    let [
        top_right,
        top_left,
        bottom_right,
        bottom_middle,
        bottom_left,
    ] = std::array::from_fn(|index| drawing.nodes[index].center());
    assert_eq!(top_right.x, bottom_right.x);
    assert!(top_right.y < bottom_right.y);
    assert_eq!(top_left.x, bottom_left.x);
    assert!(top_left.y < bottom_left.y);
    assert_eq!(bottom_left.y, bottom_middle.y);
    assert!(bottom_left.x < bottom_middle.x);
    for (node, spec) in drawing.nodes.iter().zip(&graph.nodes) {
        for (index, group) in drawing.groups.iter().enumerate() {
            if spec.parent == Some(GroupId(index as u32)) {
                assert!(contains(group.rect, *node));
            } else {
                assert!(!Bounds::of(group.rect).overlaps_strictly(Bounds::of(*node)));
            }
        }
    }
    assert!(
        !Bounds::of(drawing.groups[0].rect).overlaps_strictly(Bounds::of(drawing.groups[1].rect))
    );
    assert_eq!(drawing, solve(&graph, &alignments));
}

#[test]
fn fit_width_repacks_cross_group_alignment_tracks() {
    let graph = Graph {
        nodes: (0..7)
            .map(|seq| node(seq, Some(u32::from(seq >= 3))))
            .collect(),
        groups: vec![group(0, None), group(1, None)],
        ..Default::default()
    };
    let alignments = [(0, 3), (1, 6)].map(|(first, next)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis: Axis::Horizontal,
    });
    let max_width = 500.0;
    assert!(solve(&graph, &alignments).bounds.width > max_width);
    let options = Options {
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &options,
        &mut Limit(50_000),
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(fitted.bounds.width <= max_width, "{:?}", fitted.bounds);
    for Alignment { first, next, .. } in alignments {
        let first = fitted.nodes[first.0 as usize].center();
        let next = fitted.nodes[next.0 as usize].center();
        assert_eq!(first.y, next.y);
        assert!(first.x < next.x);
    }
    assert!(
        !Bounds::of(fitted.groups[0].rect).overlaps_strictly(Bounds::of(fitted.groups[1].rect))
    );
}

#[test]
fn fit_width_reflows_narrow_aligned_groups_beside_a_wide_sibling() {
    let mut graph = Graph {
        nodes: (0..8)
            .map(|seq| node(seq, Some(if seq == 7 { 2 } else { u32::from(seq >= 3) })))
            .collect(),
        groups: (0..3).map(|seq| group(seq, None)).collect(),
        ..Default::default()
    };
    graph.nodes[7].size.width = 440.0;
    let alignments = [(0, 3), (1, 6)].map(|(first, next)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis: Axis::Horizontal,
    });
    let max_width = 700.0;
    assert!(solve(&graph, &alignments).bounds.width > max_width);
    let options = Options {
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let draw = || {
        layout(
            &graph,
            GridOptions {
                alignments: &alignments,
                ..Default::default()
            },
            &options,
            &mut Limit(50_000),
        )
        .map(|result| result.geometry)
        .unwrap()
    };
    let fitted = draw();
    assert!(fitted.bounds.width <= max_width, "{:?}", fitted.bounds);
    for Alignment { first, next, .. } in alignments {
        let a = fitted.nodes[first.0 as usize].center();
        let b = fitted.nodes[next.0 as usize].center();
        assert_eq!(a.y, b.y);
        assert!(a.x < b.x);
    }
    for (index, group) in fitted.groups.iter().enumerate() {
        assert!(
            fitted.groups[..index]
                .iter()
                .all(|peer| { !Bounds::of(peer.rect).overlaps_strictly(Bounds::of(group.rect)) })
        );
    }
    assert_eq!(fitted, draw());
}

#[test]
fn cross_group_alignment_packs_unrelated_sibling_group_without_depth_exhaustion() {
    // 23 nodes, 0 edges, 3 root groups: G0={7..22}, G1={0,1,2}, G2={3,4,5,6},
    // with horizontal cross-group alignments 0->3 and 1->6.
    let nodes = (0..23u32)
        .map(|seq| {
            let parent = match seq {
                0..=2 => Some(1),
                3..=6 => Some(2),
                _ => Some(0),
            };
            node(seq, parent)
        })
        .collect();
    let graph = Graph {
        nodes,
        groups: vec![group(0, None), group(1, None), group(2, None)],
        ..Default::default()
    };
    let alignments = [(0, 3), (1, 6)].map(|(first, next)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis: Axis::Horizontal,
    });
    let drawing = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &Options::default(),
        &mut Limit(50_000),
    )
    .map(|result| result.geometry)
    .unwrap();
    for Alignment { first, next, .. } in alignments {
        let a = drawing.nodes[first.0 as usize].center();
        let b = drawing.nodes[next.0 as usize].center();
        assert_eq!(a.y, b.y);
        assert!(a.x < b.x);
    }
    for (i, a) in drawing.nodes.iter().enumerate() {
        for b in &drawing.nodes[i + 1..] {
            assert!(!Bounds::of(*a).overlaps_strictly(Bounds::of(*b)));
        }
    }
    for (i, a) in drawing.groups.iter().enumerate() {
        for b in &drawing.groups[i + 1..] {
            assert!(!Bounds::of(a.rect).overlaps_strictly(Bounds::of(b.rect)));
        }
    }
}

#[test]
fn reverse_acyclic_alignment_chain_solves_in_linear_work() {
    let n = 512u32;
    let graph = Graph {
        nodes: (0..n).map(|seq| node(seq, None)).collect(),
        ..Default::default()
    };
    let alignments: Vec<_> = (1..n)
        .map(|i| Alignment {
            first: NodeId(i),
            next: NodeId(i - 1),
            axis: Axis::Horizontal,
        })
        .collect();
    let drawing = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &Options::default(),
        &mut Limit(100_000),
    )
    .map(|result| result.geometry)
    .unwrap();
    for i in 1..n as usize {
        assert!(drawing.nodes[i].x < drawing.nodes[i - 1].x);
        assert_eq!(drawing.nodes[i].center().y, drawing.nodes[i - 1].center().y);
    }
}

#[test]
fn grid_rejects_self_referential_alignment() {
    let graph = Graph {
        nodes: vec![node(0, None)],
        ..Default::default()
    };
    for axis in [Axis::Horizontal, Axis::Vertical] {
        let alignment = Alignment {
            first: NodeId(0),
            next: NodeId(0),
            axis,
        };
        assert!(matches!(
            layout(
                &graph,
                GridOptions {
                    alignments: &[alignment],
                    ..Default::default()
                },
                &Options::default(),
                &mut NoopWorkControl
            )
            .map(|result| result.geometry),
            Err(LayoutError::InvalidInput(_))
        ));
    }
}

#[test]
fn contradictory_alignment_order_is_diagnosed_before_routing() {
    let graph = Graph {
        nodes: vec![node(0, None), node(1, None)],
        ..Default::default()
    };
    let alignments = [(0, 1), (1, 0)].map(|(first, next)| Alignment {
        first: NodeId(first),
        next: NodeId(next),
        axis: Axis::Horizontal,
    });
    assert!(matches!(
        layout(
            &graph,
            GridOptions {
                alignments: &alignments,
                ..Default::default()
            },
            &Options::default(),
            &mut NoopWorkControl
        )
        .map(|result| result.geometry),
        Err(LayoutError::InvalidInput(_))
    ));
}

fn contains(outer: Rect, inner: Rect) -> bool {
    let (a, b) = (Bounds::of(outer), Bounds::of(inner));
    a.x[0] <= b.x[0] && a.x[1] >= b.x[1] && a.y[0] <= b.y[0] && a.y[1] >= b.y[1]
}

#[test]
fn authored_spine_is_placed_before_junction_fan_in() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..6).map(|i| node(i, Some(0))).collect(),
        groups: vec![group(0, None)],
        edges: (0..4)
            .map(|i| edge(i, i + 1, Side::Bottom, Side::Top))
            .chain((0..5).map(|i| edge(i, 5, Side::Right, Side::Left)))
            .collect(),
        ..Default::default()
    };
    let solved = solve(&graph, &[]);
    let spine = &solved.nodes[..5];
    assert!(spine.windows(2).all(|pair| {
        let [upper, lower] = [pair[0].center(), pair[1].center()];
        upper.x == lower.x && upper.y < lower.y
    }));
    let median = spine[2].center();
    let junction = solved.nodes[5].center();
    assert!(junction.x > median.x);
    assert_eq!(junction.y, median.y);
}

#[test]
fn explicit_junction_links_yield_to_a_spine_with_one_link_per_face() {
    let graph = Graph {
        nodes: (0..5).map(|i| node(i, None)).collect(),
        edges: vec![
            edge(0, 3, Side::Right, Side::Left),
            edge(0, 1, Side::Bottom, Side::Top),
            edge(3, 4, Side::Bottom, Side::Top),
            edge(1, 2, Side::Right, Side::Left),
        ],
        ..Default::default()
    };
    let hints = GridOptions {
        junctions: &[NodeId(3)],
        ..Default::default()
    };
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    let solved = layout(&graph, hints, &options, &mut Limit(10_000))
        .map(|result| result.geometry)
        .unwrap();
    let [first, turn, last] = std::array::from_fn(|i| solved.nodes[i].center());
    assert_eq!(first.x, turn.x);
    assert_eq!(turn.y, last.y);
    assert!(first.y < turn.y && turn.x < last.x);
}

#[test]
fn fit_width_stacks_linked_groups_and_preserves_local_rows_and_ports() {
    let mut cross = edge(1, 2, Side::Right, Side::Left);
    cross.source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 7.0,
    };
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![
            node(0, Some(1)),
            node(1, Some(1)),
            node(2, Some(2)),
            node(3, Some(2)),
        ],
        groups: vec![group(0, None), group(1, Some(0)), group(2, Some(0))],
        edges: vec![
            edge(0, 1, Side::Right, Side::Left),
            cross,
            edge(2, 3, Side::Right, Side::Left),
        ],
        ..Default::default()
    };
    let alignments = [
        Alignment {
            first: NodeId(0),
            next: NodeId(1),
            axis: Axis::Horizontal,
        },
        Alignment {
            first: NodeId(2),
            next: NodeId(3),
            axis: Axis::Horizontal,
        },
    ];
    let natural = solve(&graph, &alignments);
    let width_options = |max_width| Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let solve_at = |max_width, alignments: &[Alignment]| {
        layout(
            &graph,
            GridOptions {
                alignments,
                ..Default::default()
            },
            &width_options(max_width),
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry)
        .unwrap()
    };
    assert_eq!(solve_at(natural.bounds.width + 1.0, &alignments), natural);
    let fitted = solve_at(420.0, &alignments);
    assert_eq!(
        layout(
            &graph,
            GridOptions {
                alignments: &alignments,
                ..Default::default()
            },
            &width_options(420.0),
            &mut Limit(20_000)
        )
        .map(|result| result.geometry),
        Ok(fitted.clone())
    );
    let [_, upper, lower] = fitted.groups.as_slice() else {
        panic!("missing nested groups");
    };
    assert!(upper.rect.y + upper.rect.height < lower.rect.y);
    assert!(fitted.bounds.width <= 420.0, "{:?}", fitted.bounds);
    assert!(fitted.bounds.width < natural.bounds.width);
    assert_eq!(fitted.direction, graph.direction);
    assert_eq!(fitted.node_ranks, natural.node_ranks);
    for pair in fitted.nodes.as_chunks::<2>().0 {
        assert!(pair[0].x < pair[1].x);
        assert_eq!(pair[0].center().y, pair[1].center().y);
    }
    let route = &fitted.edges[1];
    assert_eq!(route.ports, (Side::Right, Side::Left));
    let start = at(route.points[0]);
    assert!(face(start, fitted.nodes[1], Side::Right));
    assert_eq!(start.y, fitted.nodes[1].center().y + 7.0);
    assert!(face(
        at(*route.points.last().unwrap()),
        fitted.nodes[2],
        Side::Left
    ));
    let stitches: Vec<_> = fitted
        .border_stitches
        .iter()
        .map(|stitch| (stitch.edge, stitch.group, stitch.side))
        .collect();
    assert_eq!(
        stitches,
        [
            (crate::EdgeId(1), GroupId(1), Side::Bottom),
            (crate::EdgeId(1), GroupId(2), Side::Top),
        ]
    );
    let mut locked = alignments.to_vec();
    locked.push(Alignment {
        first: NodeId(1),
        next: NodeId(2),
        axis: Axis::Horizontal,
    });
    let locked = solve_at(420.0, &locked);
    assert!(locked.nodes[1].x < locked.nodes[2].x);
    assert_eq!(locked.nodes[1].center().y, locked.nodes[2].center().y);
}

#[test]
fn fit_width_wraps_group_columns_using_local_node_widths() {
    let mut wide = node(0, None);
    wide.size.width = 108.0;
    let graph = Graph {
        nodes: std::iter::once(wide)
            .chain((1..=6).map(|seq| node(seq, Some(0))))
            .collect(),
        groups: vec![group(0, None)],
        ..Default::default()
    };
    let alignments = [Alignment {
        first: NodeId(1),
        next: NodeId(2),
        axis: Axis::Vertical,
    }];
    let max_width = 250.0;
    let natural = solve(&graph, &alignments);
    assert!(natural.groups[0].rect.width > max_width);

    let options = Options {
        routing: RoutingStyle::Orthogonal,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(fitted.bounds.width <= max_width, "{:?}", fitted.bounds);
    let [first, below, beside, wrapped] = std::array::from_fn(|i| fitted.nodes[i + 1].center());
    assert_eq!(first.x, below.x);
    assert!(first.y < below.y && below.y < wrapped.y);
    assert_eq!(first.y, beside.y);
    assert!(first.x < beside.x);
}

#[test]
fn fit_width_wraps_a_scope_using_child_boundary_widths() {
    let child = |seq| {
        let mut group = GroupSpec::new(seq);
        group.parent = Some(GroupId(0));
        group.min_size = Size {
            width: 100.0,
            height: 40.0,
        };
        group
    };
    let graph = Graph {
        groups: vec![GroupSpec::new(0), child(1), child(2)],
        ..Default::default()
    };
    let max_width = 190.0;
    let natural = solve(&graph, &[]);
    assert!(natural.bounds.width > max_width);
    assert!(natural.groups[1].rect.x < natural.groups[2].rect.x);

    let options = Options {
        routing: RoutingStyle::Orthogonal,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(fitted.bounds.width <= max_width, "{:?}", fitted.bounds);
    let (upper, lower) = (fitted.groups[1].rect, fitted.groups[2].rect);
    assert_eq!(upper.x, lower.x);
    assert!(upper.y + upper.height < lower.y);
}

#[test]
fn fit_width_turns_only_folded_point_junction_ports() {
    for (source, target, down, up) in [
        (Side::Right, Side::Left, Side::Bottom, Side::Top),
        (Side::Left, Side::Right, Side::Top, Side::Bottom),
    ] {
        let mut entry = edge(0, 1, source, target);
        entry.source_port = PortSideHint::FixedOffset {
            side: source,
            offset: 7.0,
        };
        let mut middle = edge(1, 2, source, target);
        middle.target_port = PortSideHint::FixedOffset {
            side: target,
            offset: 0.0,
        };
        let mut exit = edge(2, 3, source, target);
        exit.end_marker = crate::MarkerMetrics {
            length: 6.0,
            width: 4.0,
        };
        let graph = Graph {
            direction: Direction::Right,
            nodes: vec![
                node(0, None),
                NodeSpec::new(Size::default(), 1),
                NodeSpec::new(Size::default(), 2),
                NodeSpec::new(
                    Size {
                        width: 8.0,
                        height: 8.0,
                    },
                    3,
                ),
                node(4, None),
            ],
            edges: vec![entry, middle, exit, edge(3, 4, source, target)],
            ..Default::default()
        };
        let junctions = [NodeId(1), NodeId(2), NodeId(3)];
        let solve = |width_policy| {
            layout(
                &graph,
                GridOptions {
                    junctions: &junctions,
                    ..Default::default()
                },
                &Options {
                    width_policy,
                    routing: RoutingStyle::Orthogonal,
                    ..Default::default()
                },
                &mut NoopWorkControl,
            )
            .map(|result| result.geometry)
            .unwrap()
        };
        let fit_width = |max_width| {
            crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
                ..crate::FitWidthOptions::new(max_width)
            })
        };
        let natural = solve(crate::WidthPolicy::Natural);
        assert!(
            natural
                .edges
                .iter()
                .all(|edge| edge.ports == (source, target))
        );
        assert_eq!(solve(fit_width(natural.bounds.width + 1.0)), natural);

        let fitted = solve(fit_width(140.0));
        assert_eq!(fitted.edges[0].ports, (source, up));
        assert_eq!(fitted.edges[1].ports, (down, up));
        assert_eq!(fitted.edges[2].ports, (down, target));
        assert_eq!(fitted.edges[3].ports, (source, target));
        let start = at(fitted.edges[0].points[0]);
        assert!(face(start, fitted.nodes[0], source));
        assert_eq!(start.y, fitted.nodes[0].center().y + 7.0);
        let marked = at(*fitted.edges[2].points.last().unwrap());
        assert!(face(marked, fitted.nodes[3], target));

        let [first, second] = [fitted.nodes[1].center(), fitted.nodes[2].center()];
        let shaft = &fitted.edges[1].points;
        assert_eq!(at(shaft[0]), first);
        assert_eq!(at(*shaft.last().unwrap()), second);
        let sign = normal(down).1 as f64;
        assert!(sign * (second.y - first.y) > 0.0);
        assert!(shaft.iter().all(|point| point.x == first.x));
        assert!(
            shaft
                .windows(2)
                .all(|pair| sign * (pair[1].y - pair[0].y) >= 0.0)
        );
    }
}

#[test]
fn folded_point_junctions_turn_both_contacts_when_an_alignment_places_the_middle_link() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![
            node(0, None),
            NodeSpec::new(Size::default(), 1),
            NodeSpec::new(Size::default(), 2),
            node(3, None),
        ],
        edges: vec![
            edge(0, 1, Side::Right, Side::Left),
            edge(1, 2, Side::Right, Side::Left),
            edge(2, 3, Side::Right, Side::Left),
        ],
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions {
            alignments: &[Alignment {
                first: NodeId(1),
                next: NodeId(2),
                axis: Axis::Vertical,
            }],
            junctions: &[NodeId(1), NodeId(2)],
            ..Default::default()
        },
        &Options {
            routing: RoutingStyle::Orthogonal,
            width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width: 140.0,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
                ..crate::FitWidthOptions::new(140.0)
            }),
            ..Default::default()
        },
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    let j1 = fitted.nodes[1].center();
    let j2 = fitted.nodes[2].center();
    assert_eq!(j1.x, j2.x);
    assert!(j1.y < j2.y);
    for (route, expected) in fitted.edges.iter().zip([
        (Side::Right, Side::Top),
        (Side::Bottom, Side::Top),
        (Side::Bottom, Side::Left),
    ]) {
        assert_eq!(route.ports, expected, "{:?}", fitted.nodes);
    }
    assert!(fitted.edges[1].points.iter().all(|point| point.x == j1.x));
}

#[test]
fn fit_width_counts_the_routed_overhang_and_discards_unused_margins() {
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: vec![node(0, None), node(1, None)],
        edges: vec![edge(0, 1, Side::Right, Side::Left)],
        ..Default::default()
    };
    let max_width = 175.0;
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let fit = |graph: &Graph| {
        layout(
            graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry)
        .unwrap()
    };
    let straight = solve(&graph, &[]);
    assert_eq!(straight.bounds.width, 168.0);
    assert_eq!(fit(&graph), straight);

    graph.edges.push(edge(1, 1, Side::Right, Side::Right));
    let natural = solve(&graph, &[]);
    assert_eq!(natural.nodes, straight.nodes);
    assert_eq!(natural.bounds.width, 182.0);
    let fitted = fit(&graph);
    assert!(fitted.bounds.width <= max_width, "{:?}", fitted.bounds);
    assert_eq!(fitted.nodes[0].x, fitted.nodes[1].x);
    assert_eq!(fitted.edges[1].ports, (Side::Right, Side::Right));
}

#[test]
fn fit_width_retries_a_fold_when_routing_overhangs_its_columns() {
    let graph = Graph {
        nodes: (0..4).map(|seq| node(seq, None)).collect(),
        edges: vec![edge(1, 1, Side::Right, Side::Right)],
        ..Default::default()
    };
    let max_width = 175.0;
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(fitted.bounds.width <= max_width, "{:?}", fitted.bounds);
    assert!(fitted.nodes.iter().all(|node| node.x == fitted.nodes[0].x));
    assert_eq!(fitted.edges[0].ports, (Side::Right, Side::Right));
}

#[test]
fn fit_width_validates_grid_node_outsets() {
    let (_, options) = painted_width_fixture();
    for outsets in [vec![[0.0; 2]; 2], vec![[f64::NAN, 0.0]], vec![[0.0, -1.0]]] {
        let graph = Graph {
            nodes: vec![node(0, None)],
            fit_width_node_outsets: outsets,
            ..Default::default()
        };
        assert!(matches!(
            layout(
                &graph,
                GridOptions::default(),
                &options,
                &mut NoopWorkControl
            )
            .map(|result| result.geometry),
            Err(LayoutError::InvalidInput("invalid FitWidth node outsets"))
        ));
    }
}

#[test]
fn fit_width_folds_for_metered_node_outsets() {
    let mut graph = Graph {
        nodes: vec![node(0, None), node(1, None)],
        ..Default::default()
    };
    let max_width = solve(&graph, &[]).bounds.width;
    graph.fit_width_node_outsets = vec![[10.0, 0.0], [0.0, 10.0]];
    let options = Options {
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let budget = 20_000;
    let mut meter = Limit(budget);
    let fitted = layout(&graph, GridOptions::default(), &options, &mut meter)
        .map(|result| result.geometry)
        .unwrap();
    assert_eq!(fitted.nodes[0].x, fitted.nodes[1].x);
    assert!(
        crate::geom::width_with_node_outsets(
            fitted.bounds.width,
            &fitted.nodes,
            &graph.fit_width_node_outsets,
        ) <= max_width
    );
    assert_eq!(
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut Limit(budget - meter.0 - 1)
        )
        .map(|result| result.geometry),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
}

fn painted_width_fixture() -> (Graph, Options) {
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![node(0, Some(0)), node(1, Some(0))],
        groups: vec![group(0, None)],
        edges: vec![edge(0, 1, Side::Right, Side::Left)],
        ..Default::default()
    };
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        bus_routing: false,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 10_000.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(10_000.0)
        }),
        ..Default::default()
    };
    (graph, options)
}

#[test]
fn painted_width_admits_nodes_groups_and_route_points_before_the_callback() {
    let (graph, options) = painted_width_fixture();
    let mut baseline = Limit(100_000);
    let raw = layout(&graph, GridOptions::default(), &options, &mut baseline)
        .map(|result| result.geometry)
        .unwrap();
    let required = 100_000 - baseline.0;
    let visits = raw.nodes.len()
        + raw.groups.len()
        + 2 * raw.edges.len() // Count the preflight and the callback's edge traversal.
        + raw.edges.iter().map(|edge| edge.points.len()).sum::<usize>();
    let called = std::cell::Cell::new(false);
    let solve = |budget| {
        layout(
            &graph,
            GridOptions {
                allow_folds: true,
                painted_width: Some(&|drawing| {
                    called.set(true);
                    drawing.bounds.width
                }),
                ..GridOptions::default()
            },
            &options,
            &mut Limit(budget),
        )
    };
    assert!(matches!(
        solve(required + visits as u64 - 1),
        Err(LayoutError::Work(WorkError::Interrupted)),
    ));
    assert!(!called.get());
    assert_eq!(solve(required + visits as u64).unwrap().geometry, raw);
    assert!(called.get());
}

#[test]
fn painted_width_cancellation_cannot_publish_a_drawing() {
    use std::cell::Cell;

    struct Cancelled<'a>(&'a Cell<bool>);
    impl WorkControl for Cancelled<'_> {
        fn check(&mut self) -> Result<(), WorkError> {
            if self.0.get() {
                return Err(WorkError::Interrupted);
            }
            Ok(())
        }

        fn charge(&mut self, _: u64) -> Result<(), WorkError> {
            Ok(())
        }
    }

    let (graph, options) = painted_width_fixture();
    let cancelled = Cell::new(false);
    let result = layout(
        &graph,
        GridOptions {
            allow_folds: true,
            painted_width: Some(&|drawing| {
                cancelled.set(true);
                drawing.bounds.width
            }),
            ..GridOptions::default()
        },
        &options,
        &mut Cancelled(&cancelled),
    );
    assert!(cancelled.get());
    assert!(matches!(
        result,
        Err(LayoutError::Work(WorkError::Interrupted))
    ));
}

#[test]
fn compact_columns_charge_for_neighboring_groups_in_a_wide_row() {
    let solve = |count| {
        let graph = Graph {
            nodes: (0..count).map(|id| node(id, Some(id))).collect(),
            groups: (0..count).map(GroupSpec::new).collect(),
            ..Default::default()
        };
        let alignments: Vec<_> = (1..count)
            .map(|i| Alignment {
                first: NodeId(i - 1),
                next: NodeId(i),
                axis: Axis::Horizontal,
            })
            .collect();
        let options = Options {
            width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width: 1.0,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: false,
                ..crate::FitWidthOptions::new(1.0)
            }),
            ..Default::default()
        };
        let budget = 500_000;
        let mut limit = Limit(budget);
        let fitted = layout(
            &graph,
            GridOptions {
                alignments: &alignments,
                ..Default::default()
            },
            &options,
            &mut limit,
        )
        .map(|result| result.geometry)
        .unwrap();
        for pair in fitted.groups.windows(2) {
            let [left, right] = [pair[0].rect, pair[1].rect];
            assert_eq!(left.y, right.y);
            assert_eq!(right.x - left.x - left.width, 42.0);
        }
        budget - limit.0
    };
    let small = solve(128);
    let large = solve(256);
    assert!(large * 2 < small * 5, "{small} units grew to {large}");
}

#[test]
fn compact_columns_contain_a_wide_child_on_a_shorter_row() {
    let mut parent = GroupSpec::new(0);
    parent.padding = crate::Insets {
        top: 20.0,
        right: 20.0,
        bottom: 20.0,
        left: 20.0,
    };
    let mut child = GroupSpec::new(1);
    child.parent = Some(GroupId(0));
    child.min_size.width = 230.0;
    let nodes = [1, 0, 0].into_iter().enumerate().map(|(index, owner)| {
        let mut node = node(index as u32, Some(owner));
        node.size.width = 50.0;
        node
    });
    let graph = Graph {
        nodes: nodes.collect(),
        groups: vec![parent, child],
        ..Default::default()
    };
    let aligned = [Alignment {
        first: NodeId(1),
        next: NodeId(2),
        axis: Axis::Horizontal,
    }];
    let options = Options {
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 260.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(260.0)
        }),
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions {
            alignments: &aligned,
            ..Default::default()
        },
        &options,
        &mut Limit(20_000),
    )
    .map(|result| result.geometry)
    .unwrap();
    let parent = fitted.groups[0].rect;
    let child = fitted.groups[1].rect;
    assert!(child.y + child.height < fitted.nodes[1].y);
    let parent_bounds = Bounds::of(parent);
    let child_bounds = Bounds::of(child);
    for (outer, inner) in [
        (parent_bounds.x, child_bounds.x),
        (parent_bounds.y, child_bounds.y),
    ] {
        assert!(
            outer[0] + 20.0 <= inner[0] && inner[1] + 20.0 <= outer[1],
            "{parent:?} must enclose {child:?} with the parent's padding"
        );
    }
}

#[test]
fn fit_width_keeps_the_original_grid_when_a_fold_invalidates_fixed_group_ports() {
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: vec![node(0, Some(0)), node(1, Some(1))],
        groups: (0..2).map(GroupSpec::new).collect(),
        ..Default::default()
    };
    graph.nodes[0].size = Size {
        width: 20.0,
        height: 20.0,
    };
    graph.nodes[1].size = Size {
        width: 20.0,
        height: 200.0,
    };
    let mut edge = EdgeSpec::new(GroupId(0).into(), GroupId(1).into());
    edge.source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 60.0,
    };
    edge.target_port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: 60.0,
    };
    graph.edges.push(edge);
    let natural = solve(&graph, &[]);
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 100.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: false,
            ..crate::FitWidthOptions::new(100.0)
        }),
        ..Default::default()
    };
    assert_eq!(
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl
        )
        .map(|result| result.geometry),
        Ok(natural)
    );
    graph.edges[0].source_port = PortSideHint::Side(Side::Right);
    let folded = layout(
        &graph,
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(folded.groups[0].rect.y + folded.groups[0].rect.height < folded.groups[1].rect.y);
}

#[test]
fn nested_and_empty_groups_pack_disjointly_and_keep_border_stitches() {
    let mut interior = edge(0, 2, Side::Right, Side::Left);
    interior.label = Some(Size {
        width: 45.0,
        height: 14.0,
    });
    let mut boundary = EdgeSpec::new(GroupId(0).into(), NodeId(1).into());
    boundary.source_port = PortSideHint::Side(Side::Left);
    boundary.target_port = PortSideHint::Side(Side::Left);
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![node(0, Some(1)), node(1, Some(0)), node(2, None)],
        groups: vec![group(0, None), group(1, Some(0)), group(2, None)],
        edges: vec![interior, boundary],
        ..Default::default()
    };
    let solved = solve(&graph, &[]);
    let outer = solved.groups[0].rect;
    let inner = solved.groups[1].rect;
    let empty = solved.groups[2].rect;
    assert!(
        contains(outer, inner)
            && contains(inner, solved.nodes[0])
            && contains(outer, solved.nodes[1])
    );
    assert!(!Bounds::of(outer).overlaps_strictly(Bounds::of(empty)));
    assert!(!Bounds::of(inner).overlaps_strictly(Bounds::of(solved.nodes[1])));
    assert!(!Bounds::of(outer).overlaps_strictly(Bounds::of(solved.nodes[2])));
    assert!(solved.edges[0].label_center.is_some());
    let [inner_border, outer_border] = solved.border_stitches.as_slice() else {
        panic!("missing nested stitches")
    };
    assert_eq!(
        (inner_border.group, outer_border.group),
        (GroupId(1), GroupId(0))
    );
    assert!(inner_border.point < outer_border.point);
    for stitch in &solved.border_stitches {
        let p = at(solved.edges[0].points[stitch.point as usize]);
        let rect = solved.groups[stitch.group.0 as usize].rect;
        assert!(contains(
            rect,
            Rect {
                x: p.x,
                y: p.y,
                ..Default::default()
            }
        ));
        assert!(
            p.x == rect.x
                || p.x == rect.x + rect.width
                || p.y == rect.y
                || p.y == rect.y + rect.height
        );
    }
    let route = &solved.edges[1].points;
    assert_eq!(route[0].x, outer.x);
    assert!(route[1].x > route[0].x && route[1].y == route[0].y);
}

#[test]
fn junction_wires_follow_the_group_contacts_retained_by_the_border_port_budget() {
    let mut connection = edge(0, 1, Side::Right, Side::Left);
    connection.source = GroupId(1).into();
    connection.target = GroupId(2).into();
    let mut inner = GroupSpec::new(1);
    inner.parent = Some(GroupId(0));
    let graph = Graph {
        direction: Direction::Right,
        nodes: vec![node(0, Some(1)), node(1, Some(2))],
        groups: vec![GroupSpec::new(0), inner, GroupSpec::new(2)],
        edges: vec![connection],
        ..Default::default()
    };
    let anchors = [[
        Some(GroupPortAnchor::Junction(NodeId(0))),
        Some(GroupPortAnchor::Junction(NodeId(1))),
    ]];

    for cap in [0, 1] {
        let mut options = Options {
            routing: RoutingStyle::Orthogonal,
            ..Default::default()
        };
        options.caps.max_border_ports = cap;
        let layout = layout(
            &graph,
            GridOptions {
                group_ports: &anchors,
                ..GridOptions::default()
            },
            &options,
            &mut NoopWorkControl,
        )
        .unwrap();
        assert_eq!(layout.geometry.border_stitches.len(), cap);
        let [source, target] = &layout.junction_wires[0].points;
        let edge = &layout.geometry.edges[0];
        if cap == 0 {
            assert!(source.is_empty());
            assert_eq!(
                layout.geometry.truncated_routes[0].source,
                GroupId(0).into()
            );
        } else {
            assert_eq!(at(source[0]), layout.geometry.nodes[0].center());
            assert_eq!(at(*source.last().unwrap()), at(edge.points[0]));
            assert!(layout.geometry.truncated_routes.is_empty());
        }
        assert_eq!(at(target[0]), at(*edge.points.last().unwrap()));
        assert_eq!(
            at(*target.last().unwrap()),
            layout.geometry.nodes[1].center()
        );
    }
}

#[test]
fn card_captions_clear_other_scopes_and_stay_near_their_relationships() {
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: vec![
            node(0, None),
            node(1, Some(1)),
            node(2, Some(1)),
            node(3, Some(0)),
        ],
        groups: vec![group(0, None), group(1, Some(0))],
        ..Default::default()
    };
    for (index, node) in graph.nodes.iter_mut().enumerate() {
        node.size = Size {
            width: 216.0,
            height: if index == 0 { 170.0 } else { 80.0 },
        };
    }
    for group in &mut graph.groups {
        group.title = Some(Size {
            width: 100.0,
            height: 26.0,
        });
    }
    let marker = crate::MarkerMetrics {
        length: 11.0,
        width: 11.0,
    };
    for (source, target, width, height) in
        [(0, 1, 310.0, 22.0), (1, 2, 80.0, 22.0), (1, 3, 110.0, 33.0)]
    {
        let mut relation = EdgeSpec::new(NodeId(source).into(), NodeId(target).into());
        relation.label = Some(Size { width, height });
        relation.end_marker = marker;
        if source == 0 {
            relation.start_marker = marker;
        }
        graph.edges.push(relation);
    }
    let mut options = Options::default();
    options.spacing.edge = 6.0;
    options.spacing.node = 50.0;
    options.spacing.rank = 50.0;
    let solve = || {
        crate::card_grid::tests::geometry(
            &graph,
            &options,
            Default::default(),
            &mut NoopWorkControl,
        )
        .unwrap()
    };
    let drawing = solve();
    let captions: Vec<_> = drawing
        .edges
        .iter()
        .zip(&graph.edges)
        .map(|(route, spec)| Bounds::centered(route.label_center.unwrap(), spec.label.unwrap()))
        .collect();
    for (i, caption) in captions.iter().enumerate() {
        for other in &captions[..i] {
            assert!(
                !caption.overlaps_strictly(*other),
                "captions from separate scopes overlap: {caption:?}, {other:?}"
            );
        }
    }
    for (i, caption) in captions.iter().enumerate() {
        for &card in &drawing.nodes {
            assert!(!caption.overlaps_strictly(Bounds::of(card)));
        }
        let center = drawing.edges[i].label_center.unwrap();
        let distance = drawing.edges[i]
            .points
            .windows(2)
            .map(|leg| {
                let segment = Bounds::between(at(leg[0]), at(leg[1]));
                (center.x - center.x.clamp(segment.x[0], segment.x[1]))
                    .hypot(center.y - center.y.clamp(segment.y[0], segment.y[1]))
            })
            .fold(f64::INFINITY, f64::min);
        assert!(
            // A wide caption beside a vertical leg naturally sits half its width from it.
            distance
                <= 120.0_f64.max(
                    (caption.x[1] - caption.x[0]) / 2.0 + options.spacing.end_label_across + 1e-9,
                ),
            "caption {i} is {distance}px from its relationship"
        );
    }
    assert_eq!(drawing, solve());
}

#[test]
fn tall_card_caption_fits_between_rows_at_the_same_width() {
    let mut graph = Graph {
        nodes: vec![node(0, Some(0)), node(1, Some(0))],
        groups: vec![group(0, None)],
        edges: vec![edge(0, 1, Side::Bottom, Side::Top)],
        ..Default::default()
    };
    for node in &mut graph.nodes {
        node.size = Size {
            width: 216.0,
            height: 80.0,
        };
    }
    let wire = &mut graph.edges[0];
    wire.end_marker = crate::MarkerMetrics {
        length: 11.0,
        width: 11.0,
    };
    let options = Options::default();
    let solve = |graph: &Graph| {
        let hints = crate::card_grid::CardGridOptions::with_column_limits(
            Some(std::num::NonZeroU32::MIN),
            None,
        );
        crate::card_grid::tests::geometry(graph, &options, hints, &mut NoopWorkControl).unwrap()
    };
    let unlabelled = solve(&graph);
    let size = Size {
        width: 184.0,
        height: 78.0,
    };
    graph.edges[0].label = Some(size);
    let drawing = solve(&graph);
    assert_eq!(drawing.bounds.width, unlabelled.bounds.width);
    let label = Bounds::centered(drawing.edges[0].label_center.unwrap(), size);
    let [upper, lower] = drawing.nodes.as_slice() else {
        panic!("expected two cards")
    };
    assert_eq!(upper.x, lower.x);
    assert!(label.y[0] > upper.y + upper.height && label.y[1] < lower.y);
    assert!(label.y[1] <= lower.y - graph.edges[0].end_marker.length);
}

#[test]
fn blocked_facing_ports_find_an_orthogonal_channel_around_the_middle_node() {
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..3).map(|i| node(i, None)).collect(),
        edges: vec![edge(0, 2, Side::Right, Side::Left)],
        ..Default::default()
    };
    let solved = solve(
        &graph,
        &[
            Alignment {
                first: NodeId(0),
                next: NodeId(1),
                axis: Axis::Horizontal,
            },
            Alignment {
                first: NodeId(1),
                next: NodeId(2),
                axis: Axis::Horizontal,
            },
        ],
    );
    let blocker = Bounds::of(solved.nodes[1]);
    let route = &solved.edges[0].points;
    assert!(route.len() > 4);
    for leg in route.windows(2) {
        let (a, b) = (at(leg[0]), at(leg[1]));
        assert!(a.x == b.x || a.y == b.y);
        assert!(!Bounds::between(a, b).overlaps_strictly(blocker));
    }
}

#[test]
fn placed_facing_peers_align_a_fanin_and_its_downstream_spine() {
    for (source, target, other_axis) in [
        (Side::Right, Side::Left, Axis::Vertical),
        (Side::Left, Side::Right, Axis::Vertical),
        (Side::Bottom, Side::Top, Axis::Horizontal),
        (Side::Top, Side::Bottom, Axis::Horizontal),
    ] {
        let graph = Graph {
            nodes: (0..5).map(|id| node(id, None)).collect(),
            edges: vec![
                edge(0, 3, source, target),
                edge(1, 3, source, target),
                edge(2, 3, source, target),
                edge(3, 4, source, target),
            ],
            ..Default::default()
        };
        let alignments = [0, 1].map(|id| Alignment {
            first: NodeId(id),
            next: NodeId(id + 1),
            axis: other_axis,
        });
        let output = solve(&graph, &alignments);
        let across = |rect: Rect| match other_axis {
            Axis::Horizontal => rect.center().x,
            Axis::Vertical => rect.center().y,
        };
        let coordinates: Vec<_> = output.nodes.iter().copied().map(across).collect();
        assert!(coordinates[..3].windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(coordinates[1], coordinates[3], "{source:?} {coordinates:?}");
        assert_eq!(coordinates[3], coordinates[4], "{source:?} {coordinates:?}");
    }
}

#[test]
fn natural_grid_reserves_an_inline_caption_between_facing_services() {
    for (source, target) in [(Side::Right, Side::Left), (Side::Bottom, Side::Top)] {
        let horizontal = source == Side::Right;
        let size = if horizontal {
            Size {
                width: 260.0,
                height: 18.0,
            }
        } else {
            Size {
                width: 70.0,
                height: 180.0,
            }
        };
        let mut route = edge(0, 1, source, target);
        route.label = Some(size);
        route.start_marker = crate::MarkerMetrics {
            length: 12.0,
            width: 9.0,
        };
        route.end_marker = crate::MarkerMetrics {
            length: 18.0,
            width: 9.0,
        };
        let graph = Graph {
            nodes: vec![node(0, None), node(1, None)],
            edges: vec![route],
            ..Default::default()
        };
        let result = solve(&graph, &[]);
        let label = Bounds::centered(result.edges[0].label_center.unwrap(), size);
        let start = result.nodes[0];
        let end = result.nodes[1];
        let (start, end, label) = if horizontal {
            (start.x + start.width, end.x, label.x)
        } else {
            (start.y + start.height, end.y, label.y)
        };
        assert!(label[0] >= start + 12.0, "{source:?} {start} {label:?}");
        assert!(label[1] <= end - 18.0, "{source:?} {end} {label:?}");
    }
}

#[test]
fn capped_visibility_routes_through_the_measured_grid_gutters() {
    let mut nodes: Vec<_> = (0..9).map(|i| node(i, None)).collect();
    nodes[3].size.width = 20.0;
    nodes[5].size.width = 20.0;
    let graph = Graph {
        direction: Direction::Right,
        nodes,
        edges: vec![edge(3, 5, Side::Right, Side::Left)],
        ..Default::default()
    };
    let mut alignments = Vec::new();
    for i in 0..9 {
        if i % 3 < 2 {
            alignments.push(Alignment {
                first: NodeId(i),
                next: NodeId(i + 1),
                axis: Axis::Horizontal,
            });
        }
        if i < 6 {
            alignments.push(Alignment {
                first: NodeId(i),
                next: NodeId(i + 3),
                axis: Axis::Vertical,
            });
        }
    }
    let mut options = Options::default();
    options.caps.max_ortho_grid_nodes = 0;
    let solved = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    let route = &solved.edges[0].points;
    assert!(route.len() >= 6);
    for leg in route.windows(2) {
        let (a, b) = (at(leg[0]), at(leg[1]));
        assert!(a.x == b.x || a.y == b.y);
        for &node in &solved.nodes {
            assert!(!Bounds::between(a, b).overlaps_strictly(Bounds::of(node)));
        }
    }
}

#[test]
fn opposite_boundary_leads_can_meet_at_one_point() {
    let mut wire = EdgeSpec::new(GroupId(0).into(), NodeId(0).into());
    wire.source_port = PortSideHint::Side(Side::Left);
    wire.target_port = PortSideHint::Side(Side::Left);
    wire.start_marker.length = 13.0;
    wire.end_marker.length = 13.0;
    let graph = Graph {
        nodes: vec![node(0, Some(0))],
        groups: vec![group(0, None)],
        edges: vec![wire],
        ..Default::default()
    };
    let solved = solve(&graph, &[]);
    let [start, joint, end] = solved.edges[0].points.as_slice() else {
        panic!("expected one shared lead knot");
    };
    assert_eq!(
        (start.x, end.x),
        (solved.groups[0].rect.x, solved.nodes[0].x)
    );
    assert_eq!((start.y, joint.y), (end.y, end.y));
    assert!(start.x < joint.x && joint.x < end.x);
}

#[test]
fn grid_uses_measured_runways_and_shaft_width_at_both_ends() {
    use crate::card_grid::{CardGridGeometryProfile, CardGridOptions, tests::geometry};

    let mut service = node(0, None);
    service.size.height = 120.0;
    let mut wire = edge(0, 0, Side::Right, Side::Right);
    wire.start_marker = crate::MarkerMetrics {
        length: 4.0,
        width: 5.0,
    };
    wire.end_marker = wire.start_marker;
    wire.set_marker_runways([80.0, 104.0]);
    wire.shaft_width = 48.0;
    let graph = Graph {
        nodes: vec![service],
        edges: vec![wire],
        ..Default::default()
    };
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    let runway = |points: &[crate::RoutePoint], at_end: bool| {
        let tip = points[if at_end { points.len() - 1 } else { 0 }];
        let straight = |p: &&crate::RoutePoint| p.y == tip.y;
        let first_bend = if at_end {
            points.iter().rev().take_while(straight).last()
        } else {
            points.iter().take_while(straight).last()
        }
        .unwrap();
        first_bend.x - tip.x
    };
    for layout in [
        solve(&graph, &[]),
        geometry(
            &graph,
            &options,
            CardGridOptions::default().with_geometry_profile(CardGridGeometryProfile::Native),
            &mut NoopWorkControl,
        )
        .unwrap(),
        geometry(
            &graph,
            &options,
            CardGridOptions::default().with_geometry_profile(CardGridGeometryProfile::Classic),
            &mut NoopWorkControl,
        )
        .unwrap(),
    ] {
        let points = &layout.edges[0].points;
        assert_eq!((points[0].y - points.last().unwrap().y).abs(), 48.0);
        assert!(runway(points, false) >= 80.0, "{points:?}");
        assert!(runway(points, true) >= 104.0, "{points:?}");
    }
}

#[test]
fn fixed_center_self_loops_take_distinct_outward_tiers() {
    use crate::card_grid::{CardGridGeometryProfile, CardGridOptions, tests::geometry};

    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
        for fixed in [false, true] {
            let mut service = node(0, Some(0));
            service.port_span = Some(0.0);
            let mut wire = edge(0, 0, side, side);
            if fixed {
                wire.source_port = PortSideHint::FixedOffset { side, offset: 0.0 };
                wire.target_port = wire.source_port;
            }
            let graph = Graph {
                nodes: vec![service],
                groups: vec![GroupSpec::new(0)],
                edges: vec![wire; 3],
                ..Default::default()
            };
            let (axis, sign) = normal(side);
            let outward = |p: crate::RoutePoint| [p.x, p.y][axis] * sign as f64;
            for drawing in [
                solve(&graph, &[]),
                geometry(
                    &graph,
                    &options,
                    CardGridOptions::default()
                        .with_geometry_profile(CardGridGeometryProfile::Native),
                    &mut NoopWorkControl,
                )
                .unwrap(),
            ] {
                let mut previous = 0.0;
                let anchor = at(drawing.edges[0].points[0]);
                assert!(face(anchor, drawing.nodes[0], side));
                for route in &drawing.edges {
                    let points = &route.points;
                    assert_eq!(at(points[0]), anchor);
                    assert_eq!(at(*points.last().unwrap()), anchor);
                    let depth = points
                        .iter()
                        .copied()
                        .map(outward)
                        .fold(f64::NEG_INFINITY, f64::max)
                        - outward(points[0]);
                    assert!(depth > previous, "{side:?} {fixed} {points:?}");
                    assert!(
                        points
                            .windows(2)
                            .all(|pair| pair[0].x == pair[1].x || pair[0].y == pair[1].y)
                    );
                    previous = depth;
                }
            }
        }
    }
}

#[test]
fn facing_fan_uses_distinct_tracks_within_its_work_budget() {
    use crate::ortho::OrthoSegment;

    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..80).map(|i| node(i, None)).collect(),
        edges: (1..80)
            .map(|i| edge(0, i, Side::Right, Side::Left))
            .collect(),
        ..Default::default()
    };
    let solved = layout(
        &graph,
        GridOptions::default(),
        &Options::default(),
        &mut Limit(50_000),
    )
    .map(|result| result.geometry)
    .unwrap();
    let tracks: Vec<_> = solved
        .edges
        .iter()
        .flat_map(|edge| {
            edge.points
                .windows(2)
                .filter_map(|leg| OrthoSegment::between(leg[0], leg[1]))
        })
        .filter(|leg| leg.axis == Axis::Vertical)
        .collect();
    assert_eq!(tracks.len(), 78);
    for (index, leg) in tracks.iter().enumerate() {
        assert!(
            tracks[..index].iter().all(|peer| {
                peer.fixed != leg.fixed || peer.max <= leg.min || leg.max <= peer.min
            })
        );
    }
}

#[test]
fn five_marked_junction_branches_nest_by_distance_without_crossings() {
    use crate::ortho::OrthoSegment;
    let mut graph = Graph {
        direction: Direction::Right,
        nodes: (0..5).map(|i| node(i, None)).collect(),
        edges: (0..4)
            .map(|i| edge(i, i + 1, Side::Bottom, Side::Top))
            .collect(),
        ..Default::default()
    };
    let mut hub = node(5, None);
    hub.size = Size {
        width: 6.0,
        height: 52.0,
    };
    graph.nodes.push(hub);
    for i in [0, 4, 1, 3, 2] {
        let mut branch = edge(i, 5, Side::Right, Side::Left);
        branch.end_marker = crate::MarkerMetrics {
            length: 10.0,
            width: 8.0,
        };
        branch.label = Some(Size {
            width: 12.0,
            height: 12.0,
        });
        graph.edges.push(branch);
    }
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    let hints = GridOptions {
        junctions: &[NodeId(5)],
        ..Default::default()
    };
    let mut control = NoopWorkControl;
    for _ in 0..2 {
        let result = layout(&graph, hints, &options, &mut control)
            .map(|result| result.geometry)
            .unwrap();
        let mut work = Work::new(&mut control);
        let tracks: Vec<_> = result.edges[4..]
            .iter()
            .map(|route| {
                let mut runs = Vec::new();
                OrthoSegment::visit_merged(&route.points, &mut work, |leg, _| {
                    runs.push(leg);
                    Ok(())
                })
                .unwrap();
                runs
            })
            .collect();
        for (i, route) in tracks.iter().enumerate() {
            for peer in &tracks[..i] {
                assert!(
                    route.iter().all(|a| peer.iter().all(|b| {
                        a.axis == b.axis
                            || !(a.min < b.fixed
                                && b.fixed < a.max
                                && b.min < a.fixed
                                && a.fixed < b.max)
                    })),
                    "crossing fan: {tracks:?}"
                );
            }
        }
        graph.edges[4..].reverse();
    }
}

fn fan(hub: Side, leaf: Side, incoming: bool) -> Graph {
    Graph {
        nodes: (0..7).map(|i| node(i, None)).collect(),
        edges: (1..7)
            .map(|i| {
                let mut branch = if incoming {
                    edge(i, 0, leaf, hub)
                } else {
                    edge(0, i, hub, leaf)
                };
                let port = PortSideHint::FixedOffset {
                    side: hub,
                    offset: 4.0,
                };
                if incoming {
                    branch.target_port = port;
                } else {
                    branch.source_port = port;
                }
                branch
            })
            .collect(),
        ..Default::default()
    }
}

fn face(at: Point, rect: Rect, side: Side) -> bool {
    match side {
        Side::Top => at.y == rect.y && (rect.x..=rect.x + rect.width).contains(&at.x),
        Side::Right => {
            at.x == rect.x + rect.width && (rect.y..=rect.y + rect.height).contains(&at.y)
        }
        Side::Bottom => {
            at.y == rect.y + rect.height && (rect.x..=rect.x + rect.width).contains(&at.x)
        }
        Side::Left => at.x == rect.x && (rect.y..=rect.y + rect.height).contains(&at.y),
    }
}

#[test]
fn clear_fan_shares_one_guarded_crossbar_on_all_four_faces() {
    for (hub, leaf) in [
        (Side::Right, Side::Left),
        (Side::Left, Side::Right),
        (Side::Bottom, Side::Top),
        (Side::Top, Side::Bottom),
    ] {
        for incoming in [false, true] {
            let mut graph = fan(hub, leaf, incoming);
            let marker = crate::MarkerMetrics {
                length: 12.0,
                width: 10.0,
            };
            if incoming {
                graph.edges[0].start_marker = marker;
            } else {
                graph.edges[0].end_marker = marker;
            }
            let result = solve(&graph, &[]);
            let hub_center = result.nodes[0].center();
            let axis = usize::from(hub.axis() == Axis::Vertical);
            let cross = |p: Point| [p.x, p.y][1 - axis];
            let along = |p: Point| [p.x, p.y][axis];
            let mut shelf = None;
            for (index, route) in result.edges.iter().enumerate() {
                let start = route.points[0];
                let end = *route.points.last().unwrap();
                let (hub_contact, leaf_contact) =
                    if incoming { (end, start) } else { (start, end) };
                assert!(face(at(hub_contact), result.nodes[0], hub));
                assert_eq!(cross(at(hub_contact)), cross(hub_center) + 4.0);
                assert!(face(at(leaf_contact), result.nodes[index + 1], leaf));
                assert!(route.shared_bus, "{hub:?} {leaf:?} {incoming}: {route:?}");
                assert!(route.points.iter().any(|p| p.kind == KnotKind::GapBoundary));
                for leg in route.points.windows(2) {
                    let (a, b) = (at(leg[0]), at(leg[1]));
                    if cross(a) != cross(b) {
                        assert_eq!(along(a), along(b));
                        assert_eq!(*shelf.get_or_insert(along(a)), along(a));
                    }
                    for &node in &result.nodes {
                        assert!(!Bounds::between(a, b).overlaps_strictly(Bounds::of(node)));
                    }
                }
            }
            assert!(shelf.is_some());
            assert_eq!(result, solve(&graph, &[]));
        }
    }
}

#[test]
fn grid_comb_falls_back_atomically_when_a_branch_or_budget_rejects_it() {
    let mut graph = fan(Side::Right, Side::Left, false);
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Default::default()
    };
    let mut unbundled = options;
    unbundled.bus_routing = false;
    let ordinary = |graph: &Graph, alignments: &[Alignment]| {
        layout(
            graph,
            GridOptions {
                alignments,
                ..Default::default()
            },
            &unbundled,
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry)
        .unwrap()
    };
    let fallback = layout(&graph, GridOptions::default(), &options, &mut Limit(50_000))
        .map(|result| result.geometry)
        .unwrap();
    assert_eq!(fallback, ordinary(&graph, &[]));

    let mut baseline = Limit(50_000);
    layout(&graph, GridOptions::default(), &unbundled, &mut baseline)
        .map(|result| result.geometry)
        .unwrap();
    let required = 50_000 - baseline.0;
    let mut budget = OptionalBudget {
        limit: Limit(required),
        first_trial: None,
        cancel_on_trial: false,
    };
    assert_eq!(
        layout(&graph, GridOptions::default(), &options, &mut budget)
            .map(|result| result.geometry)
            .unwrap(),
        fallback
    );
    assert_eq!(budget.first_trial, Some(0));

    budget = OptionalBudget {
        limit: Limit(50_000),
        first_trial: None,
        cancel_on_trial: true,
    };
    assert_eq!(
        layout(&graph, GridOptions::default(), &options, &mut budget).map(|result| result.geometry),
        Err(LayoutError::Work(WorkError::Interrupted))
    );

    graph.edges.last_mut().unwrap().source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: -4.0,
    };
    assert_eq!(solve(&graph, &[]).edges, ordinary(&graph, &[]).edges);
    graph = fan(Side::Right, Side::Left, false);

    graph.nodes.push(node(7, None));
    let alignments = [
        Alignment {
            first: NodeId(0),
            next: NodeId(7),
            axis: Axis::Horizontal,
        },
        Alignment {
            first: NodeId(7),
            next: NodeId(1),
            axis: Axis::Horizontal,
        },
    ];
    let fallback = layout(
        &graph,
        GridOptions {
            alignments: &alignments,
            ..Default::default()
        },
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert_eq!(fallback.edges, ordinary(&graph, &alignments).edges);
}

struct Limit(u64);

struct OptionalBudget {
    limit: Limit,
    first_trial: Option<u64>,
    cancel_on_trial: bool,
}

impl WorkControl for OptionalBudget {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.limit.charge(units)
    }

    fn try_charge_optional(&mut self, units: u64, headroom: u64) -> Result<bool, WorkError> {
        self.first_trial.get_or_insert(self.limit.0);
        if self.cancel_on_trial && units != 0 {
            return Err(WorkError::Interrupted);
        }
        if self.limit.0.saturating_sub(headroom) < units || self.limit.0 < headroom {
            return Ok(false);
        }
        self.charge(units)?;
        Ok(true)
    }
}

impl WorkControl for Limit {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
        Ok(())
    }

    fn try_charge_optional(&mut self, _: u64, _: u64) -> Result<bool, WorkError> {
        Ok(false)
    }
}

#[test]
fn interrupted_grid_solve_leaves_input_reusable() {
    let graph = Graph {
        nodes: (0..40).map(|i| node(i, None)).collect(),
        edges: (1..40)
            .map(|i| edge(0, i, Side::Right, Side::Left))
            .collect(),
        ..Default::default()
    };
    let options = Options::default();
    assert_eq!(
        layout(&graph, GridOptions::default(), &options, &mut Limit(80))
            .map(|result| result.geometry),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
    assert!(
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl
        )
        .map(|result| result.geometry)
        .is_ok()
    );
}

#[test]
fn collinear_face_nudges_are_deterministic_and_respect_work_budget() {
    // Hub node 0 has 12 outgoing edges sharing the Right face to targets stacked vertically,
    // exercising collinear port nudging and metered re-sorting.
    let mut nodes = vec![node(0, None)];
    let mut edges = Vec::new();
    for i in 1..=12 {
        nodes.push(node(i, None));
        edges.push(edge(0, i, Side::Right, Side::Left));
    }
    let graph = Graph {
        nodes,
        edges,
        ..Default::default()
    };
    let options = Options::default();
    let first = layout(
        &graph,
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    let second = layout(
        &graph,
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert_eq!(first.edges, second.edges);
    assert_eq!(
        layout(&graph, GridOptions::default(), &options, &mut Limit(40))
            .map(|result| result.geometry),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
}

#[test]
fn asymmetric_diamond_places_merge_node_past_longest_branch() {
    // Diamond: A -> B -> C -> M (3 hops), A -> D -> M (2 hops), and A -> M (1 hop).
    // Test horizontal and vertical axes, with both forward (A seeded first) and
    // reverse (M seeded first) authored order.
    for (axis, from_side, to_side) in [
        (0usize, Side::Right, Side::Left),
        (1usize, Side::Bottom, Side::Top),
    ] {
        for reverse_seed in [false, true] {
            let seqs = if reverse_seed {
                [4, 3, 2, 1, 0] // M (index 4) has seq 0 -> seeded first
            } else {
                [0, 1, 2, 3, 4] // A (index 0) has seq 0 -> seeded first
            };
            let graph = Graph {
                direction: if axis == 0 {
                    Direction::Right
                } else {
                    Direction::Down
                },
                nodes: seqs.into_iter().map(|s| node(s, None)).collect(),
                edges: vec![
                    edge(0, 4, from_side, to_side), // short 1-hop A -> M
                    edge(0, 3, from_side, to_side), // 2-hop A -> D -> M
                    edge(3, 4, from_side, to_side),
                    edge(0, 1, from_side, to_side), // 3-hop A -> B -> C -> M
                    edge(1, 2, from_side, to_side),
                    edge(2, 4, from_side, to_side),
                ],
                ..Default::default()
            };
            let solved = solve(&graph, &[]);
            let coord = |id: usize| {
                let c = solved.nodes[id].center();
                if axis == 0 { c.x } else { c.y }
            };
            let (a, b, c, d, m) = (coord(0), coord(1), coord(2), coord(3), coord(4));
            assert!(
                a < b && b < c && c < m && a < d && d < m,
                "axis={axis} reverse={reverse_seed}: expected A<B<C<M and A<D<M, got A={a} B={b} C={c} D={d} M={m}"
            );
        }
    }
}

#[test]
fn tight_architecture_group_with_four_labeled_internal_edges_does_not_panic() {
    let mut edges = vec![
        edge(0, 1, Side::Right, Side::Left),
        edge(0, 2, Side::Bottom, Side::Top),
        edge(1, 3, Side::Bottom, Side::Top),
        edge(2, 3, Side::Right, Side::Left),
    ];
    for e in &mut edges {
        e.label = Some(Size {
            width: 180.0,
            height: 28.0,
        });
    }
    let graph = Graph {
        direction: Direction::Right,
        nodes: (0..4).map(|i| node(i, Some(0))).collect(),
        groups: vec![group(0, None)],
        edges,
        ..Default::default()
    };
    let options = Options {
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width: 240.0,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(240.0)
        }),
        ..Options::default()
    };
    let solved = layout(
        &graph,
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert_eq!(solved.edges.len(), 4);
    assert!(solved.edges.iter().all(|e| e.label_center.is_some()));
}

#[test]
fn fit_width_monotonically_folds_scopes_widened_by_compact_fan_captions() {
    // Group 0 overflows `max_width` immediately in the uncompacted pass (4 nodes wide).
    // Group 1 is only 2 nodes wide so it fits without `caption_gaps`, then overflows once
    // `compact = true` adds the fan caption gap for the wide horizontal labels.
    // The follow-up pass must fold Group 1 while keeping Group 0 folded.
    let base_graph = |label: Option<Size>| {
        let labeled_fan = |to| {
            let mut e = edge(4, to, Side::Right, Side::Left);
            e.label = label;
            e
        };
        Graph {
            direction: Direction::Right,
            nodes: vec![
                node(0, Some(0)),
                node(1, Some(0)),
                node(2, Some(0)),
                node(3, Some(0)),
                node(4, Some(1)),
                node(5, Some(1)),
                node(6, Some(1)),
                node(7, Some(1)),
            ],
            groups: vec![group(0, None), group(1, None)],
            edges: vec![
                edge(0, 1, Side::Right, Side::Left),
                edge(1, 2, Side::Right, Side::Left),
                edge(2, 3, Side::Right, Side::Left),
                edge(0, 4, Side::Bottom, Side::Top),
                labeled_fan(5),
                labeled_fan(6),
                labeled_fan(7),
            ],
            ..Default::default()
        }
    };
    let max_width = 320.0;
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let unlabeled = layout(
        &base_graph(None),
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(
        unlabeled.bounds.width <= max_width,
        "{:?}",
        unlabeled.bounds
    );
    // Without wide fan labels, Group 1 stays horizontal while Group 0 folds.
    assert!(unlabeled.nodes[4].x < unlabeled.nodes[5].x);
    assert!(unlabeled.nodes[0].center().y != unlabeled.nodes[3].center().y);

    let labeled = layout(
        &base_graph(Some(Size {
            width: 180.0,
            height: 20.0,
        })),
        GridOptions::default(),
        &options,
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(
        labeled.bounds.width <= max_width,
        "expected caption-widened group to fold within {max_width}, got {:?}",
        labeled.bounds
    );
    // Group 0 stayed folded monotonically.
    assert!(
        labeled.nodes[0].center().y != labeled.nodes[3].center().y,
        "Group 0 should stay folded monotonically"
    );
    // Group 1 folded because its compact fan caption gap pushed it past max_width.
    assert_eq!(
        labeled.nodes[4].center().x,
        labeled.nodes[5].center().x,
        "Group 1 should fold vertically once compact fan captions widen it"
    );
}

#[test]
fn fit_width_admits_natural_vertical_caption_gaps_without_sideways_spill() {
    let mut link = edge(0, 1, Side::Bottom, Side::Top);
    let label_size = Size {
        width: 40.0,
        height: 180.0,
    };
    link.label = Some(label_size);
    let graph = Graph {
        nodes: vec![node(0, None), node(1, None)],
        edges: vec![link],
        ..Default::default()
    };

    let natural = solve(&graph, &[]);
    assert!(
        natural.bounds.width <= 100.0,
        "natural width should stay compact: {:?}",
        natural.bounds
    );
    let fit_options = |max_width| Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };

    // Under FitWidth(100.0), natural vertical caption_gaps keeps the tall caption centered
    // between the two nodes instead of pushing it sideways to ~170px.
    let fitted = layout(
        &graph,
        GridOptions::default(),
        &fit_options(100.0),
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(
        fitted.bounds.width <= 100.0,
        "FitWidth(100.0) must keep tall vertical caption centered (got {:?}, natural={:?})",
        fitted.bounds,
        natural.bounds
    );
    assert_eq!(fitted, natural);
    let label = Bounds::centered(fitted.edges[0].label_center.unwrap(), label_size);
    assert!(label.y[0] >= fitted.nodes[0].y + fitted.nodes[0].height);
    assert!(label.y[1] <= fitted.nodes[1].y);

    // Even when max_width is tighter than the natural width itself, FitWidth must not
    // widen beyond natural.
    let tighter = layout(
        &graph,
        GridOptions::default(),
        &fit_options(50.0),
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(
        tighter.bounds.width <= natural.bounds.width,
        "tight FitWidth widened past natural: {:?} vs {:?}",
        tighter.bounds,
        natural.bounds
    );
}

#[test]
fn fit_width_preserves_natural_disconnected_grid_when_natural_fits_budget() {
    let widths = [220.0, 40.0, 40.0, 220.0, 40.0, 40.0];
    let graph = Graph {
        nodes: widths
            .into_iter()
            .enumerate()
            .map(|(seq, width)| {
                NodeSpec::new(
                    Size {
                        width,
                        height: 40.0,
                    },
                    seq as u32,
                )
            })
            .collect(),
        ..Default::default()
    };

    let natural = solve(&graph, &[]);
    assert!(
        natural.bounds.width <= 600.0,
        "natural 3-column layout should fit within 600px: {:?}",
        natural.bounds
    );
    let fit_options = |max_width| Options {
        routing: RoutingStyle::Orthogonal,
        capture_node_ranks: true,
        width_policy: crate::WidthPolicy::FitWidth(crate::FitWidthOptions {
            max_width,
            allow_turn: false,
            turn_breakpoint: 0.0,
            fold_wide_ranks: true,
            ..crate::FitWidthOptions::new(max_width)
        }),
        ..Default::default()
    };
    let fitted = layout(
        &graph,
        GridOptions::default(),
        &fit_options(600.0),
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert_eq!(
        fitted, natural,
        "FitWidth(600.0) must return exact Natural layout instead of wrapping early"
    );

    // When the budget is strictly smaller than the natural width, FitWidth still wraps.
    let tighter_limit = natural.bounds.width - 20.0;
    let wrapped = layout(
        &graph,
        GridOptions::default(),
        &fit_options(tighter_limit),
        &mut NoopWorkControl,
    )
    .map(|result| result.geometry)
    .unwrap();
    assert!(
        wrapped.bounds.width <= tighter_limit,
        "FitWidth({tighter_limit}) should wrap overflowing disconnected nodes: {:?}",
        wrapped.bounds
    );
}
