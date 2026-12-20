use super::super::{BoundaryRank, Csr, Link};
use super::*;
use crate::{
    EdgeSpec, LayoutError, LayoutScratch, NodeId, NodeSpec, NoopWorkControl, OrderHint, Point,
    PositionHint, Size, WorkControl, layout_with_control,
};

struct Case {
    g: Expanded,
    c: Component,
    orientation: Orientation,
    graph: Graph,
    options: Options,
}

impl Case {
    fn new(real: usize, rows: &[&[u32]], chains: &[&[u32]]) -> Self {
        let n = rows.iter().map(|r| r.len()).sum();
        let mut g = Expanded {
            layers: rows.iter().map(|r| r.to_vec()).collect(),
            rank: vec![0; n],
            logical_rank: (0..rows.len() as u64).collect(),
            kind: (0..n)
                .map(|v| if v < real { Kind::Node } else { Kind::Dummy })
                .collect(),
            width: (0..n).map(|v| if v < real { 20. } else { 0. }).collect(),
            height: vec![0.; n],
            direct: vec![false; chains.len()],
            label_vertex: vec![None; chains.len()],
            ..Default::default()
        };
        for (r, row) in rows.iter().enumerate() {
            for &v in *row {
                g.rank[v as usize] = r as u32;
            }
        }
        let nodes: Vec<_> = (0..real)
            .map(|v| {
                NodeSpec::new(
                    Size {
                        width: 20.,
                        height: 20.,
                    },
                    v as u32,
                )
            })
            .collect();
        let mut c = Component {
            nodes: nodes.clone(),
            ids: (0..real as u32).collect(),
            margin_left: vec![0.; real],
            margin_right: vec![0.; real],
            ..Default::default()
        };
        let mut graph = Graph {
            nodes,
            ..Default::default()
        };
        let mut pairs = std::collections::BTreeSet::new();
        for (i, chain) in chains.iter().enumerate() {
            let (from, to) = (chain[0], *chain.last().unwrap());
            g.has_parallel_links |= !pairs.insert((from, to));
            c.links.push(Link {
                from,
                to,
                edge: i as u32,
                span: 1,
                weight: 1.,
            });
            graph
                .edges
                .push(EdgeSpec::new(NodeId(from).into(), NodeId(to).into()));
            for pair in chain.windows(2) {
                g.from.push(pair[0]);
                g.to.push(pair[1]);
                g.source_offset.push(0.);
                g.target_offset.push(0.);
                g.weight.push(1.);
            }
            g.chains.push(chain.to_vec().into());
        }
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        g.pred = Csr::new(n, g.to.iter().copied(), &mut work).unwrap();
        g.succ = Csr::new(n, g.from.iter().copied(), &mut work).unwrap();
        let mut options = Options::default();
        options.spacing.node = 10.;
        options.spacing.edge = 4.;
        options.spacing.corner_clearance = 0.;
        options.spacing.port_pitch = 8.;
        options.spacing.min_port_pitch = 4.;
        Self {
            g,
            c,
            orientation: Orientation {
                reversed: vec![false; chains.len()],
                topo: Vec::new(),
                cyclic_sccs: 0,
            },
            graph,
            options,
        }
    }
    fn geom<'a>(
        &'a self,
        x: &[f64],
        scratch: &'a mut GeometryScratch,
        work: &mut Work<'_>,
    ) -> Geometry<'a> {
        Geometry::new(
            &self.g,
            (&self.c, &self.orientation),
            &self.graph,
            &self.options,
            x,
            (scratch, &mut Vec::new()),
            work,
        )
        .unwrap()
    }
    fn run(&mut self, x: &mut [f64], work: &mut Work<'_>) -> LayoutResult<()> {
        refine(
            &mut self.g,
            &self.c,
            &self.orientation,
            &self.graph,
            &self.options,
            x,
            work,
        )
    }
}

#[test]
fn weighted_projection_pools_separated_centers_by_their_anchor_weights() {
    let mut values = [72., 54.];
    assert!(weighted_pava(
        &mut values,
        &[0., 20.],
        Interval { lo: 0., hi: 120. },
        ZeroGap::Ordered,
        &mut Vec::new(),
        |i| [9., 1.][i],
    ));
    assert!((values[0] - 68.2).abs() < 1e-10);
    assert!((values[1] - 88.2).abs() < 1e-10);
}

#[test]
fn full_anchor_weight_requires_unchanged_size_and_known_incident_signature() {
    let size = Size {
        width: 20.,
        height: 30.,
    };
    let prior = PositionHint {
        center: Point { x: 15., y: 35. },
        size,
        incident_signature: Some(42),
    };
    let mut node = NodeSpec::new(size, 0);
    node.order_hint = Some(OrderHint {
        rank: 1,
        cross_key: 35.,
    });
    node.order_hint_direction = Some(Direction::Left);
    node.set_position_hint(prior, Some(42));
    assert_eq!(node.position_hint_in(Direction::Left, 1), Some((35., true)));

    node.size.width += 5.;
    assert_eq!(
        node.position_hint_in(Direction::Left, 1),
        Some((35., false))
    );
    node.size = size;
    for signature in [Some(7), None] {
        node.set_position_hint(prior, signature);
        assert_eq!(
            node.position_hint_in(Direction::Left, 1),
            Some((35., false))
        );
    }
}

#[test]
fn projection_respects_boundary_pins_group_proxies_and_protected_forks() {
    let mut case = Case::new(6, &[&[0], &[1, 2, 3, 4], &[5]], &[&[0, 2], &[2, 5]]);
    case.g.kind[0] = Kind::StartPort;
    case.c.nodes[0].solver.boundary = Some(BoundaryRank::Start);
    case.c.nodes[3].solver.pin = 1;
    case.c.nodes[4].solver.group_proxy = true;
    for ((node, &rank), wanted) in case
        .c
        .nodes
        .iter_mut()
        .zip(&case.g.rank)
        .zip([300., 130., 70., 70., 20., 140.])
    {
        node.order_hint = Some(OrderHint {
            rank: rank as i32,
            cross_key: wanted,
        });
        node.order_hint_direction = Some(Direction::Down);
        node.set_position_hint(
            PositionHint {
                center: Point { x: wanted, y: 0. },
                size: node.size,
                incident_signature: Some(1),
            },
            Some(1),
        );
    }
    let initial = [80., 10., 100., 200., 290., 140.];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    work.charge(100).unwrap(); // Account for the required passes this fixture skips.
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = case.geom(&initial, &mut geometry_scratch, &mut work);
    s.data.protected[1] = true;
    stabilize_mental_map(
        &mut s,
        &case.c,
        Direction::Down,
        &case.options,
        &mut PassScratch::default(),
        &mut ProjectionScratch::default(),
        &mut work,
    )
    .unwrap();
    for v in [0, 1, 3, 4] {
        assert_eq!(s.data.x[v], initial[v]);
    }
    assert!(s.data.x[2] < 80. && s.data.x[2] >= 40.);
    assert!(work.editor_choice);
}

#[test]
fn measured_release_centers_stage_and_publish_and_routes_audit_monotonically_in_four_directions() {
    for direction in [
        Direction::Down,
        Direction::Up,
        Direction::Right,
        Direction::Left,
    ] {
        let horizontal = matches!(direction, Direction::Left | Direction::Right);
        let mut graph = Graph {
            direction,
            ..Default::default()
        };
        let gate = Size {
            width: 171.,
            height: 171.,
        };
        let stadium = Size {
            width: 171.25,
            height: 45.,
        };
        let rectangle = Size {
            width: 152.,
            height: 45.,
        };
        for (seq, size) in [
            stadium, gate, rectangle, rectangle, rectangle, rectangle, stadium, stadium,
        ]
        .into_iter()
        .enumerate()
        {
            let mut node = NodeSpec::new(size, seq as u32);
            node.port_span = Some(if size == gate {
                0.
            } else if size == stadium {
                if horizontal {
                    0.
                } else {
                    size.width - size.height
                }
            } else if horizontal {
                size.height - 16.
            } else {
                size.width - 16.
            });
            graph.nodes.push(node);
        }
        for (source, target, label) in [
            (0, 1, None),
            (1, 2, Some(20.44)),
            (1, 3, Some(14.42)),
            (2, 4, None),
            (2, 5, None),
            (4, 6, None),
            (5, 6, None),
            (3, 7, None),
        ] {
            let mut edge = EdgeSpec::new(NodeId(source).into(), NodeId(target).into());
            edge.label = label.map(|width| Size { width, height: 21. });
            graph.edges.push(edge);
        }
        let drawing = crate::layout(&graph, &Options::default()).unwrap();
        let cross = |x: f64, y: f64| if horizontal { y } else { x };
        let center = |node: usize| {
            let point = drawing.nodes[node].center();
            cross(point.x, point.y)
        };
        let midpoint = center(4).midpoint(center(5));
        assert_eq!(center(2), midpoint, "Stage release, {direction:?}");
        assert_eq!(center(6), midpoint, "Publish, {direction:?}");
        let audit = &drawing.edges[6].points;
        assert!(audit.len() >= 2);
        let across = audit.iter().map(|point| cross(point.x, point.y));
        assert!(
            across.clone().is_sorted() || across.rev().is_sorted(),
            "Audit → Publish, {direction:?}"
        );
        assert_eq!(drawing.stats.routed_crossings, 0);
    }
}

#[test]
fn private_fork_and_join_keep_the_same_axis_after_settle_and_snap() {
    let mut case = Case::new(
        7,
        &[&[5], &[0, 4], &[1, 2, 6], &[3]],
        &[&[5, 0], &[0, 1], &[0, 2], &[1, 3], &[2, 3], &[4, 6]],
    );
    let mut x = [44., 15., 95., 85., 140., 44., 160.];
    case.run(&mut x, &mut Work::new(&mut NoopWorkControl))
        .unwrap();
    assert_eq!(x[0], x[1].midpoint(x[2]));
    assert_eq!(x[3], x[0]);
    assert_eq!(
        x[5], x[0],
        "the straight upstream spine moves with the fork"
    );
    for row in &case.g.layers {
        for p in row.windows(2) {
            assert!(x[p[1] as usize] - x[p[0] as usize] >= 30.);
        }
    }
}

#[test]
fn binary_fan_preserves_a_shared_straight_spine_and_its_branch_ports() {
    let spine = Case::new(
        8,
        &[&[7], &[4], &[0, 6, 1], &[2, 3, 5]],
        &[&[7, 4], &[4, 0], &[4, 1], &[0, 2], &[0, 3], &[1, 3]],
    );
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let mut geometry = spine.geom(
        &[30., 130., 10., 90., 30., 160., 80., 30.],
        &mut geometry_scratch,
        &mut work,
    );
    center_forks(&mut geometry, 8, &mut PassScratch::default(), &mut work).unwrap();
    assert_eq!(
        [geometry.data.x[7], geometry.data.x[4], geometry.data.x[0]],
        [30.; 3]
    );

    let mut case = Case::new(4, &[&[0, 1], &[2, 3]], &[&[0, 2], &[0, 3], &[1, 3]]);
    case.g.target_offset.copy_from_slice(&[0., -2., 2.]);
    let mut x = [0., 100., 0., 60.];
    case.run(&mut x, &mut work).unwrap();
    assert_eq!(x[0], 29.);
    assert_eq!(
        x[0],
        (x[2] + case.g.target_offset[0]).midpoint(x[3] + case.g.target_offset[1])
    );
    assert!(
        case.g.target_offset[2] - case.g.target_offset[1] >= case.options.spacing.min_port_pitch
    );
}

#[test]
fn diamond_polish_clamps_to_loop_clearance_and_does_not_touch_interleaved_branches() {
    let mut c = Case::new(
        5,
        &[&[0, 1], &[2, 3], &[4]],
        &[&[0, 2], &[0, 3], &[1, 3], &[2, 4], &[3, 4]],
    );
    c.c.margin_left[1] = 12.;
    let mut x = [12., 56., 20., 80., 60.];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = c.geom(&x, &mut geometry_scratch, &mut work);
    center_forks(&mut s, 5, &mut PassScratch::default(), &mut work).unwrap();
    assert_eq!(s.data.x[0], 14.);
    assert_eq!(s.data.x[1] - s.data.x[0], 42.);
    c.g.layers[1].insert(1, 5);
    c.g.kind.push(Kind::Node);
    c.g.width.push(20.);
    c.g.height.push(20.);
    c.g.rank.push(1);
    c.c.nodes.push(NodeSpec::new(
        Size {
            width: 20.,
            height: 20.,
        },
        5,
    ));
    c.c.margin_left.push(0.);
    c.c.margin_right.push(0.);
    c.g.pred = Csr::new(6, c.g.to.iter().copied(), &mut work).unwrap();
    c.g.succ = Csr::new(6, c.g.from.iter().copied(), &mut work).unwrap();
    x[0] = 12.;
    let mut xx = x.to_vec();
    xx.push(50.);
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = c.geom(&xx, &mut geometry_scratch, &mut work);
    center_forks(&mut s, 6, &mut PassScratch::default(), &mut work).unwrap();
    assert_eq!(s.data.x[0], 12.);
}

#[test]
fn pava_pools_weighted_means_and_projects_to_common_bounds() {
    let mut pools = Vec::new();
    let mut xs = [8., -2., 6.];
    assert!(pava(
        &mut xs,
        &[0., 2., 2.],
        Interval { lo: 0., hi: 10. },
        ZeroGap::Equal,
        &mut pools
    ));
    assert_eq!(xs, [2., 4., 6.]);
    let mut xs = [-9., 9., 20.];
    assert!(pava(
        &mut xs,
        &[0., 0., 4.],
        Interval { lo: -3., hi: 6. },
        ZeroGap::Equal,
        &mut pools
    ));
    assert_eq!(xs, [0., 0., 6.]);
    let mut xs = [7., 8.];
    assert!(!pava(
        &mut xs,
        &[0., 4.],
        Interval { lo: 0., hi: 2. },
        ZeroGap::Equal,
        &mut pools
    ));
    assert_eq!(xs, [7., 8.]);
}

#[test]
fn crowded_fixed_ports_use_the_pitch_that_fits_their_own_interval() {
    let mut case = Case::new(
        6,
        &[&[0], &[1, 2, 3, 4, 5]],
        &[&[0, 1], &[0, 2], &[0, 3], &[0, 4], &[0, 5]],
    );
    case.g.width[0] = 120.;
    case.c.nodes[0].port_span = Some(100.);
    case.g
        .source_offset
        .copy_from_slice(&[-6., -1., 0., 1., 6.]);
    for (edge, offset) in [(0, -6.), (4, 6.)] {
        case.graph.edges[edge].source_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset,
        };
    }
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let x = [100., 0., 50., 100., 150., 200.];
    for (reversed, expected) in [
        (false, [-6., -2., 0., 2., 6.]),
        (true, [-6., -3., 0., 3., 6.]),
    ] {
        case.orientation.reversed[2] = reversed;
        let mut geometry_scratch = GeometryScratch::default();
        let mut s = case.geom(&x, &mut geometry_scratch, &mut work);
        settle(
            &mut s,
            6,
            &case.options,
            &mut PassScratch::default(),
            &mut work,
        )
        .unwrap();
        assert_eq!(s.data.dx[BOTTOM], expected);
    }
}

#[test]
fn held_ports_partition_pava_including_reversed_semantic_ends_and_horizontal_anchors() {
    let mut c = Case::new(
        6,
        &[&[0], &[1, 2, 3, 4, 5]],
        &[&[0, 1], &[0, 2], &[0, 3], &[0, 4], &[0, 5]],
    );
    c.graph.direction = Direction::Right;
    c.g.width[0] = 120.;
    c.c.nodes[0].size.height = 120.;
    c.c.nodes[0].port_span = Some(100.);
    c.c.nodes[1].anchor_y = Some(4.);
    c.orientation.reversed[2] = true;
    c.graph.edges[2].target_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 0.,
    };
    c.g.source_offset.copy_from_slice(&[-20., -8., 0., 8., 20.]);
    c.graph.edges[4].source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: 20.,
    };
    let x = [100., 0., 48., 100., 152., 204.];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = c.geom(&x, &mut geometry_scratch, &mut work);
    settle(
        &mut s,
        6,
        &c.options,
        &mut PassScratch::default(),
        &mut work,
    )
    .unwrap();
    assert_eq!(s.data.dx[BOTTOM][2], 0.);
    assert_eq!(s.data.dx[BOTTOM][4], 20.);
    assert_eq!(s.data.dx[TOP][0], -6.);
    assert!(s.data.dx[BOTTOM][1] <= -8.);
    assert!(s.data.dx[BOTTOM][3] >= 8.);
    assert!(s.data.dx[BOTTOM].windows(2).all(|p| p[1] - p[0] >= 8.));

    // A natural-face PortSideHint::Side is free to settle rather than pinned as Role::Held.
    c.graph.edges[4].source_port = PortSideHint::Side(Side::Right);
    let mut free_geom = GeometryScratch::default();
    let mut free_s = c.geom(&x, &mut free_geom, &mut work);
    assert_ne!(free_s.data.role[BOTTOM][4], Role::Held);
    settle(
        &mut free_s,
        6,
        &c.options,
        &mut PassScratch::default(),
        &mut work,
    )
    .unwrap();
    assert!(
        free_s.data.dx[BOTTOM][4] < 20.
            && free_s.data.dx[BOTTOM][4] - free_s.data.dx[BOTTOM][3] >= 8.
    );
}

#[test]
fn labels_share_a_legal_chain_column_and_rigid_blocks_respect_snap_limits() {
    let mut c = Case::new(4, &[&[0], &[2, 4], &[5, 3], &[1]], &[&[0, 4, 5, 1]]);
    c.g.kind[5] = Kind::Label;
    c.g.width[5] = 20.;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = c.geom(
        &[10., 60., 20., 90., 50., 50.],
        &mut geometry_scratch,
        &mut work,
    );
    align_labels(&mut s, &mut work).unwrap();
    assert_eq!([s.data.x[4], s.data.x[5]], [60., 60.]);
    let c = Case::new(3, &[&[0], &[1], &[2]], &[&[0, 1], &[1, 2]]);
    for (end, want) in [(15., 10.), (25., 25.)] {
        let mut geometry_scratch = GeometryScratch::default();
        let mut s = c.geom(&[10., 10., end], &mut geometry_scratch, &mut work);
        snap(&mut s, &c.c, &mut PassScratch::default(), &mut work).unwrap();
        assert_eq!(s.data.x, [10., 10., want]);
    }
}

#[test]
fn label_alignment_charges_and_can_interrupt_a_long_bare_chain() {
    #[derive(Default)]
    struct Meter {
        attempted: u64,
    }
    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }

        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.attempted += units;
            Err(WorkError::Interrupted)
        }
    }

    let chain: Vec<u32> = std::iter::once(0)
        .chain(2..4096)
        .chain(std::iter::once(1))
        .collect();
    let rows: Vec<_> = chain.chunks(1).collect();
    let case = Case::new(2, &rows, &[&chain]);
    let mut scratch = GeometryScratch::default();
    let mut geom = case.geom(
        &vec![0.0; chain.len()],
        &mut scratch,
        &mut Work::new(&mut NoopWorkControl),
    );
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    align_labels(&mut geom, &mut work).unwrap();
    work.finish().unwrap();
    assert!(work.completed() >= chain.len() as u64 - 2);

    let mut meter = Meter::default();
    assert_eq!(
        align_labels(&mut geom, &mut Work::new(&mut meter)),
        Err(WorkError::Interrupted.into())
    );
    assert!((1..chain.len() as u64 - 2).contains(&meter.attempted));
}

#[test]
fn equal_tier_proxies_snap_flush_across_labels_without_moving_held_ports() {
    let mut case = Case::new(
        4,
        &[&[0, 2], &[4, 5, 6], &[3, 1]],
        &[&[0, 4, 1], &[0, 5, 1], &[0, 6, 1]],
    );
    case.c.nodes[0].solver.group_proxy = true;
    case.c.nodes[1].solver.group_proxy = true;
    case.g.width[..2].fill(160.);
    case.g.width[4..].fill(18.);
    case.g.kind[4..].fill(Kind::Label);
    case.g.label_vertex = vec![Some(4), Some(5), Some(6)];
    for (edge, (a, b)) in case
        .graph
        .edges
        .iter_mut()
        .zip([(6., -3.), (-2., -4.), (35., -40.)])
    {
        edge.source_port = PortSideHint::FixedOffset {
            side: Side::Bottom,
            offset: a,
        };
        edge.target_port = PortSideHint::FixedOffset {
            side: Side::Top,
            offset: b,
        };
    }
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    for (neighbor, expect_flush) in [(270., true), (200., false)] {
        let mut geometry_scratch = GeometryScratch::default();
        let mut s = case.geom(
            &[100., 138., neighbor, 38., 65., 104., 143.],
            &mut geometry_scratch,
            &mut work,
        );
        let mut blocks = Blocks::default();
        blocks.rebuild(s.g).unwrap();
        let ports = s.data.dx.clone();
        let moved =
            snap_label_bundles(&mut s, &case.c, &mut blocks, &mut Vec::new(), &mut work).unwrap();
        assert_eq!(moved, expect_flush);
        assert_eq!(s.data.dx, ports);
        assert_eq!(blocks.root[0] == blocks.root[1], expect_flush);
        if expect_flush {
            assert_eq!(s.data.x[..2], [138., 138.]);
        } else {
            assert_eq!(s.data.x[..2], [100., 138.]);
        }
    }
}

#[test]
fn straightening_keeps_symmetric_lenses_and_omits_only_clear_label_corridors() {
    let c = Case::new(
        2,
        &[&[0], &[2, 3], &[4, 5], &[1]],
        &[&[0, 2, 4, 1], &[0, 3, 5, 1]],
    );
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = c.geom(
        &[50., 50., 40., 62., 42., 60.],
        &mut geometry_scratch,
        &mut work,
    );
    straighten(&mut s, &c.options, &mut PassScratch::default(), &mut work).unwrap();
    assert_eq!(s.data.x, [50., 50., 48., 52., 48., 52.]);
    assert!(s.data.keep.iter().all(|&v| v));
    let mut c = Case::new(
        4,
        &[&[0, 2], &[4, 8], &[5, 6], &[7, 9], &[1, 3]],
        &[&[0, 4, 5, 7, 1], &[2, 8, 6, 9, 3]],
    );
    c.g.kind[6] = Kind::Label;
    c.g.width[6] = 12.;
    c.options.routing = RoutingStyle::Polyline;
    for (label, want) in [(70., false), (18., true)] {
        let mut geometry_scratch = GeometryScratch::default();
        let mut s = c.geom(
            &[10., 10., 70., 70., 8., 0., label, 8., 70., 70.],
            &mut geometry_scratch,
            &mut work,
        );
        straighten(&mut s, &c.options, &mut PassScratch::default(), &mut work).unwrap();
        assert_eq!(s.data.keep[5], want);
        assert!(s.data.keep[6]);
        assert!(s.data.x[5] + 2. <= s.data.x[6] - 8.);
    }
}

#[test]
fn separated_twin_chords_keep_their_natural_width_and_need_no_waypoints() {
    let mut case = Case::new(
        2,
        &[&[0], &[2, 3], &[4, 5], &[1]],
        &[&[0, 2, 4, 1], &[0, 3, 5, 1]],
    );
    case.g.width[..2].fill(160.);
    case.g.source_offset = vec![-40., 0., 0., 40., 0., 0.];
    case.g.target_offset = vec![0., 0., -30., 0., 0., 30.];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scratch = GeometryScratch::default();
    let mut geometry = case.geom(&[100., 100., 64., 136., 67., 133.], &mut scratch, &mut work);
    straighten(
        &mut geometry,
        &case.options,
        &mut PassScratch::default(),
        &mut work,
    )
    .unwrap();
    for (actual, expected) in
        geometry.data.x[2..]
            .iter()
            .zip([190. / 3., 410. / 3., 200. / 3., 400. / 3.])
    {
        assert!(
            (actual - expected).abs() < 1e-8,
            "{actual}, expected {expected}"
        );
    }
    assert!(geometry.data.keep[2..].iter().all(|&keep| !keep));
}

#[test]
fn competing_boundary_ports_do_not_block_an_uncontested_alignment() {
    let mut case = Case::new(6, &[&[0, 1, 2], &[3, 4, 5]], &[&[0, 4], &[1, 3], &[2, 5]]);
    case.g.kind[..3].fill(Kind::StartPort);
    case.g.width[..3].fill(0.);
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scratch = GeometryScratch::default();
    let mut geometry = case.geom(&[10., 20., 30., 20., 50., 90.], &mut scratch, &mut work);
    align_ports(&mut geometry, &mut RowScratch::default(), &mut work).unwrap();
    assert_eq!(&geometry.data.x[..3], &[33., 37., 90.]);
}

#[test]
fn inner_boundary_ports_keep_the_shell_pitch_when_almost_aligned() {
    let mut case = Case::new(6, &[&[0, 1, 2], &[3, 4, 5]], &[&[0, 3], &[1, 4], &[2, 5]]);
    case.g.kind[..3].fill(Kind::StartPort);
    case.g.width[..3].fill(0.);
    case.options.spacing.min_port_pitch = 8.;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scratch = GeometryScratch::default();
    let mut geometry = case.geom(&[10., 20., 30., 20., 21., 90.], &mut scratch, &mut work);
    align_ports(&mut geometry, &mut RowScratch::default(), &mut work).unwrap();
    assert!(geometry.data.x[1] - geometry.data.x[0] >= 8.);
    assert_eq!(geometry.data.x[2], 90.);
}

#[test]
fn orthogonal_bare_ranks_do_not_spread_a_short_shift_into_multiple_jogs() {
    let mut case = Case::new(2, &[&[0], &[2], &[3], &[4], &[1]], &[&[0, 2, 3, 4, 1]]);
    case.options.routing = RoutingStyle::Orthogonal;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scratch = GeometryScratch::default();
    let mut geometry = case.geom(&[100., 109., 100., 100., 100.], &mut scratch, &mut work);
    straighten(
        &mut geometry,
        &case.options,
        &mut PassScratch::default(),
        &mut work,
    )
    .unwrap();
    assert_eq!(geometry.data.x[2..], [100., 100., 100.]);
}

#[test]
fn independent_lenses_keep_their_own_axes_when_edge_spacing_is_zero() {
    let mut case = Case::new(
        4,
        &[&[0, 1], &[4, 5, 6, 7], &[2, 3]],
        &[&[0, 4, 2], &[0, 5, 2], &[1, 6, 3], &[1, 7, 3]],
    );
    case.options.spacing.edge = 0.;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let mut s = case.geom(
        &[0., 100., 0., 100., 1., 4., 96., 99.],
        &mut geometry_scratch,
        &mut work,
    );
    straighten(
        &mut s,
        &case.options,
        &mut PassScratch::default(),
        &mut work,
    )
    .unwrap();
    assert_eq!(&s.data.x[4..], &[0., 0., 100., 100.]);
    assert!(s.data.keep.iter().all(|&keep| keep));
}

#[test]
fn near_vertical_dummies_snap_to_the_attachment_with_clearance_and_keep_held_geometry() {
    let mut case = Case::new(4, &[&[0], &[4, 2], &[5, 3], &[1]], &[&[0, 4, 5, 1]]);
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let x = [10., 50.6, 120., 120., 50.42, 50.23];
    let mut geometry_scratch = GeometryScratch::default();
    let mut geometry = case.geom(&x, &mut geometry_scratch, &mut work);
    let offsets = geometry.data.dx.clone();
    let ports = PortRuns::default();
    de_jitter(
        &mut geometry,
        &case.options,
        &ports,
        &mut Vec::new(),
        &mut work,
    )
    .unwrap();
    assert_eq!(&geometry.data.x[..4], &x[..4]);
    assert_eq!(&geometry.data.x[4..], &[50.6, 50.6]);
    assert_eq!(geometry.data.dx, offsets);

    let mut geometry_scratch = GeometryScratch::default();
    let mut geometry = case.geom(&x, &mut geometry_scratch, &mut work);
    geometry.data.protected[4] = true;
    geometry.data.twin[5] = 0;
    de_jitter(
        &mut geometry,
        &case.options,
        &ports,
        &mut Vec::new(),
        &mut work,
    )
    .unwrap();
    assert_eq!(geometry.data.x, x);

    let x = [10., 50.6, 120., 67.4, 50.42, 50.23];
    let mut geometry_scratch = GeometryScratch::default();
    let mut geometry = case.geom(&x, &mut geometry_scratch, &mut work);
    assert!(geometry.movable(5).hi < x[1]);
    de_jitter(
        &mut geometry,
        &case.options,
        &ports,
        &mut Vec::new(),
        &mut work,
    )
    .unwrap();
    assert_eq!(&geometry.data.x[4..], &[x[1], x[1]]);

    case.options.spacing.node = case.options.spacing.edge;
    let x = [10., 50.6, 120., 64.4, 50.42, 50.23];
    let mut geometry_scratch = GeometryScratch::default();
    let mut geometry = case.geom(&x, &mut geometry_scratch, &mut work);
    let before = geometry.movable(5);
    de_jitter(
        &mut geometry,
        &case.options,
        &ports,
        &mut Vec::new(),
        &mut work,
    )
    .unwrap();
    assert!(before.hi < x[1]);
    assert_eq!(&geometry.data.x[4..], &[before.hi, before.hi]);
}

#[test]
fn de_jitter_uses_both_edge_end_slots_around_a_held_contact() {
    let mut case = Case::new(
        5,
        &[&[0], &[3, 5, 2, 4], &[1]],
        &[&[0, 5, 1], &[2, 1], &[3, 1], &[0, 4]],
    );
    case.options.spacing.port_pitch = 0.5;
    case.options.spacing.min_port_pitch = 0.5;
    case.graph.edges[1].target_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 0.0,
    };
    case.g.target_offset[1] = 0.75;
    case.g.target_offset[3] = -4.0;
    case.g.source_offset[4] = 8.0;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut scratch = GeometryScratch::default();
    let x = [-0.75, 0.0, 60.0, -60.0, 100.0, 0.0];
    let mut geometry = case.geom(&x, &mut scratch, &mut work);
    let mut ports = PortRuns::default();
    port_runs(
        &geometry,
        case.c.nodes.len(),
        &case.options,
        &mut ports,
        &mut Vec::new(),
        &mut work,
    )
    .unwrap();

    for (segment, side, vertex) in [(0, BOTTOM, 0), (1, TOP, 1)] {
        let slot = ports.slots[segment][side];
        let run = &ports.runs[slot.run];
        assert_eq!((run.v, run.side), (vertex, side));
        assert_eq!(ports.edges[run.edges.start + slot.index], segment);
        assert_eq!(ports.slots[segment][1 - side].run, PortSlot::UNASSIGNED.run);
    }
    assert_eq!(ports.slots[2][TOP].run, PortSlot::UNASSIGNED.run);
    assert!(!port_accepts(&geometry, &ports, 1, TOP, 1, -0.75));
    assert!(port_accepts(&geometry, &ports, 0, BOTTOM, 0, 0.75));

    de_jitter(
        &mut geometry,
        &case.options,
        &ports,
        &mut Vec::new(),
        &mut work,
    )
    .unwrap();
    // Both ends are within micro drift. The target's split run prevents the
    // source alignment from crossing the held contact, so the dummy uses the target.
    assert_eq!(geometry.data.x[5], 0.75);
    assert_eq!(&geometry.data.x[..5], &x[..5]);
}

#[test]
fn late_cancellation_does_not_publish_coordinates_offsets_or_waypoint_flags() {
    struct Meter {
        checks: usize,
        stop: usize,
    }
    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            self.checks += 1;
            if self.checks == self.stop {
                Err(WorkError::Interrupted)
            } else {
                Ok(())
            }
        }
        fn charge(&mut self, _: u64) -> Result<(), WorkError> {
            Ok(())
        }
    }
    let case = || Case::new(3, &[&[0], &[1, 2]], &[&[0, 1], &[0, 2]]);
    let mut meter = Meter { checks: 0, stop: 0 };
    let mut fresh = case();
    let initial = [10., 0., 60.];
    let mut expected = initial;
    fresh
        .run(&mut expected, &mut Work::new(&mut meter))
        .unwrap();
    let mut c = case();
    let mut x = initial;
    let mut stop = Meter {
        checks: 0,
        stop: meter.checks,
    };
    let before = (
        c.g.source_offset.clone(),
        c.g.target_offset.clone(),
        c.g.keep.clone(),
    );
    assert_eq!(
        c.run(&mut x, &mut Work::new(&mut stop)),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
    assert_eq!(x, initial);
    assert_eq!(
        (&c.g.source_offset, &c.g.target_offset, &c.g.keep),
        (&before.0, &before.1, &before.2)
    );
    let scratch = &c.g.refine_scratch;
    assert!(scratch.retained_bytes() > 0);
    let coordinates = scratch.geometry.x.as_ptr();
    let ports = scratch.passes.ports.edges.as_ptr();
    let mut retry = Meter { checks: 0, stop: 0 };
    c.run(&mut x, &mut Work::new(&mut retry)).unwrap();
    assert_eq!(x, expected);
    assert_eq!(c.g.source_offset, fresh.g.source_offset);
    assert_eq!(c.g.target_offset, fresh.g.target_offset);
    assert_eq!(c.g.keep, fresh.g.keep);
    assert_eq!(retry.checks, meter.checks);
    assert_eq!(c.g.refine_scratch.geometry.x.as_ptr(), coordinates);
    assert_eq!(c.g.refine_scratch.passes.ports.edges.as_ptr(), ports);
}

#[test]
fn refine_capacity_obeys_frame_retention_and_optional_paths() {
    let case = Case::new(3, &[&[0], &[1, 2]], &[&[0, 1], &[0, 2]]);
    let curved = Options {
        routing: RoutingStyle::Curved,
        ..case.options
    };
    let polyline = Options {
        routing: RoutingStyle::Polyline,
        ..case.options
    };
    let mut scratch = LayoutScratch::default();
    let solve = |scratch: &mut LayoutScratch, options| {
        layout_with_control(&case.graph, options, scratch, &mut NoopWorkControl).unwrap()
    };
    let expected = solve(&mut scratch, &curved);
    let bytes = scratch.retained_bytes();
    {
        let frame = scratch.frame();
        let refine = &frame.expanded.refine_scratch;
        assert!((1..=bytes).contains(&refine.retained_bytes()));
        assert_eq!(refine.mental_map.retained_bytes(), 0);
        assert_eq!(refine.passes.clearance.capacity(), 0);
    }
    assert_eq!(solve(&mut scratch, &curved), expected);
    assert_eq!(scratch.retained_bytes(), bytes);

    solve(&mut scratch, &polyline);
    assert!(
        scratch
            .frame()
            .expanded
            .refine_scratch
            .passes
            .clearance
            .capacity()
            > 0
    );
    assert_eq!(solve(&mut scratch, &curved), expected);
    assert!(
        scratch
            .frame()
            .expanded
            .refine_scratch
            .passes
            .clearance
            .is_empty()
    );

    let mut rows = LayoutScratch::with_max_retained_row_bytes(bytes);
    assert_eq!(solve(&mut rows, &polyline), solve(&mut scratch, &polyline));
    assert!((1..bytes).contains(&rows.retained_bytes()));
    assert_eq!(rows.frame().expanded.refine_scratch.retained_bytes(), 0);
    for mut zero in [
        LayoutScratch::with_max_retained_bytes(0),
        LayoutScratch::with_max_retained_row_bytes(0),
    ] {
        assert_eq!(solve(&mut zero, &curved), expected);
        assert_eq!(zero.retained_bytes(), 0);
    }
}

#[test]
fn port_accepts_finds_free_edges_in_every_split_run_around_a_held_port() {
    let mut case = Case::new(4, &[&[0], &[1, 2, 3]], &[&[0, 1], &[0, 2], &[0, 3]]);
    case.g.width[0] = 120.0;
    case.c.nodes[0].size.width = 120.0;
    case.graph.nodes[0].size.width = 120.0;
    // Pin the middle edge (edge 1) so the bottom face of node 0 splits into two separate
    // free runs `[edge 0]` and `[edge 2]` with identical `(v = 0, side = BOTTOM)` keys.
    case.graph.edges[1].source_port = PortSideHint::FixedOffset {
        side: Side::Bottom,
        offset: 0.0,
    };
    case.g.source_offset.copy_from_slice(&[-30.0, 0.0, 30.0]);
    let x = [0.0, -40.0, 0.0, 40.0];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let s = case.geom(&x, &mut geometry_scratch, &mut work);
    let mut ports = PortRuns::default();
    let mut edges_scratch = Vec::new();
    port_runs(
        &s,
        4,
        &case.options,
        &mut ports,
        &mut edges_scratch,
        &mut work,
    )
    .unwrap();
    let matching_runs = ports
        .runs
        .iter()
        .filter(|r| r.v == 0 && r.side == BOTTOM)
        .count();
    assert_eq!(matching_runs, 2, "expected two split runs around held port");
    assert!(
        port_accepts(&s, &ports, 0, BOTTOM, 0, -25.0),
        "first split run must accept valid alignment"
    );
    assert!(
        port_accepts(&s, &ports, 0, BOTTOM, 2, 25.0),
        "second split run must accept valid alignment"
    );
    assert!(
        !port_accepts(&s, &ports, 0, BOTTOM, 2, -25.0),
        "second split run must reject crossing across the held port"
    );
    assert!(
        !port_accepts(&s, &ports, 0, BOTTOM, 1, 0.0),
        "a held port has no movable slot even when its neighbors do"
    );
    assert!(
        !port_accepts(&s, &PortRuns::default(), 0, BOTTOM, 1, 0.0),
        "empty run fallback must reject held ports"
    );
}

#[test]
fn extreme_marker_width_with_side_hint_and_nan_pava_never_panic() {
    use crate::MarkerMetrics;

    let mut values = [0.0, 10.0];
    let mut pools = Vec::new();
    assert!(!weighted_pava(
        &mut values,
        &[0.0, f64::NAN],
        Interval {
            lo: -50.0,
            hi: 50.0
        },
        ZeroGap::Equal,
        &mut pools,
        |_| 1.0,
    ));

    let mut graph = Graph {
        nodes: (0..3)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 100.0,
                        height: 40.0,
                    },
                    seq,
                )
            })
            .collect(),
        ..Default::default()
    };
    for target in 1..=2 {
        let mut e = EdgeSpec::new(NodeId(0).into(), NodeId(target).into());
        e.source_port = PortSideHint::Side(Side::Bottom);
        e.start_marker = MarkerMetrics {
            length: 0.0,
            width: 1e308,
        };
        graph.edges.push(e);
    }
    let out = layout_with_control(
        &graph,
        &Options::default(),
        &mut LayoutScratch::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    assert!(
        out.edges
            .iter()
            .flat_map(|e| &e.points)
            .all(|p| p.x.is_finite() && p.y.is_finite())
    );
}

#[test]
fn er_four_edge_scaled_marker_gaps_never_abort_weighted_pava() {
    use crate::MarkerMetrics;

    let mut case = Case::new(
        5,
        &[&[0], &[1, 2, 3, 4]],
        &[&[0, 1], &[0, 2], &[0, 3], &[0, 4]],
    );
    case.g.width[0] = 110.0;
    case.c.nodes[0].size.width = 110.0;
    case.graph.nodes[0].size.width = 110.0;
    case.options.spacing.corner_clearance = 0.0;
    case.options.spacing.port_pitch = 16.0;
    case.options.spacing.min_port_pitch = 8.0;
    for edge in &mut case.graph.edges {
        edge.start_marker = MarkerMetrics {
            length: 18.0,
            width: 36.0,
        };
    }
    case.g
        .source_offset
        .copy_from_slice(&[-45.0, -15.0, 15.0, 45.0]);
    let x = [0.0, -90.0, -30.0, 30.0, 90.0];
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut geometry_scratch = GeometryScratch::default();
    let s = case.geom(&x, &mut geometry_scratch, &mut work);
    let mut ports = PortRuns::default();
    let mut edges_scratch = Vec::new();
    port_runs(
        &s,
        5,
        &case.options,
        &mut ports,
        &mut edges_scratch,
        &mut work,
    )
    .unwrap();
    assert_eq!(ports.runs.len(), 1);
    let f = &ports.runs[0];
    let gaps = &ports.gaps[f.edges.clone()];
    let total: f64 = gaps[1..].iter().sum();
    assert!(
        f.bounds.lo <= f.bounds.hi - total,
        "scaled marker gaps must stay within bounds without 1-ULP overshoot: lo={}, hi={}, total={total}",
        f.bounds.lo,
        f.bounds.hi
    );
    let mut values = [-40.0, -10.0, 10.0, 40.0];
    let mut pools = Vec::new();
    assert!(
        pava(&mut values, gaps, f.bounds, ZeroGap::Equal, &mut pools),
        "weighted_pava must not abort on ER 4-edge span=110, marker_width=36"
    );
}

#[test]
fn declined_mental_map_trial_preserves_shared_port_runs_for_straighten() {
    use crate::{OrderHint, Point, PositionHint};

    struct OptionalCap {
        budget: u64,
        used: u64,
        declined: bool,
    }
    impl WorkControl for OptionalCap {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, _: u64) -> Result<(), WorkError> {
            Ok(())
        }
        fn try_charge_optional(&mut self, units: u64, _: u64) -> Result<bool, WorkError> {
            if self.used + units > self.budget {
                self.declined = true;
                return Ok(false);
            }
            self.used += units;
            Ok(true)
        }
    }

    let make_case = |with_hints: bool| {
        let mut case = Case::new(4, &[&[0], &[1, 2, 3]], &[&[0, 1], &[0, 2], &[0, 3]]);
        case.g.width[0] = 120.0;
        case.c.nodes[0].size.width = 120.0;
        case.graph.nodes[0].size.width = 120.0;
        if with_hints {
            for (i, cx) in [80.0, 20.0, 80.0, 140.0].into_iter().enumerate() {
                let rank = i32::from(i > 0);
                let hint = PositionHint {
                    center: Point {
                        x: cx,
                        y: f64::from(rank) * 80.0,
                    },
                    size: case.c.nodes[i].size,
                    incident_signature: Some(i as u64 + 1),
                };
                for node in [&mut case.c.nodes[i], &mut case.graph.nodes[i]] {
                    node.order_hint = Some(OrderHint {
                        rank,
                        cross_key: cx,
                    });
                    node.order_hint_direction = Some(Direction::Down);
                    node.set_position_hint(hint, Some(i as u64 + 1));
                }
            }
        }
        case
    };

    let initial = [0.0, -40.0, 0.0, 40.0];
    let mut baseline = make_case(false);
    let mut expected_x = initial;
    baseline
        .run(&mut expected_x, &mut Work::new(&mut NoopWorkControl))
        .unwrap();
    let expected_runs = baseline.g.refine_scratch.passes.ports.runs.len();
    let expected_edges = baseline.g.refine_scratch.passes.ports.edges.clone();
    assert!(expected_runs > 0 && expected_edges.len() == 3);

    // Probe total optional work needed for the mental-map trial, then decline mid-settle at
    // every partial budget so `port_runs` inside the trial aborts partway through.
    let mut probe_case = make_case(true);
    let mut probe_ctrl = OptionalCap {
        budget: u64::MAX,
        used: 0,
        declined: false,
    };
    let mut probe_x = initial;
    probe_case
        .run(&mut probe_x, &mut Work::new(&mut probe_ctrl))
        .unwrap();
    assert!(probe_ctrl.used > 0);

    let mut saw_decline = false;
    for cap in 0..probe_ctrl.used {
        let mut case = make_case(true);
        let mut ctrl = OptionalCap {
            budget: cap,
            used: 0,
            declined: false,
        };
        let mut x = initial;
        case.run(&mut x, &mut Work::new(&mut ctrl)).unwrap();
        if ctrl.declined {
            saw_decline = true;
            assert_eq!(
                x, expected_x,
                "budget {cap}: declined trial must match baseline x"
            );
            assert_eq!(
                case.g.source_offset, baseline.g.source_offset,
                "budget {cap}: declined trial must match baseline source_offset"
            );
            assert_eq!(
                case.g.refine_scratch.passes.ports.runs.len(),
                expected_runs,
                "budget {cap}: passes.ports must not be truncated by declined trial"
            );
            assert_eq!(
                case.g.refine_scratch.passes.ports.edges, expected_edges,
                "budget {cap}: passes.ports edges must stay intact"
            );
        }
    }
    assert!(
        saw_decline,
        "expected at least one declined optional budget"
    );
}
