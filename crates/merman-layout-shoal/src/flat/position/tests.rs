use super::*;
use crate::flat::validate;
use crate::{EdgeSpec, NodeId, NoopWorkControl, Size, WorkControl};

fn expanded(rows: &[&[u32]], kinds: &[Kind], segments: &[(u32, u32)]) -> Expanded {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let n = kinds.len();
    let mut g = Expanded {
        layers: rows.iter().map(|r| r.to_vec()).collect(),
        kind: kinds.to_vec(),
        rank: vec![0; n],
        width: vec![10.0; n],
        from: segments.iter().map(|pair| pair.0).collect(),
        to: segments.iter().map(|pair| pair.1).collect(),
        ..Default::default()
    };
    for (i, row) in rows.iter().enumerate() {
        for &v in *row {
            g.rank[v as usize] = i as u32;
        }
    }
    g.pred = Csr::new(n, g.to.iter().copied(), &mut work).unwrap();
    g.succ = Csr::new(n, g.from.iter().copied(), &mut work).unwrap();
    g
}

fn graph(n: u32) -> Graph {
    Graph {
        nodes: (0..n)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 80.0,
                        height: 40.0,
                    },
                    seq,
                )
            })
            .collect(),
        ..Default::default()
    }
}

fn edge(a: u32, b: u32) -> EdgeSpec {
    EdgeSpec::new(NodeId(a).into(), NodeId(b).into())
}

#[test]
fn spread_compresses_ports_before_coalescing_and_preserves_a_held_zero() {
    use End::*;
    let role = [Arrives, Leaves, Held, Leaves, Leaves, Arrives];
    let ids = [0, 1, 2, 3, 4, 5];
    for (span, expected) in [
        (100.0, [-32.0, -16.0, 0.0, 0.0, 16.0, 32.0]),
        (24.0, [-12.0, -4.0, 0.0, 0.0, 4.0, 12.0]),
        (16.0, [-8.0, -4.0, 0.0, 0.0, 4.0, 8.0]),
        (10.0, [-5.0, -2.5, 0.0, 0.0, 2.5, 5.0]),
        (8.0, [-4.0, 0.0, 0.0, 0.0, 0.0, 4.0]),
    ] {
        let mut offsets = [0.0; 6];
        let markers = [0.0; 6];
        let (mut free_edges, mut steps) = (Vec::new(), Vec::new());
        spread_face(
            &ids,
            &role,
            &markers,
            &mut offsets,
            span,
            &Spacing::default(),
            (&mut free_edges, &mut steps),
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        assert_eq!(offsets, expected);
    }
}

#[test]
fn eight_parallel_occurrences_keep_a_visible_pitch() {
    let ids = std::array::from_fn::<_, 8, _>(|index| index as u32);
    let mut offsets = [0.0; 8];
    let (mut free_edges, mut steps) = (Vec::new(), Vec::new());
    spread_face(
        &ids,
        &[End::Arrives; 8],
        &[11.0; 8],
        &mut offsets,
        28.0,
        &Spacing::default(),
        (&mut free_edges, &mut steps),
        &mut Work::new(&mut NoopWorkControl),
    )
    .unwrap();
    assert!(offsets.windows(2).all(|pair| pair[1] - pair[0] >= 2.5));
    assert_eq!((offsets[0], offsets[7]), (-14.0, 14.0));
}

#[test]
fn wide_crows_foot_markers_separate_adjacent_ports_through_full_layout() {
    use crate::{MarkerMetrics, Options, layout};
    let mut g = graph(4);
    g.nodes[0].size = Size {
        width: 140.0,
        height: 60.0,
    };
    for target in 1..4 {
        let mut e = edge(0, target);
        e.start_marker = MarkerMetrics {
            length: 18.0,
            width: 24.0,
        };
        g.edges.push(e);
    }
    let out = layout(&g, &Options::default()).unwrap();
    let mut xs: Vec<f64> = out.edges.iter().map(|e| e.points[0].x).collect();
    xs.sort_by(f64::total_cmp);
    for pair in xs.windows(2) {
        assert!(
            pair[1] - pair[0] >= 25.0,
            "adjacent 24px markers must stay separated beyond default 16px port_pitch: {xs:?}"
        );
    }
}

#[test]
fn reverse_links_share_a_face_with_forward_tails_in_peer_order() {
    let mut graph = graph(5);
    graph.nodes[4].port_span = Some(16.0);
    graph.edges = vec![
        edge(4, 4),
        edge(3, 4),
        edge(4, 2),
        edge(4, 1),
        edge(0, 4),
        edge(4, 1),
    ];
    graph.edges[1].source_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 3.0,
    };
    let mut c = Component {
        ids: vec![4, 3, 2, 1, 0],
        margin_left: vec![0.0; 5],
        margin_right: vec![0.0; 5],
        ..Default::default()
    };
    c.nodes = c.ids.iter().map(|&id| graph.nodes[id as usize]).collect();
    let local = |a, b, e| super::super::Link {
        from: a,
        to: b,
        edge: e,
        span: 1,
        weight: 1.0,
    };
    c.links = vec![
        local(4, 0, 4),
        local(0, 3, 5),
        local(0, 2, 2),
        local(1, 0, 1),
        local(0, 3, 3),
    ];
    let mut g = expanded(
        &[&[0], &[1, 2, 3, 4]],
        &[Kind::Node; 5],
        &[(0, 4), (0, 2), (0, 1), (0, 3)],
    );
    g.width.fill(80.0);
    g.chains = [vec![0, 4], vec![0, 3], vec![0, 2], vec![0, 1], vec![0, 3]]
        .into_iter()
        .map(Into::into)
        .collect();
    g.direct = vec![false, true, false, false, false];
    let o = Orientation {
        reversed: vec![true, false, false, true, false],
        topo: vec![0, 1, 2, 3, 4],
        cyclic_sccs: 1,
    };
    assign(
        &mut g,
        &c,
        Some(&o),
        &graph,
        &Options::default(),
        &mut Work::new(&mut NoopWorkControl),
    )
    .unwrap();
    let order = [2, 1, 3, 0].map(|slot| g.source_offset[slot]);
    assert_eq!((order[0], order[3]), (-8.0, 8.0));
    assert!(order.windows(2).all(|pair| pair[1] - pair[0] >= 2.5));
    assert_eq!(g.target_offset, [0.0, 0.0, 3.0, 0.0]);
}

#[test]
fn fixed_and_icon_coordinates_project_onto_canonical_x_in_all_directions() {
    let mut node = graph(1).nodes[0];
    node.anchor_y = Some(10.0);
    for (dir, flow, side, half) in [
        (Direction::Down, Side::Bottom, Side::Left, 40.0),
        (Direction::Up, Side::Top, Side::Left, 40.0),
        (Direction::Right, Side::Right, Side::Top, 20.0),
        (Direction::Left, Side::Left, Side::Top, 20.0),
    ] {
        let project = |hint| held_offset(dir, &node, half * 2.0, Side::Bottom, hint);
        assert_eq!(
            project(PortSideHint::FixedOffset {
                side: flow,
                offset: 0.0
            }),
            Some(0.0)
        );
        assert_eq!(
            project(PortSideHint::FixedOffset {
                side: flow,
                offset: 3.0
            }),
            Some(3.0)
        );
        assert_eq!(
            project(PortSideHint::FixedOffset { side, offset: -4.0 }),
            Some(-half)
        );
        assert_eq!(project(PortSideHint::Side(side)), Some(-half));
        assert_eq!(
            project(PortSideHint::Auto),
            if half == 20.0 { Some(-10.0) } else { None }
        );
    }
}

#[test]
fn crossings_protect_inner_runs_and_choose_shorter_then_earlier_inner_segments() {
    use Kind::*;
    let g = expanded(
        &[&[0, 1, 2, 3, 4], &[5, 6, 7, 8, 9]],
        &[
            Dummy, Label, Node, Dummy, Node, Dummy, Node, Label, Dummy, Node,
        ],
        &[(0, 8), (1, 7), (3, 5), (2, 6), (4, 9)],
    );
    let blocked = conflicts(
        &g,
        &[0, 1, 2, 3, 4, 0, 1, 2, 3, 4],
        &mut Work::new(&mut NoopWorkControl),
    )
    .unwrap();
    assert_eq!(blocked, [true, false, true, true, false]);
    let tie = expanded(&[&[0, 1], &[2, 3]], &[Dummy; 4], &[(0, 3), (1, 2)]);
    assert_eq!(
        conflicts(&tie, &[0, 1, 0, 1], &mut Work::new(&mut NoopWorkControl)).unwrap(),
        [false, true]
    );
}

#[test]
fn reverse_topological_pull_tightens_loose_blocks_and_uses_physical_margins() {
    let g = expanded(&[&[0, 1, 2], &[3, 4]], &[Kind::Node; 5], &[]);
    let blocks = Blocks {
        root: vec![0, 1, 2, 3, 2],
        shift: vec![0.0, 0.0, 0.0, 0.0, 3.0],
        ..Blocks::default()
    };
    let ext = [(5.0, 12.0), (9.0, 3.0), (8.0, 5.0), (3.0, 5.0), (6.0, 4.0)];
    for right in [false, true] {
        let xs = compact(
            &g,
            &ext,
            &blocks,
            right,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        assert_eq!(xs[1] - xs[0], 21.0);
        assert_eq!(xs[2] - xs[1], 11.0);
        assert_eq!(xs[4] - xs[3], 11.0);
        assert_eq!(xs[4] - xs[2], 3.0);
    }
    let c = Component {
        margin_left: vec![0.0, 12.0],
        margin_right: vec![22.0, 0.0],
        ..Default::default()
    };
    let g = expanded(&[&[0, 1, 2]], &[Kind::Node, Kind::Node, Kind::Label], &[]);
    let opts = Options::default();
    let node = 5.0 + opts.spacing.node / 2.0;
    let label = 5.0 + opts.spacing.edge / 2.0;
    assert_eq!(extents(&g, &c, &opts, 0), (node, node + 22.0));
    assert_eq!(extents(&g, &c, &opts, 1), (node + 12.0, node));
    assert_eq!(extents(&g, &c, &opts, 2), (label, label));
}

#[test]
fn a_parallel_fixed_port_bundle_uses_its_weighted_offset_in_every_sweep() {
    let g = expanded(
        &[&[0], &[1]],
        &[Kind::Node; 2],
        &[(0, 1), (0, 1), (0, 1), (0, 1), (0, 1)],
    );
    let source = [10., 16., 25., 34., 38.];
    let target = [7., 17., 13., 35., 40.];
    let source_roles = [End::Held; 5];
    let target_roles = [End::Held, End::Held, End::Held, End::Held, End::Arrives];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    for top_down in [true, false] {
        let (list, peer, own, other, own_roles, peer_roles) = if top_down {
            (
                &g.pred,
                &g.from,
                &target,
                &source,
                &target_roles,
                &source_roles,
            )
        } else {
            (
                &g.succ,
                &g.to,
                &source,
                &target,
                &source_roles,
                &target_roles,
            )
        };
        for right in [true, false] {
            let sweep = Sweep {
                pos: &[0, 0],
                blocked: &[false, false, false, true, false],
                lists: list,
                peer,
                own_offset: own,
                peer_offset: other,
                fixed: Some(FixedPorts {
                    own: own_roles,
                    peer: peer_roles,
                    weights: &[4., 1., 1., 10., 10.],
                }),
                lanes: None,
            };
            let mut blocks = Blocks::default();
            blocks.prepare(g.rank.len(), &mut work).unwrap();
            sweep
                .align(&g.layers, top_down, right, &mut blocks, &mut work)
                .unwrap();
            assert_eq!(blocks.shift[1] - blocks.shift[0], 3.0);

            // Offsets 3 and 12 delimit the weighted median interval. Keep the chosen
            // occurrence (12) rather than moving both attachments out of alignment.
            let tied = Sweep {
                fixed: Some(FixedPorts {
                    own: own_roles,
                    peer: peer_roles,
                    weights: &[1., 1., 2., 10., 10.],
                }),
                ..sweep
            };
            tied.align(&g.layers, top_down, right, &mut blocks, &mut work)
                .unwrap();
            assert_eq!(blocks.shift[1] - blocks.shift[0], 12.0);
        }
    }
}

#[test]
fn four_passes_align_ports_not_centers_in_real_expanded_chains() {
    for dir in [
        Direction::Down,
        Direction::Up,
        Direction::Left,
        Direction::Right,
    ] {
        let mut graph = graph(2);
        graph.direction = dir;
        let side = super::super::physical_side(dir, Side::Bottom);
        let face = super::super::physical_side(dir, Side::Top);
        let mut e = edge(0, 1);
        e.source_port = PortSideHint::FixedOffset { side, offset: 12.0 };
        e.target_port = PortSideHint::FixedOffset {
            side: face,
            offset: -4.0,
        };
        e.label = Some(Size {
            width: 30.0,
            height: 9.0,
        });
        graph.edges.push(e);
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let opts = Options {
            inline_labels: false,
            ..Options::default()
        };
        let cs = validate::components(&graph, &opts, &mut work).unwrap();
        let mut g = Expanded::default();
        let (o, _) =
            super::super::prepare_component(&cs[0], &graph, &opts, &mut work, &mut g).unwrap();
        let xs = assign(&mut g, &cs[0], Some(&o), &graph, &opts, &mut work).unwrap();
        assert_eq!(g.source_offset, [12.0, 0.0]);
        assert_eq!(g.target_offset, [0.0, -4.0]);
        assert_eq!(xs[0] + 12.0, xs[1] - 4.0);
        assert_eq!(xs[0] + 12.0, xs[g.label_vertex[0].unwrap() as usize]);
    }
}

#[test]
fn interruption_before_balance_is_published_preserves_both_offset_arrays() {
    struct Budget(u64);
    impl WorkControl for Budget {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
            Ok(())
        }
    }
    let mut graph = graph(3);
    graph.edges = vec![edge(0, 1), edge(0, 2)];
    let options = Options::default();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let components = validate::components(&graph, &options, &mut work).unwrap();
    let component = &components[0];
    let mut g = Expanded::default();
    let (orientation, _) =
        super::super::prepare_component(component, &graph, &options, &mut work, &mut g).unwrap();
    let solve = |g: &mut Expanded, budget: &mut Budget| {
        assign(
            g,
            component,
            Some(&orientation),
            &graph,
            &options,
            &mut Work::new(budget),
        )
    };
    let mut unlimited = Budget(u64::MAX);
    let expected = solve(&mut g, &mut unlimited).unwrap();
    let cost = u64::MAX - unlimited.0;
    g.source_offset.fill(777.0);
    g.target_offset.fill(-777.0);
    assert_eq!(
        solve(&mut g, &mut Budget(cost - 1)),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
    assert_eq!(g.source_offset, [777.0; 2]);
    assert_eq!(g.target_offset, [-777.0; 2]);
    assert_eq!(solve(&mut g, &mut Budget(cost)).unwrap(), expected);
    assert_eq!(g.source_offset, [-8.0, 8.0]);
    assert_eq!(g.target_offset, [0.0, 0.0]);
}

#[test]
fn extreme_marker_width_with_side_hint_does_not_overflow_or_panic() {
    use crate::{MarkerMetrics, Options, layout};

    let role = [End::Leaves; 3];
    let ids = [0, 1, 2];
    let markers = [1e308; 3];
    let mut offsets = [0.0; 3];
    let (mut free_edges, mut steps) = (Vec::new(), Vec::new());
    spread_face(
        &ids,
        &role,
        &markers,
        &mut offsets,
        100.0,
        &Spacing::default(),
        (&mut free_edges, &mut steps),
        &mut Work::new(&mut NoopWorkControl),
    )
    .unwrap();
    assert!(
        offsets
            .iter()
            .all(|x| x.is_finite() && x.abs() <= 50.0 + 1e-9)
    );

    let mut g = graph(3);
    for target in 1..=2 {
        let mut e = edge(0, target);
        e.source_port = PortSideHint::Side(Side::Bottom);
        e.start_marker = MarkerMetrics {
            length: 0.0,
            width: 1e308,
        };
        g.edges.push(e);
    }
    let out = layout(&g, &Options::default()).unwrap();
    assert!(out.nodes.iter().all(|r| r.x.is_finite() && r.y.is_finite()));
    assert!(
        out.edges
            .iter()
            .flat_map(|e| &e.points)
            .all(|p| p.x.is_finite() && p.y.is_finite())
    );
}
