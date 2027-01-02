use super::*;
use crate::{EdgeSpec, Endpoint, LayoutScratch, NodeId, NoopWorkControl, WorkControl, WorkError};

fn graph(n: u32) -> Graph {
    Graph {
        nodes: (0..n)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 45.0,
                        height: 25.0,
                    },
                    seq,
                )
            })
            .collect(),
        ..Default::default()
    }
}
fn edge(from: u32, to: u32) -> EdgeSpec {
    EdgeSpec::new(Endpoint::Node(NodeId(from)), Endpoint::Node(NodeId(to)))
}

#[test]
fn loop_margins_nest_on_freer_side_then_spill_and_components_follow_earliest_declaration() {
    let mut g = graph(5);
    g.nodes[3].seq = 0;
    g.nodes[0].seq = 30;
    g.edges = vec![
        edge(0, 0),
        edge(0, 0),
        edge(0, 0),
        edge(0, 0),
        edge(1, 0),
        edge(3, 2),
        edge(2, 2),
    ];
    let c = validate::components(
        &g,
        &Options::default(),
        &mut Work::new(&mut NoopWorkControl),
    )
    .unwrap();
    assert_eq!(
        c.iter().map(|c| c.ids.clone()).collect::<Vec<_>>(),
        [vec![3, 2], vec![1, 0], vec![4]]
    );
    assert_eq!(c[0].margin_left, [0.0, 0.0]);
    assert!(c[0].margin_right[1] > 0.0);
    assert_eq!(c[1].margin_right[1], 3.0 * c[1].margin_left[1]);
    assert_eq!(c[1].nodes[1].size, g.nodes[0].size);
    assert_eq!(
        c[1].loops
            .iter()
            .map(|l| (l.edge, l.node, l.side))
            .collect::<Vec<_>>(),
        [
            (0, 1, Side::Right),
            (1, 1, Side::Right),
            (2, 1, Side::Right),
            (3, 1, Side::Left),
        ]
    );
    assert_eq!(c[1].loops[2].reach, c[1].margin_right[1]);
    assert_eq!(c[1].loops[3].reach, c[1].margin_left[1]);
}

#[test]
fn tall_self_loop_label_adds_no_empty_band_on_opposite_side() {
    let base = || {
        let mut g = graph(2);
        g.direction = Direction::Right;
        g.edges = vec![edge(0, 1)];
        g
    };
    let mut with_loop = base();
    let mut loop_edge = edge(0, 0);
    loop_edge.label = Some(Size {
        width: 80.0,
        height: 160.0,
    });
    with_loop.edges.push(loop_edge);

    let baseline = crate::layout(&base(), &Options::default()).unwrap();
    let solved = crate::layout(&with_loop, &Options::default()).unwrap();
    let top_margin = solved.nodes[0].y;
    let baseline_top_margin = baseline.nodes[0].y;

    assert!(
        (top_margin - baseline_top_margin).abs() <= 1.0,
        "tall self-loop label must not add empty band above row: top_margin={top_margin}, baseline={baseline_top_margin}"
    );
    assert!(
        (solved.nodes[0].y - solved.nodes[1].y).abs() <= 1.0,
        "loop node must stay vertically aligned with its neighbor: {:?} vs {:?}",
        solved.nodes[0],
        solved.nodes[1]
    );
    assert!(
        solved.bounds.height > baseline.bounds.height + 100.0
            && solved.bounds.height < baseline.bounds.height + 260.0,
        "height should grow only on the loop side, not symmetrically on both sides: solved={} vs baseline={}",
        solved.bounds.height,
        baseline.bounds.height
    );
}

#[test]
fn named_self_loop_banks_reserve_distinct_contacts_on_short_faces() {
    use crate::MarkerMetrics;

    for (direction, side, size) in [
        (
            Direction::Down,
            Side::Right,
            Size {
                width: 40.0,
                height: 0.0,
            },
        ),
        (
            Direction::Down,
            Side::Top,
            Size {
                width: 4.0,
                height: 30.0,
            },
        ),
        (
            Direction::Left,
            Side::Right,
            Size {
                width: 40.0,
                height: 4.0,
            },
        ),
    ] {
        let mut graph = graph(1);
        graph.direction = direction;
        graph.nodes[0].size = size;
        let marker = MarkerMetrics {
            length: 12.0,
            width: 8.0,
        };
        graph.edges = (0..3)
            .map(|_| {
                let mut loop_edge = edge(0, 0);
                loop_edge.source_port = PortSideHint::Side(side);
                loop_edge.target_port = PortSideHint::Side(side);
                loop_edge.start_marker = marker;
                loop_edge.end_marker = marker;
                loop_edge
            })
            .collect();
        let drawing = crate::layout(&graph, &Options::default()).unwrap();
        let node = drawing.nodes[0];
        let mut contacts = Vec::new();
        for route in drawing.geometry.edges {
            assert_eq!(route.ports, (side, side));
            for endpoint in [route.points[0], *route.points.last().unwrap()] {
                contacts.push(match side {
                    Side::Right => {
                        assert!((endpoint.x - (node.x + node.width)).abs() < 1e-6);
                        endpoint.y
                    }
                    Side::Top => {
                        assert!((endpoint.y - node.y).abs() < 1e-6);
                        endpoint.x
                    }
                    _ => unreachable!(),
                });
            }
            assert!(
                route
                    .points
                    .windows(2)
                    .all(|pair| pair[0].x != pair[1].x || pair[0].y != pair[1].y)
            );
        }
        contacts.sort_unstable_by(f64::total_cmp);
        assert_eq!(contacts.len(), 6);
        assert!(
            contacts
                .windows(2)
                .all(|pair| pair[1] - pair[0] >= marker.width - 1e-6),
            "{direction:?}, {side:?}: {contacts:?}"
        );
    }
}

#[test]
fn opposite_self_loop_banks_do_not_collapse_each_contact_pair_on_a_point() {
    let mut graph = graph(1);
    graph.nodes[0].size = Size::default();
    let marker = crate::MarkerMetrics {
        length: 12.0,
        width: 16.0,
    };
    graph.edges = [Side::Right, Side::Left]
        .into_iter()
        .map(|side| {
            let mut edge = edge(0, 0);
            edge.source_port = PortSideHint::Side(side);
            edge.target_port = PortSideHint::Side(side);
            edge.start_marker = marker;
            edge.end_marker = marker;
            edge
        })
        .collect();
    let drawing = crate::layout(&graph, &Options::default()).unwrap();
    assert_eq!(drawing.edges[0].ports, (Side::Right, Side::Right));
    assert_eq!(drawing.edges[1].ports, (Side::Left, Side::Left));
    for route in drawing.geometry.edges {
        let [first, .., last] = route.points.as_slice() else {
            panic!("a self-loop needs two contacts");
        };
        assert!((last.y - first.y).abs() >= marker.width - 1e-7);
    }
}

#[test]
fn rankward_self_loop_keeps_its_marker_runway_before_the_next_rank() {
    let mut graph = graph(2);
    graph.nodes[0].size = Size {
        width: 50.0,
        height: 0.0,
    };
    graph.nodes[1].size.width = 180.0;
    let mut loop_edge = edge(0, 0);
    loop_edge.start_marker = crate::MarkerMetrics {
        length: 24.0,
        width: 3.0,
    };
    loop_edge.end_marker = loop_edge.start_marker;
    graph.edges = vec![loop_edge, edge(0, 1)];
    let mut options = Options::default();
    options.spacing.rank = 8.0;

    let drawing = crate::layout(&graph, &options).unwrap();
    let route = &drawing.edges[0];
    assert_eq!(route.ports, (Side::Bottom, Side::Bottom));
    let [first, next, .., previous, last] = route.points.as_slice() else {
        panic!("a marked loop needs two runway legs");
    };
    assert_eq!(first.x, next.x);
    assert_eq!(last.x, previous.x);
    assert!(next.y - first.y >= 24.0 && previous.y - last.y >= 24.0);
    assert!(
        route
            .points
            .iter()
            .all(|point| point.y < drawing.nodes[1].y)
    );
}

#[derive(Default)]
struct Meter {
    used: u64,
    left: Option<u64>,
}
impl WorkControl for Meter {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn charge(&mut self, n: u64) -> Result<(), WorkError> {
        if let Some(left) = self.left.as_mut() {
            *left = left.checked_sub(n).ok_or(WorkError::Interrupted)?;
        }
        self.used += n;
        Ok(())
    }
}

#[test]
fn sparse_selective_ranks_avoid_global_doubling_and_preserve_reused_scratch() {
    let mut g = graph(100);
    g.edges = (0..99).map(|i| edge(i, i + 1)).collect();
    g.edges[50].label = Some(Size {
        width: 35.0,
        height: 17.0,
    });
    let o = Options {
        inline_labels: false,
        ..Options::default()
    };
    let mut unlimited = NoopWorkControl;
    let mut work = Work::new(&mut unlimited);
    let mut scratch = LayoutScratch::default();
    let mut expanded = Expanded::default();
    let c = validate::components(&g, &o, &mut work).unwrap();
    let (orientation, cross) = prepare_component(&c[0], &g, &o, &mut work, &mut expanded).unwrap();
    assert_eq!(
        (orientation.cyclic_sccs, cross, expanded.layers.len()),
        (0, 0, 101)
    );
    let label = expanded.label_vertex[50].unwrap() as usize;
    assert_eq!(
        (expanded.width[label], expanded.height[label]),
        (35.0, 17.0)
    );
    assert_eq!(expanded.kind[label], Kind::Label);
    // A second, smaller solve must not retain semantic rows or chains of the previous call.
    let g = graph(1);
    let c = validate::components(&g, &o, &mut work).unwrap();
    prepare_component(&c[0], &g, &o, &mut work, &mut expanded).unwrap();
    assert_eq!(expanded.layers, [vec![0]]);
    assert!(expanded.chains.is_empty());
    *scratch.frame().expanded = expanded;
    assert!(scratch.retained_bytes() > 0);
}

#[test]
fn stress_scc_order_controls_preserve_bridge_directions_and_work() {
    for n in [25, 50, 75, 100] {
        let mut g = graph(n);
        for i in 0..n {
            g.edges
                .push(edge(i, if i % 5 == 4 { i - 4 } else { i + 1 }));
            if i + 5 < n {
                g.edges.push(edge(i, i + 5));
            }
        }
        let mut runs = Vec::new();
        for _ in 0..2 {
            let mut meter = Meter::default();
            let mut work = Work::new(&mut meter);
            let options = Options::default();
            let c = validate::components(&g, &options, &mut work).unwrap();
            let mut expanded = Expanded::default();
            let (orientation, _) =
                prepare_component(&c[0], &g, &options, &mut work, &mut expanded).unwrap();
            assert_eq!(orientation.cyclic_sccs, n as usize / 5);
            let mut reversed = Vec::new();
            for (edge, reverse) in c[0].links.iter().zip(orientation.reversed) {
                if reverse {
                    assert_eq!(edge.from / 5, edge.to / 5);
                    reversed.push((edge.from, edge.to));
                }
            }
            reversed.sort_unstable();
            work.finish().unwrap();
            runs.push((expanded.rank.len() - n as usize, reversed, meter.used));
            g.edges.reverse();
        }
        assert_eq!(runs[0].0, runs[1].0);
        assert_eq!(runs[0].1, runs[1].1);
        let (a, b) = (runs[0].2, runs[1].2);
        eprintln!("SCC {n}, dummies {}, layout-stage work {a}/{b}", runs[0].0);
        assert!((a.max(b) as f64) / (a.min(b) as f64) < 1.25);
    }
}

#[test]
fn cancellation_during_topology_delivers_no_partial_result() {
    let mut graph = graph(100);
    graph.edges = (0..100).map(|v| edge(v, (v + 1) % 100)).collect();
    let options = Options::default();
    let components =
        validate::components(&graph, &options, &mut Work::new(&mut NoopWorkControl)).unwrap();
    for budget in [0, 10, 300] {
        let mut meter = Meter {
            left: Some(budget),
            ..Default::default()
        };
        let result = prepare_component(
            &components[0],
            &graph,
            &options,
            &mut Work::new(&mut meter),
            &mut Expanded::default(),
        );
        assert!(matches!(
            result,
            Err(LayoutError::Work(WorkError::Interrupted))
        ));
    }
}

#[test]
fn compressed_adjacency_preserves_occurrences_on_empty_and_reused_ranges() {
    let mut unlimited = NoopWorkControl;
    let mut work = Work::new(&mut unlimited);
    let mut adjacency = Csr::new(5, [4, 1, 2, 1, 4, 2].into_iter(), &mut work).unwrap();
    assert_eq!(adjacency.at(0), []);
    assert_eq!(adjacency.at(1), [1, 3]);
    assert_eq!(adjacency.at(2), [2, 5]);
    assert_eq!(adjacency.at(3), []);
    assert_eq!(adjacency.at(4), [0, 4]);
    adjacency
        .rebuild(2, [0, 0, 0].into_iter(), &mut work)
        .unwrap();
    assert_eq!(adjacency.at(0), [0, 1, 2]);
    assert!(adjacency.at(1).is_empty());
    assert!(matches!(
        adjacency.rebuild(2, [2].into_iter(), &mut work),
        Err(LayoutError::InvalidInput(_))
    ));
}

#[test]
fn invalid_port_span_marker_and_end_label_fail_before_cycle_removal() {
    let mut g = graph(2);
    let options = Options::default();
    let mut unlimited = NoopWorkControl;
    let mut work = Work::new(&mut unlimited);
    g.edges = vec![edge(0, 1), edge(1, 0)];
    g.edges[1].source_port = crate::PortSideHint::FixedOffset {
        side: crate::Side::Top,
        offset: 24.0,
    };
    assert!(matches!(
        validate::components(&g, &options, &mut work),
        Err(LayoutError::InvalidInput(_))
    ));
    g.edges[1].source_port = crate::PortSideHint::Auto;
    g.edges[1].start_marker.width = f64::NAN;
    assert!(matches!(
        validate::components(&g, &options, &mut work),
        Err(LayoutError::InvalidInput(_))
    ));
    g.edges[1].start_marker.width = 10.0;
    g.edges[0].end_label = Some(Size {
        width: -1.0,
        height: 3.0,
    });
    assert!(matches!(
        validate::components(&g, &options, &mut work),
        Err(LayoutError::InvalidInput(_))
    ));
}

#[test]
fn perpendicular_span_is_validated_without_changing_flat_geometry_or_work() {
    let mut g = graph(3);
    g.edges = vec![edge(0, 1), edge(0, 2)];
    let solve = |g: &Graph| {
        let mut control = Meter::default();
        let out = crate::layout_with_control(
            g,
            &Options::default(),
            &mut LayoutScratch::default(),
            &mut control,
        )?;
        Ok::<_, LayoutError>((out, control.used))
    };
    let baseline = solve(&g).unwrap();
    assert_eq!(baseline.0.truncated_routes.capacity(), 0);
    assert_eq!(baseline.0.border_stitches.capacity(), 0);
    for span in [0., 150.] {
        g.nodes[0].perpendicular_port_span = Some(span);
        assert_eq!(solve(&g).unwrap(), baseline);
    }
    for invalid in [f64::NAN, f64::INFINITY, -1.] {
        g.nodes[0].perpendicular_port_span = Some(invalid);
        assert!(matches!(solve(&g), Err(LayoutError::InvalidInput(_))));
    }
}

#[test]
fn unsized_orientation_preserves_loop_occurrences_and_matches_both_full_fas_policies() {
    use crate::{CyclePolicy, RankPolicy};
    let mut graph = graph(5);
    let pairs = [(0, 0), (1, 2), (2, 0), (0, 1), (2, 2), (3, 4), (1, 2)];
    graph
        .edges
        .extend(pairs.map(|(from, to)| edge(from as u32, to as u32)));
    graph.nodes[2].seq = 0;
    for cycle_policy in [CyclePolicy::SccGreedyFas, CyclePolicy::SccDfs] {
        let options = Options {
            cycle_policy,
            rank_policy: RankPolicy::BoundedNetworkSimplex { max_pivots: 20 },
            ..Options::default()
        };
        let drawing = crate::layout(&graph, &options).unwrap();
        let mut meter = Meter::default();
        let mut work = Work::new(&mut meter);
        let result =
            rank_spans_with_constraints(&graph.nodes, &pairs, &[], &options, &mut work).unwrap();
        work.finish().unwrap();
        assert!(
            drawing
                .edges
                .iter()
                .map(|e| e.reversed_for_ranking)
                .eq(result.iter().map(|&span| span < 0))
        );
        assert_eq!((result[0], result[4], result[5]), (0, 0, 1));
        let mut limit = Meter {
            used: 0,
            left: Some(meter.used - 1),
        };
        let mut work = Work::new(&mut limit);
        let clipped = rank_spans_with_constraints(&graph.nodes, &pairs, &[], &options, &mut work)
            .and_then(|_| work.finish());
        assert_eq!(clipped, Err(LayoutError::Work(WorkError::Interrupted)));
    }
    assert!(matches!(
        rank_spans_with_constraints(
            &graph.nodes,
            &[(99, 99)],
            &[],
            &Options::default(),
            &mut Work::new(&mut NoopWorkControl)
        ),
        Err(LayoutError::InvalidInput(_))
    ));
}

#[test]
fn rank_constraints_keep_sparse_logical_spans_and_only_return_physical_spans() {
    let mut graph = graph(3);
    graph.rank_constraints = [0, 1]
        .map(|from| RankConstraint::new(NodeId(from).into(), NodeId(from + 1).into(), u32::MAX))
        .to_vec();
    graph
        .rank_constraints
        .push(RankConstraint::new(NodeId(0).into(), NodeId(2).into(), 4));
    let options = Options::default();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut expanded = Expanded::default();
    let components = validate::components(&graph, &options, &mut work).unwrap();
    let orientation =
        expand_component(&components[0], &graph, &options, &mut work, &mut expanded).unwrap();
    let m = u64::from(u32::MAX);
    assert_eq!(expanded.logical_rank, [0, m, 2 * m]);
    assert_eq!(expanded.rank, [0, 1, 2]);
    assert!(expanded.chains.is_empty());
    assert!(orientation.reversed.is_empty());
    assert_eq!(
        rank_spans_with_constraints(
            &graph.nodes,
            &[(1, 1), (0, 2)],
            &graph.rank_constraints,
            &options,
            &mut work,
        )
        .unwrap(),
        [0, 2 * i64::from(u32::MAX)]
    );
}

#[test]
fn fixed_port_offsets_round_trip_on_all_four_faces_in_each_direction() {
    let sides = [Side::Top, Side::Right, Side::Bottom, Side::Left];
    for dir in [
        Direction::Down,
        Direction::Up,
        Direction::Right,
        Direction::Left,
    ] {
        for side in sides {
            let PortSideHint::FixedOffset {
                side: canonical,
                offset,
            } = to_canonical_port(dir, PortSideHint::FixedOffset { side, offset: 4.25 })
            else {
                panic!("fixed port")
            };
            assert_eq!(physical_side(dir, canonical), side);
            let (x, y) = if canonical.axis() == crate::Axis::Vertical {
                (offset, 0.0)
            } else {
                (0.0, offset)
            };
            let (x, y) = match dir {
                Direction::Down => (x, y),
                Direction::Up => (x, -y),
                Direction::Right => (y, x),
                Direction::Left => (-y, x),
            };
            assert_eq!(
                if side.axis() == crate::Axis::Vertical {
                    x
                } else {
                    y
                },
                4.25
            );
        }
    }
}

#[test]
fn scratch_reuses_vertex_and_adjacency_buffers_across_identical_public_solves() {
    let mut graph = graph(12);
    graph.edges = (1..12).map(|node| edge(node - 1, node)).collect();
    let options = Options::default();
    let mut scratch = LayoutScratch::default();
    let output =
        crate::layout_with_control(&graph, &options, &mut scratch, &mut NoopWorkControl).unwrap();
    let pointers = |buffer: &mut LayoutScratch| {
        let frame = buffer.frame();
        (
            frame.expanded.width.as_ptr(),
            frame.expanded.from.as_ptr(),
            frame.expanded.succ.entries.as_ptr(),
        )
    };
    let first = pointers(&mut scratch);
    let next =
        crate::layout_with_control(&graph, &options, &mut scratch, &mut NoopWorkControl).unwrap();
    assert_eq!(output, next);
    assert_eq!(pointers(&mut scratch), first);
}

#[test]
fn inline_caption_fallback_matches_a_fresh_reserved_tier_order() {
    let mut graph = graph(18);
    graph.edges = [
        (0, 3),
        (1, 4),
        (2, 5),
        (1, 5),
        (0, 5),
        (6, 9),
        (8, 10),
        (6, 10),
        (10, 13),
        (11, 14),
        (9, 14),
        (9, 12),
        (7, 1),
        (10, 2),
        (14, 15),
        (15, 16),
        (16, 17),
        (17, 15),
    ]
    .map(|(from, to)| edge(from, to))
    .into();
    graph.nodes[17].order_hint = Some(crate::OrderHint {
        rank: 1,
        cross_key: 0.0,
    });
    for occurrence in [3, 10] {
        graph.edges[occurrence].label = Some(Size {
            width: 117.0,
            height: 28.0,
        });
    }
    let inline = Options {
        inline_labels: true,
        cycle_policy: crate::CyclePolicy::SccGreedyFas,
        rank_policy: crate::RankPolicy::TightenedLongestPath,
        routing: crate::RoutingStyle::Curved,
        ..Options::default()
    };
    let reserved = Options {
        inline_labels: false,
        ..inline
    };
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut expanded = Expanded::default();
    let (components, _) = validate::partition(&graph, &inline, false, &mut work).unwrap();
    assert_eq!(components.len(), 1);
    expand_component(&components[0], &graph, &inline, &mut work, &mut expanded).unwrap();
    assert!(
        !expanded.inline_labels.is_empty(),
        "the first trial must try inline captions"
    );

    work.editor_choice = false;
    let actual = run(&graph, &inline, &mut expanded, &mut work).unwrap();
    let used_editor_order = work.editor_choice;
    assert!(
        expanded.inline_labels.is_empty(),
        "the solve must fall back to reserved tiers"
    );
    work.editor_choice = false;
    let expected = run(&graph, &reserved, &mut Expanded::default(), &mut work).unwrap();
    assert!(
        work.editor_choice,
        "the cycle must use its previous editor order"
    );
    assert!(
        used_editor_order,
        "caption retry lost the previous editor order"
    );
    assert!(
        actual == expected,
        "a full fallback must use the same order as reserved tiers"
    );
}
