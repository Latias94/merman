use super::*;
use crate::{NodeId, NoopWorkControl, WorkControl};

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}
fn size(w: f64, h: f64) -> Size {
    Size {
        width: w,
        height: h,
    }
}
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn edge(a: u32, b: u32) -> EdgeSpec {
    EdgeSpec::new(NodeId(a).into(), NodeId(b).into())
}
fn seed_edge(a: Rect, b: Rect) -> EdgeGeometry {
    EdgeGeometry {
        points: vec![
            route_point(p(a.center().x, a.y + a.height), Axis::Vertical),
            route_point(p(b.center().x, b.y), Axis::Vertical),
        ],
        ports: (Side::Bottom, Side::Top),
        label_center: None,
        start_label_center: None,
        end_label_center: None,
        shared_bus: false,
        corridor_clearance: 0.0,
        reversed_for_ranking: false,
    }
}
fn fixture(nodes: Vec<Rect>, ends: &[(u32, u32)]) -> (Drawing, Expanded, Component, Graph) {
    let mut graph = Graph::default();
    graph.nodes.extend(
        nodes
            .iter()
            .enumerate()
            .map(|(id, r)| NodeSpec::new(size(r.width, r.height), id as u32)),
    );
    graph.edges.extend(ends.iter().map(|&(a, b)| edge(a, b)));
    let mut c = Component::default();
    c.ids.extend(0..nodes.len() as u32);
    c.nodes = graph.nodes.clone();
    let mut edges = Vec::new();
    for (i, &(a, b)) in ends.iter().enumerate() {
        if a != b {
            c.links.push(super::super::Link {
                from: a,
                to: b,
                edge: i as u32,
                span: 1,
                weight: 1.0,
            });
            edges.push((i as u32, seed_edge(nodes[a as usize], nodes[b as usize])));
        }
    }
    let mut g = Expanded::default();
    g.direct.resize(c.links.len(), false);
    (Drawing { nodes, edges }, g, c, graph)
}
fn solve(d: &mut Drawing, g: &Expanded, c: &Component, graph: &Graph) -> LayoutResult<()> {
    let mut ctrl = NoopWorkControl;
    let mut work = Work::new(&mut ctrl);
    finish(d, g, c, graph, &Options::default(), &mut work)?;
    work.finish()
}

#[test]
fn marked_loop_contacts_spread_monotonically_as_the_face_grows() {
    let options = Options::default();
    let marker_half_width = 4.1;
    let width = 2.0 * marker_half_width;
    let inset_transition = options.spacing.corner_clearance * 4.0;
    let loop_spec = super::super::Loop {
        edge: 0,
        node: 0,
        side: Side::Right,
        reach: 30.0,
    };
    let mut before = 0.0;
    for height in [
        width - 0.01,
        width,
        width + 0.01,
        2.0 * width - 0.01,
        2.0 * width,
        2.0 * width + 0.01,
        inset_transition - 0.01,
        inset_transition,
        inset_transition + 0.01,
        80.0,
    ] {
        let shape = size(52.0, height);
        let route = loop_geometry(
            rect(0.0, 0.0, shape.width, shape.height),
            &NodeSpec::new(shape, 0),
            &loop_spec,
            (0, 1, marker_half_width),
            &edge(0, 0),
            Direction::Down,
            &options,
        )
        .unwrap();
        let spacing = (route.points[0].y - route.points.last().unwrap().y).abs();
        assert!(spacing >= before, "{height}: {before} -> {spacing}");
        let required = marker_half_width + options.spacing.corner_clearance.min(height * 0.25);
        let inset = route.points[0]
            .y
            .min(height - route.points.last().unwrap().y);
        assert!(inset + 1e-9 >= required.min(height * 0.5));
        before = spacing;
    }
}
// Independent axis/interval checks on the public route, including its terminal shafts.
fn check_path(points: &[RoutePoint], boxes: &[Rect]) {
    for seg in points.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        if a.x == b.x && a.y == b.y {
            continue;
        }
        assert_eq!(
            b.axis,
            if a.x == b.x {
                Axis::Vertical
            } else {
                Axis::Horizontal
            }
        );
        assert!(a.x == b.x || a.y == b.y);
        for r in boxes {
            let hit = if a.x == b.x {
                r.x < a.x
                    && a.x < r.x + r.width
                    && r.y.max(a.y.min(b.y)) < (r.y + r.height).min(a.y.max(b.y))
            } else {
                r.y < a.y
                    && a.y < r.y + r.height
                    && r.x.max(a.x.min(b.x)) < (r.x + r.width).min(a.x.max(b.x))
            };
            assert!(!hit, "{seg:?} hits {r:?}");
        }
    }
}

fn check_simple_coincident_loop(edge: &EdgeGeometry, at: Point, marker_length: f64) {
    let mut points: Vec<_> = edge.points.iter().copied().map(point).collect();
    points.dedup();
    assert_eq!(points.first(), Some(&at));
    assert_eq!(points.last(), Some(&at));
    let shaft = along_side(Bounds::between(at, points[1]), edge.ports.0);
    assert!(shaft.1 - shaft.0 >= marker_length);

    // Strip the reverse traversal of the shared lead. The remaining closed part must be
    // simple and must meet the shared lead only at the fork.
    let common = points
        .iter()
        .zip(points.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    assert!(common > 1 && 2 * common + 3 <= points.len(), "{points:?}");
    let fork = common - 1;
    let last_leg = points.len() - common - 1;
    let legs = &points[..=last_leg + 1];
    for (i, a) in legs.windows(2).enumerate() {
        for (j, b) in legs.windows(2).enumerate().skip(i + 1) {
            let neighbors = j == i + 1 || (j == last_leg && (i == fork || i + 1 == fork));
            let [a, b] = [Bounds::between(a[0], a[1]), Bounds::between(b[0], b[1])];
            let intersection = [
                a.x[1].min(b.x[1]) - a.x[0].max(b.x[0]),
                a.y[1].min(b.y[1]) - a.y[0].max(b.y[0]),
            ];
            if neighbors {
                assert_eq!(
                    intersection,
                    [0.0, 0.0],
                    "overlap at {i}, {j} in {points:?}"
                );
            } else {
                assert!(
                    intersection.iter().any(|&v| v < 0.0),
                    "intersection at {i}, {j} in {points:?}"
                );
            }
        }
    }
}
fn label_rect(at: Point, s: Size) -> Rect {
    rect(
        at.x - s.width / 2.0,
        at.y - s.height / 2.0,
        s.width,
        s.height,
    )
}
fn disjoint(a: Rect, b: Rect) -> bool {
    a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y
}

#[test]
fn alternate_loops_keep_the_true_box_and_place_a_tall_label_in_its_reserved_band() {
    let owner = rect(0.0, 0.0, 20.0, 20.0);
    let wall = rect(36.0, -19.0, 21.0, 14.0);
    let (mut d, g, mut c, mut graph) = fixture(vec![owner, wall], &[(0, 0), (0, 0), (0, 0)]);
    for (i, (right, reach)) in [(true, 42.0), (false, 22.0), (true, 84.0)]
        .into_iter()
        .enumerate()
    {
        c.loops.push(super::super::Loop {
            edge: i as u32,
            node: 0,
            side: if right { Side::Right } else { Side::Left },
            reach,
        });
        if i != 1 {
            graph.edges[i].label = Some(size(20.0, 60.0));
        }
    }
    solve(&mut d, &g, &c, &graph).unwrap();
    assert_eq!(d.nodes[0], owner);
    assert_eq!(
        d.edges
            .iter()
            .map(|(id, e)| (*id, e.ports.0))
            .collect::<Vec<_>>(),
        [(0, Side::Right), (1, Side::Left), (2, Side::Right)]
    );
    for (i, (_, e)) in d.edges.iter().enumerate() {
        assert_eq!(e.points.len(), 4);
        check_path(&e.points, &d.nodes);
        if let Some(at) = e.label_center {
            let r = label_rect(at, graph.edges[i].label.unwrap());
            assert!(disjoint(r, wall) && disjoint(r, owner));
            assert!(r.x >= e.points[1].x);
            assert!(r.x + r.width <= owner.x + owner.width + c.loops[i].reach);
        }
    }
    assert_ne!(d.edges[0].1.points[0].y, d.edges[2].1.points[0].y);
}

#[test]
fn fixed_and_anchored_sides_route_through_their_middle_label_around_foreign_boxes() {
    let (mut d, g, mut c, mut graph) = fixture(
        vec![
            rect(0., 0., 20., 30.),
            rect(110., 100., 30., 40.),
            rect(30., -10., 22., 85.),
            rect(60., 50., 18., 75.),
        ],
        &[(0, 1)],
    );
    c.nodes[1].anchor_y = Some(7.0);
    graph.edges[0].source_port = PortSideHint::FixedOffset {
        side: Side::Right,
        offset: -9.0,
    };
    graph.edges[0].target_port = PortSideHint::Side(Side::Left);
    graph.edges[0].label = Some(size(14., 12.));
    d.edges[0].1.label_center = Some(p(83., 20.));
    d.edges[0].1.reversed_for_ranking = true;
    solve(&mut d, &g, &c, &graph).unwrap();
    let e = &d.edges[0].1;
    assert_eq!(e.ports, (Side::Right, Side::Left));
    assert_eq!(point(e.points[0]), p(20., 6.));
    assert_eq!(point(*e.points.last().unwrap()), p(110., 107.));
    assert!(e.reversed_for_ranking);
    check_path(&e.points, &d.nodes);
    let label = e.label_center.unwrap();
    assert!(e.points.windows(2).any(|s| label.x >= s[0].x.min(s[1].x)
        && label.x <= s[0].x.max(s[1].x)
        && label.y >= s[0].y.min(s[1].y)
        && label.y <= s[0].y.max(s[1].y)));
}

#[test]
fn physical_anchor_and_signed_fixed_offsets_survive_all_canonical_transforms() {
    for dir in [
        Direction::Down,
        Direction::Up,
        Direction::Right,
        Direction::Left,
    ] {
        let mut spec = NodeSpec::new(size(40., 20.), 0);
        spec.anchor_y = Some(3.0);
        let s = canonical_size(dir, spec.size);
        let rect = rect(40., 50., s.width, s.height);
        let o = Port {
            at: rect.center(),
            side: Side::Bottom,
        };
        let anchored = resolve(o, PortSideHint::Side(Side::Right), &spec, rect, dir).unwrap();
        let fixed = resolve(
            o,
            PortSideHint::FixedOffset {
                side: Side::Right,
                offset: 6.0,
            },
            &spec,
            rect,
            dir,
        )
        .unwrap();
        let (side, anchor, off) = match dir {
            Direction::Down => (Side::Right, p(80., 53.), p(80., 66.)),
            Direction::Up => (Side::Right, p(80., 67.), p(80., 54.)),
            Direction::Right => (Side::Bottom, p(43., 90.), p(56., 90.)),
            Direction::Left => (Side::Top, p(43., 50.), p(56., 50.)),
        };
        assert_eq!(anchored.side, side);
        assert_eq!(anchored.at, anchor);
        assert_eq!(fixed.at, off);
    }
}

#[test]
fn capped_direct_edges_get_clear_routes_and_distinct_deferred_labels() {
    let (mut d, mut g, c, mut graph) = fixture(
        vec![
            rect(0., 0., 20., 20.),
            rect(0., 160., 20., 20.),
            rect(-8., 65., 36., 45.),
            rect(72., 0., 16., 20.),
            rect(72., 160., 16., 20.),
        ],
        &[(0, 1), (0, 1), (3, 4)],
    );
    g.direct = [true, true, false].into();
    graph.edges[0].label = Some(size(42., 22.));
    graph.edges[1].label = Some(size(42., 22.));
    graph.edges[2].label = Some(size(18., 20.));
    d.edges[2].1.label_center = Some(p(80., 90.));
    let ordinary = d.edges[2].1.clone();
    solve(&mut d, &g, &c, &graph).unwrap();
    assert_eq!(d.edges[2].1, ordinary);
    let mut boxes = d.nodes.clone();
    boxes.push(label_rect(p(80., 90.), size(18., 20.)));
    for i in 0..2 {
        let e = &d.edges[i].1;
        let label = label_rect(e.label_center.unwrap(), graph.edges[i].label.unwrap());
        assert!(boxes.iter().all(|r| disjoint(*r, label)));
        check_path(&e.points, &boxes);
        boxes.push(label);
    }
    check_path(
        &d.edges[0].1.points,
        &[label_rect(
            d.edges[1].1.label_center.unwrap(),
            graph.edges[1].label.unwrap(),
        )],
    );
}

#[test]
fn terminal_labels_clear_later_markers_middle_labels_nodes_and_one_another() {
    let (mut d, g, c, mut graph) = fixture(
        vec![
            rect(0., 0., 24., 20.),
            rect(0., 200., 24., 20.),
            rect(21., 0., 18., 20.),
            rect(21., 200., 18., 20.),
            rect(-35., 20., 36., 35.),
        ],
        &[(0, 1), (2, 3)],
    );
    for spec in &mut graph.edges {
        spec.start_label = Some(size(25., 17.));
        spec.end_label = Some(size(29., 19.));
    }
    graph.edges[1].start_marker = MarkerMetrics {
        length: 45.,
        width: 37.,
    };
    graph.edges[1].end_marker = MarkerMetrics {
        length: 37.,
        width: 31.,
    };
    graph.edges[0].label = Some(size(35., 20.));
    d.edges[0].1.label_center = Some(p(17., 61.));
    solve(&mut d, &g, &c, &graph).unwrap();
    let mut occupied = d.nodes.clone();
    occupied.extend([
        rect(11.5, 20., 37., 45.),
        rect(14.5, 163., 31., 37.),
        label_rect(p(17., 61.), size(35., 20.)),
    ]);
    for (id, e) in &d.edges {
        let spec = &graph.edges[*id as usize];
        for (p, s) in [
            (e.start_label_center, spec.start_label),
            (e.end_label_center, spec.end_label),
        ] {
            let label = label_rect(p.unwrap(), s.unwrap());
            assert!(
                occupied.iter().all(|r| disjoint(*r, label)),
                "{label:?} vs {occupied:?}"
            );
            occupied.push(label);
        }
    }
}

#[test]
fn bounded_end_label_slide_admits_the_touching_seat_at_its_limit() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut walls = Obstacles::new();
    walls
        .add(
            Owner::Node,
            rect_bounds(rect(-1.0, -1.0, 11.0, 2.0)).unwrap(),
            &mut work,
        )
        .unwrap();
    let origin = Point { x: 0.0, y: 0.0 };
    let slide = |limit, work: &mut Work<'_>| {
        walls
            .slide(
                origin,
                size(2.0, 2.0),
                Side::Right,
                Some(limit),
                |_| true,
                work,
            )
            .unwrap()
    };
    assert_eq!(
        slide(11.0, &mut work),
        Some((Point { x: 11.0, y: 0.0 }, 11.0))
    );
    assert_eq!(slide(11.0_f64.next_down(), &mut work), None);
}

#[test]
fn bounded_end_label_slide_rejects_a_seat_across_a_long_obstacle() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let spec = edge(0, 1);
    for span in [100.0, 400.0] {
        let edge = seed_edge(rect(0., 0., 24., 20.), rect(0., 20. + span, 24., 20.));
        let mut walls = Obstacles::new();
        walls
            .add(
                Owner::Middle(1),
                rect_bounds(rect(-40., 20., 100., span - 10.)).unwrap(),
                &mut work,
            )
            .unwrap();
        let size = size(20., 12.);
        let from = edge.points[0];
        let origin = Point {
            x: from.x,
            y: from.y + 8.0,
        };
        let limit = (0.35 * span).min(64.0);
        assert!(
            walls
                .slide(origin, size, Side::Bottom, Some(limit), |_| true, &mut work)
                .unwrap()
                .is_none()
        );

        let center = end_label(
            (0, &edge),
            false,
            size,
            &spec,
            &Options::default(),
            &walls,
            &mut work,
        )
        .unwrap();
        assert!(center.y > origin.y + limit);
        assert!(
            walls
                .fits(centered_bounds(center, size).unwrap(), None, &mut work)
                .unwrap()
        );
    }
}

#[test]
fn coincident_loop_label_uses_its_run_and_respects_markers_and_other_labels() {
    let mut route = seed_edge(rect(-12.0, -20.0, 24.0, 20.0), rect(-12.0, 0.0, 24.0, 20.0));
    route.ports = (Side::Bottom, Side::Bottom);
    route.points = [
        p(0.0, 0.0),
        p(0.0, 40.0),
        p(60.0, 40.0),
        p(60.0, 80.0),
        p(0.0, 80.0),
        p(0.0, 0.0),
    ]
    .into_iter()
    .map(|at| route_point(at, Axis::Vertical))
    .collect();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut walls = Obstacles::new();
    for (owner, wall) in [
        (Owner::Stroke(0), rect(-60.0, 0.0, 120.0, 110.0)),
        (Owner::Marker(1, Side::Bottom), rect(-60.0, 0.0, 60.0, 22.0)),
        (Owner::End, rect(0.0, 0.0, 60.0, 30.0)),
    ] {
        walls
            .add(owner, rect_bounds(wall).unwrap(), &mut work)
            .unwrap();
    }
    let label_size = size(20.0, 12.0);
    let seat = end_label(
        (0, &route),
        false,
        label_size,
        &edge(0, 0),
        &Options::default(),
        &walls,
        &mut work,
    )
    .unwrap();
    assert!(seat.x < 0.0 && seat.y > 28.0 && seat.y < 40.0, "{seat:?}");
    assert!(
        walls
            .fits(
                centered_bounds(seat, label_size).unwrap(),
                Some(0),
                &mut work
            )
            .unwrap()
    );
}

#[test]
fn interlocking_corridor_is_admitted_before_grid_allocation_and_clears_every_wall() {
    // Each terminal has one open exit. The source must leave up and the target is
    // accessible only from below. None of the two-elbow outside corridors connects them.
    let boxes = [
        rect(-3., -1., 2., 2.),
        rect(1., -1., 2., 2.),
        rect(-1., 1., 2., 2.),
        rect(7., -1., 2., 2.),
        rect(11., -1., 2., 2.),
        rect(9., -3., 2., 2.),
    ];
    struct Meter {
        max: usize,
        used: usize,
    }
    impl WorkControl for Meter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, n: usize) -> Result<(), WorkError> {
            if self.used + n > self.max {
                return Err(WorkError::Interrupted);
            }
            self.used += n;
            Ok(())
        }
    }
    let draw = |boxes: &[Rect], budget| -> LayoutResult<(Vec<Point>, usize)> {
        let mut meter = Meter {
            max: budget,
            used: 0,
        };
        let mut w = Work::new(&mut meter);
        let mut obstacles = Obstacles::new();
        for &b in boxes {
            obstacles.add(Owner::Node, rect_bounds(b)?, &mut w)?;
        }
        let mut path = Vec::new();
        let ports = [
            Port {
                at: p(0., 0.),
                side: Side::Top,
            },
            Port {
                at: p(10., 0.),
                side: Side::Bottom,
            },
        ];
        let walls = obstacles.for_route(0, ports, &mut w)?;
        corridor_connect(
            &mut path,
            p(0., 0.),
            p(10., 0.),
            &walls,
            2.,
            DEFAULT_MAX_ORTHO_GRID_NODES,
            &mut w,
        )?;
        w.finish()?;
        Ok((path, meter.used))
    };
    let (path, units) = draw(&boxes, usize::MAX).unwrap();
    assert_eq!(path, [p(0., 0.), p(0., -1.), p(10., -1.), p(10., 0.)]);
    let pts: Vec<_> = path
        .iter()
        .enumerate()
        .map(|(i, &pt)| {
            route_point(
                pt,
                if i == 0 || path[i - 1].x == pt.x {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                },
            )
        })
        .collect();
    check_path(&pts, &boxes);
    assert!(units > 100);
    assert_eq!(draw(&boxes, units).unwrap().0, path);
    assert_eq!(
        draw(&boxes, 100),
        Err(LayoutError::Work(WorkError::Interrupted))
    );
    assert_eq!(
        draw(&boxes, units - 1),
        Err(LayoutError::Work(WorkError::Interrupted))
    );

    let repeated = boxes.repeat(128);
    let (repeated_path, repeated_units) = draw(&repeated, usize::MAX).unwrap();
    assert_eq!(repeated_path, path);
    assert_eq!(draw(&repeated, repeated_units).unwrap().0, path);
    assert_eq!(
        draw(&repeated, repeated_units - 1),
        Err(LayoutError::Work(WorkError::Interrupted))
    );

    let mut distant = boxes.to_vec();
    distant.extend((0..40).map(|index| {
        let index = f64::from(index);
        rect(100.0 + 5.0 * index, 100.0 + 9.0 * index, 2.0, 2.0)
    }));
    let (windowed, windowed_work) = draw(&distant, 10_000).unwrap();
    assert_eq!(windowed, path);
    // The far walls enter the cheap tests but supply no grid ordinates.
    assert!(windowed_work < units + 2_000, "{windowed_work} vs {units}");
}

#[test]
fn an_anchored_loop_keeps_its_marker_clear_of_the_actual_face_corner() {
    let rect = rect(0.0, 0.0, 40.0, 80.0);
    let mut node = NodeSpec::new(size(40.0, 80.0), 0);
    node.anchor_y = Some(40.0);
    let mut spec = edge(0, 0);
    spec.end_marker = MarkerMetrics {
        length: 10.0,
        width: 48.0,
    };
    let options = Options::default();
    let route = loop_geometry(
        rect,
        &node,
        &super::super::Loop {
            edge: 0,
            node: 0,
            side: Side::Right,
            reach: 40.0,
        },
        (0, 1, spec.end_marker.width / 2.0),
        &spec,
        Direction::Down,
        &options,
    )
    .unwrap();
    let tip = route.points.last().unwrap();
    assert_eq!(tip.y, 44.0);
    assert!(tip.y + spec.end_marker.width / 2.0 + options.spacing.corner_clearance <= rect.height);
}

#[test]
fn coincident_loop_anchors_still_enclose_area_and_markers_can_share_a_shaft() {
    let owner = rect(0., 0., 20., 20.);
    let (mut d, mut g, mut c, mut graph) = fixture(
        vec![owner, rect(70., 90., 20., 20.)],
        &[(0, 1), (0, 1), (0, 0)],
    );
    g.direct.fill(true);
    for e in &mut graph.edges {
        e.source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 0.,
        };
        e.start_marker = MarkerMetrics {
            length: 9.,
            width: 6.,
        };
    }
    graph.edges[2].target_port = graph.edges[2].source_port;
    graph.edges[2].end_marker = MarkerMetrics {
        length: 12.,
        width: 6.,
    };
    c.loops.push(super::super::Loop {
        edge: 2,
        node: 0,
        side: Side::Right,
        reach: 22.,
    });
    solve(&mut d, &g, &c, &graph).unwrap();
    let at = p(20., 10.);
    for (_, e) in &d.edges {
        assert_eq!(point(e.points[0]), at);
        assert!(e.points[1].x - at.x >= 9.);
        check_path(&e.points, &d.nodes);
    }
    let ring = &d.edges[2].1.points;
    assert_eq!(point(*ring.last().unwrap()), at);
    assert!(ring.iter().any(|q| q.y > at.y) && ring.iter().any(|q| q.y < at.y));
    assert!(ring.iter().any(|q| q.x > at.x && q.y != at.y));
    check_simple_coincident_loop(&d.edges[2].1, at, 12.0);
}

#[test]
fn coincident_boundary_loop_routes_a_simple_ring_around_a_wall() {
    let mut options = Options::default();
    options.spacing.edge = 0.0;
    let owner = rect(0.0, 0.0, 20.0, 20.0);
    let obstacle = rect(31.0, -100.0, 60.0, 200.0);
    let mut routes = BoundaryRoutes::new();
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    routes.obstacle(owner, &mut work).unwrap();
    routes.obstacle(obstacle, &mut work).unwrap();
    let mut spec = edge(0, 0);
    spec.start_marker = MarkerMetrics {
        length: 3.0,
        width: 2.0,
    };
    spec.end_marker = MarkerMetrics {
        length: 10.0,
        width: 2.0,
    };
    spec.label = Some(size(8.0, 4.0));
    let at = p(20.0, 10.0);
    let result = routes
        .draw(
            0,
            &spec,
            [(at, Side::Right); 2],
            std::iter::empty(),
            &options,
            &mut work,
        )
        .unwrap();
    check_path(&result.points, &[owner, obstacle]);
    check_simple_coincident_loop(&result, at, 10.0);
    let label = label_rect(result.label_center.unwrap(), spec.label.unwrap());
    assert!(label.x >= result.points.iter().map(|p| p.x).reduce(f64::max).unwrap());
}

#[test]
fn a_missing_dummy_label_moves_out_of_a_sealed_pocket() {
    let (mut d, mut g, c, mut graph) = fixture(
        vec![
            rect(0., 0., 20., 20.),
            rect(0., 160., 20., 20.),
            rect(-20., 65., 60., 5.),
            rect(-20., 110., 60., 5.),
            rect(-20., 65., 5., 50.),
            rect(35., 65., 5., 50.),
        ],
        &[(0, 1)],
    );
    g.direct[0] = true;
    graph.edges[0].label = Some(size(8., 7.));
    solve(&mut d, &g, &c, &graph).unwrap();
    let e = &d.edges[0].1;
    let label = label_rect(e.label_center.unwrap(), graph.edges[0].label.unwrap());
    assert!(label.x + label.width <= -20. || label.x >= 40.);
    check_path(&e.points, &d.nodes);
}

#[test]
fn point_node_loops_have_area_and_named_top_ports_carry_their_label() {
    for height in [0.0, 30.0] {
        let (mut d, g, mut c, mut graph) = fixture(vec![rect(10., 25., 40., height)], &[(0, 0)]);
        c.loops.push(super::super::Loop {
            edge: 0,
            node: 0,
            side: Side::Right,
            reach: 42.,
        });
        graph.edges[0].label = Some(size(20., 18.));
        if height > 0.0 {
            graph.edges[0].source_port = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: -7.,
            };
            graph.edges[0].target_port = PortSideHint::FixedOffset {
                side: Side::Top,
                offset: 3.,
            };
        }
        solve(&mut d, &g, &c, &graph).unwrap();
        let e = &d.edges[0].1;
        check_path(&e.points, &d.nodes);
        if height == 0.0 {
            assert!(e.points.iter().any(|p| p.y > 25.) && e.points.iter().any(|p| p.y < 25.));
        } else {
            assert_eq!(e.ports, (Side::Top, Side::Top));
            assert_eq!(point(e.points[0]), p(23., 25.));
            assert_eq!(point(*e.points.last().unwrap()), p(33., 25.));
            let label = label_rect(e.label_center.unwrap(), graph.edges[0].label.unwrap());
            assert!(
                label.y + label.height <= e.points.iter().map(|p| p.y).reduce(f64::min).unwrap()
            );
        }
    }
}

#[test]
fn port_stub_tolerates_ulp_rounding_at_marker_length_boundary() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let port = Port {
        at: p(1000.0, 0.0),
        side: Side::Right,
    };
    let marker = MarkerMetrics {
        length: 12.0,
        width: 8.0,
    };
    let ulp_wall = RouteWalls(vec![
        rect_bounds(rect(1012.0_f64.next_down(), -10.0, 10.0, 20.0)).unwrap(),
    ]);
    assert!(port.stub(marker, 0.0, &ulp_wall, &mut work).is_ok());
    let short_wall = RouteWalls(vec![rect_bounds(rect(1011.9, -10.0, 10.0, 20.0)).unwrap()]);
    assert!(port.stub(marker, 0.0, &short_wall, &mut work).is_err());
}

#[test]
fn bounds_to_rect_never_shrinks_below_upper_bound() {
    for b in [
        Bounds {
            x: [-0.3, 0.1],
            y: [-0.7, 0.2],
        },
        Bounds {
            x: [-1.0, 1e-16],
            y: [-1e16, 1.0],
        },
        Bounds {
            x: [0.1, 0.3],
            y: [100.3, 100.7],
        },
        Bounds {
            x: [-1e15, 0.3],
            y: [-0.3, 1e15],
        },
    ] {
        let r = bounds_to_rect(b).unwrap().unwrap();
        assert_eq!(r.x, b.x[0]);
        assert_eq!(r.y, b.y[0]);
        assert!(
            r.x + r.width >= b.x[1],
            "x upper bound shrunk: {} < {} for {b:?}",
            r.x + r.width,
            b.x[1]
        );
        assert!(
            r.y + r.height >= b.y[1],
            "y upper bound shrunk: {} < {} for {b:?}",
            r.y + r.height,
            b.y[1]
        );
    }
}

#[test]
fn for_route_keeps_opposing_marker_flush_on_same_plane() {
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut walls = Obstacles::new();
    // Node A right face is at x = 20. Node B left face is at x = 30 with a marker of
    // length 10 reaching x = 20 (flush with Node A's right face!).
    let opposing = Bounds {
        x: [20.0, 30.0],
        y: [0.0, 20.0],
    };
    let sibling = Bounds {
        x: [20.0, 28.0],
        y: [0.0, 20.0],
    };
    walls
        .add(Owner::Marker(1, Side::Left), opposing, &mut work)
        .unwrap();
    walls
        .add(Owner::Marker(2, Side::Right), sibling, &mut work)
        .unwrap();
    walls
        .add(Owner::LaneMarker(3, Side::Left), opposing, &mut work)
        .unwrap();
    walls
        .add(Owner::LaneMarker(4, Side::Right), sibling, &mut work)
        .unwrap();
    let ports = [
        Port {
            at: p(20.0, 10.0),
            side: Side::Right,
        },
        Port {
            at: p(100.0, 10.0),
            side: Side::Left,
        },
    ];
    let filtered = walls.for_route(99, ports, &mut work).unwrap();
    // Only the two Left-side opposing markers remain; the two Right-side co-facial markers are skipped.
    assert_eq!(filtered.0.len(), 2);
    assert!(filtered.0.iter().all(|&b| b == opposing));
}

#[test]
fn ortho_grid_cap_is_honored_and_falls_back_to_perimeter_corridor() {
    // 1. Interlocking corridor with 80+ obstacles and tight ortho grid cap: OrthoRouter exceeds
    //    cap and returns Ok(None), so perimeter fallback provides a clean obstacle-free corridor.
    let mut boxes = vec![
        rect(-3., -1., 2., 2.),
        rect(1., -1., 2., 2.),
        rect(-1., 1., 2., 2.),
        rect(7., -1., 2., 2.),
        rect(11., -1., 2., 2.),
        rect(9., -3., 2., 2.),
    ];
    for i in 0..80 {
        let row = (i / 10) as f64;
        let col = (i % 10) as f64;
        boxes.push(rect(20.0 + col * 6.0, -20.0 + row * 6.0, 3.0, 3.0));
    }
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut obstacles = Obstacles::new();
    for &b in &boxes {
        obstacles
            .add(Owner::Node, rect_bounds(b).unwrap(), &mut work)
            .unwrap();
    }
    let walls = obstacles
        .for_route(
            0,
            [
                Port {
                    at: p(0., 0.),
                    side: Side::Top,
                },
                Port {
                    at: p(10., 0.),
                    side: Side::Bottom,
                },
            ],
            &mut work,
        )
        .unwrap();
    let mut path = Vec::new();
    // Cap = 16 guarantees OrthoRouter hits ExceedsCap on the 86 obstacles.
    corridor_connect(&mut path, p(0., 0.), p(10., 0.), &walls, 2., 16, &mut work).unwrap();
    assert_eq!(path.first(), Some(&p(0., 0.)));
    assert_eq!(path.last(), Some(&p(10., 0.)));
    let pts: Vec<_> = path
        .iter()
        .enumerate()
        .map(|(i, &pt)| {
            route_point(
                pt,
                if i == 0 || path[i - 1].x == pt.x {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                },
            )
        })
        .collect();
    check_path(&pts, &boxes);

    // 2. Staggered multi-row grid where all four straight rays from `a` and `b` hit obstacles,
    //    but horizontal rank gaps allow a 1-bend escape to the outer perimeter.
    let mut staggered = Vec::new();
    for row in 0..8 {
        let shift = if row % 2 == 0 { 0.0 } else { 15.0 };
        for col in 0..10 {
            staggered.push(rect(
                shift + col as f64 * 40.0,
                row as f64 * 60.0,
                28.0,
                24.0,
            ));
        }
    }
    let mut s_walls = Vec::new();
    for &b in &staggered {
        s_walls.push(rect_bounds(b).unwrap());
    }
    let a = p(148.0, 132.0); // Between col 3 and 4 on row 2; blocked in all 4 cardinal directions.
    let b = p(228.0, 252.0); // Between col 5 and 6 on row 4; blocked in all 4 cardinal directions.
    let mut s_path = Vec::new();
    corridor_connect(&mut s_path, a, b, &RouteWalls(s_walls), 4.0, 16, &mut work).unwrap();
    assert_eq!(s_path.first(), Some(&a));
    assert_eq!(s_path.last(), Some(&b));
    let s_pts: Vec<_> = s_path
        .iter()
        .enumerate()
        .map(|(i, &pt)| {
            route_point(
                pt,
                if i == 0 || s_path[i - 1].x == pt.x {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                },
            )
        })
        .collect();
    check_path(&s_pts, &staggered);

    // 3. Respects options.caps.max_ortho_grid_nodes when raised above default vs capped low.
    let mut low_opts = Options::default();
    low_opts.caps.max_ortho_grid_nodes = 16;
    let (mut d, mut g, c, graph) = fixture(
        vec![
            rect(0., 0., 20., 20.),
            rect(0., 160., 20., 20.),
            rect(-20., 65., 60., 5.),
            rect(-20., 110., 60., 5.),
            rect(-20., 65., 5., 50.),
            rect(35., 65., 5., 50.),
        ],
        &[(0, 1)],
    );
    g.direct[0] = true;
    let mut ctrl = NoopWorkControl;
    let mut w = Work::new(&mut ctrl);
    finish(&mut d, &g, &c, &graph, &low_opts, &mut w).unwrap();
    check_path(&d.edges[0].1.points, &d.nodes);
}

#[test]
fn spread_side_ports_avoids_fixed_auto_and_self_loop_ports_and_nests_parallel_same_side() {
    // Case A: FixedOffset at 0.0 + single movable Side(Right) on same face -> zero collision.
    {
        let (mut d, g, c, mut graph) = fixture(
            vec![
                rect(0., 0., 40., 100.),
                rect(120., 0., 40., 100.),
                rect(120., 120., 40., 100.),
            ],
            &[(0, 1), (0, 2)],
        );
        graph.edges[0].source_port = PortSideHint::FixedOffset {
            side: Side::Right,
            offset: 0.0,
        };
        graph.edges[1].source_port = PortSideHint::Side(Side::Right);
        solve(&mut d, &g, &c, &graph).unwrap();
        let p0 = d.edges[0].1.points[0];
        let p1 = d.edges[1].1.points[0];
        assert_eq!(p0.y, 50.0);
        assert!(
            (p1.y - p0.y).abs() >= Options::default().spacing.port_pitch - 1e-6,
            "Side port collided with FixedOffset: p0={p0:?}, p1={p1:?}"
        );
    }

    // Case B: Auto port on Bottom + movable Side(Bottom) -> zero collision.
    {
        let (mut d, g, c, mut graph) = fixture(
            vec![
                rect(0., 0., 100., 40.),
                rect(0., 120., 40., 40.),
                rect(80., 120., 40., 40.),
            ],
            &[(0, 1), (0, 2)],
        );
        graph.edges[0].source_port = PortSideHint::Auto;
        graph.edges[1].source_port = PortSideHint::Side(Side::Bottom);
        solve(&mut d, &g, &c, &graph).unwrap();
        let p0 = d.edges[0].1.points[0];
        let p1 = d.edges[1].1.points[0];
        assert!(
            (p1.x - p0.x).abs() >= Options::default().spacing.port_pitch - 1e-6,
            "Side port collided with Auto port: p0={p0:?}, p1={p1:?}"
        );
    }

    // Case C: Self-loop on Right + movable Side(Right) -> zero collision with either loop contact.
    {
        let (mut d, g, mut c, mut graph) = fixture(
            vec![rect(0., 0., 40., 120.), rect(140., 0., 40., 120.)],
            &[(0, 1), (0, 0)],
        );
        graph.edges[0].source_port = PortSideHint::Side(Side::Right);
        c.loops.push(super::super::Loop {
            edge: 1,
            node: 0,
            side: Side::Right,
            reach: 30.0,
        });
        solve(&mut d, &g, &c, &graph).unwrap();
        let link_p = d.edges[0].1.points[0];
        let loop_a = d.edges[1].1.points[0];
        let loop_b = *d.edges[1].1.points.last().unwrap();
        let pitch = Options::default().spacing.port_pitch;
        assert!(
            (link_p.y - loop_a.y).abs() >= pitch - 1e-6
                && (link_p.y - loop_b.y).abs() >= pitch - 1e-6,
            "Side port collided with self-loop ports: link={link_p:?}, loop=({loop_a:?}, {loop_b:?})"
        );
    }

    // Case D: Parallel same-side (Right, Right) edges invert target face order so they nest
    // concentrically instead of crossing.
    {
        let (mut d, g, c, mut graph) = fixture(
            vec![rect(0., 0., 40., 100.), rect(0., 180., 40., 100.)],
            &[(0, 1), (0, 1)],
        );
        for e in &mut graph.edges {
            e.source_port = PortSideHint::Side(Side::Right);
            e.target_port = PortSideHint::Side(Side::Right);
        }
        solve(&mut d, &g, &c, &graph).unwrap();
        let s0 = d.edges[0].1.points[0].y;
        let t0 = d.edges[0].1.points.last().unwrap().y;
        let s1 = d.edges[1].1.points[0].y;
        let t1 = d.edges[1].1.points.last().unwrap().y;
        assert!(s0 < s1, "source ports should be ordered: {s0} < {s1}");
        assert!(
            t0 > t1,
            "target ports on same-side parallel edges must invert to nest concentrically: {t0} > {t1}"
        );
    }
}

#[test]
fn fixed_offset_self_loop_reserves_matching_side_margins_and_stacked_coincident_labels_stay_local()
{
    use crate::ShapeContourHint;

    // 1. FixedOffset on Left reserves margin_left (not margin_right), and Top sets loop side Top.
    let mut graph = Graph {
        direction: Direction::Down,
        nodes: vec![
            NodeSpec::new(size(60.0, 40.0), 0),
            NodeSpec::new(size(60.0, 40.0), 1),
        ],
        edges: vec![edge(0, 1), edge(0, 0), edge(1, 1)],
        ..Graph::default()
    };
    graph.edges[1].source_port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: -6.0,
    };
    graph.edges[1].target_port = PortSideHint::FixedOffset {
        side: Side::Left,
        offset: 6.0,
    };
    graph.edges[2].source_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: -8.0,
    };
    graph.edges[2].target_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 8.0,
    };
    let comps = super::super::validate::components(
        &graph,
        &Options::default(),
        &mut Work::new(&mut NoopWorkControl),
    )
    .unwrap();
    assert_eq!(comps.len(), 1);
    assert!(comps[0].margin_left[0] > 0.0);
    assert_eq!(comps[0].margin_right[0], 0.0);
    assert_eq!(comps[0].loops[0].side, Side::Left);
    assert_eq!(comps[0].loops[1].side, Side::Top);
    let out = crate::layout(&graph, &Options::default()).unwrap();
    assert_eq!(out.edges[1].ports, (Side::Left, Side::Left));
    assert_eq!(out.edges[2].ports, (Side::Top, Side::Top));
    assert!(
        out.nodes[1].y - (out.nodes[0].y + out.nodes[0].height) >= comps[0].loops[1].reach,
        "Top FixedOffset self-loop must reserve vertical rank gap"
    );

    // 2. Stacked labeled coincident self-loops on a diamond/short node (`safe == 0.0`):
    //    inner ring's label must not force outer rings into a full-component exterior wrap,
    //    and all rings + labels stay clear of neighbor nodes and one another.
    let mut g = Graph {
        direction: Direction::Down,
        nodes: (0..4)
            .map(|seq| {
                let mut n = NodeSpec::new(size(48.0, 24.0), seq);
                if seq == 1 {
                    n.contour = ShapeContourHint::Diamond;
                    n.port_span = Some(0.0);
                    n.perpendicular_port_span = Some(0.0);
                }
                n
            })
            .collect(),
        edges: vec![edge(0, 1), edge(1, 2), edge(0, 3)],
        ..Graph::default()
    };
    for _ in 0..3 {
        let mut l = edge(1, 1);
        l.source_port = PortSideHint::Side(Side::Right);
        l.target_port = PortSideHint::Side(Side::Right);
        l.label = Some(size(24.0, 12.0));
        g.edges.push(l);
    }
    let out = crate::layout(&g, &Options::default()).unwrap();
    let owner = out.nodes[1];
    let mut label_boxes = Vec::new();
    let mut outer_x = owner.x + owner.width;
    for i in 3..6 {
        let e = &out.edges[i];
        check_path(&e.points, &out.nodes);
        let at = point(e.points[0]);
        check_simple_coincident_loop(e, at, 0.0);
        // Every stacked ring must stay local on the right side (never wrapping past node 0/2/3's left).
        let min_x = e.points.iter().map(|q| q.x).fold(f64::INFINITY, f64::min);
        let max_x = e
            .points
            .iter()
            .map(|q| q.x)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            min_x >= owner.x + owner.width - 1e-6,
            "coincident loop {i} wrapped to exterior instead of staying concentric: min_x={min_x}, owner_right={}",
            owner.x + owner.width
        );
        outer_x = outer_x.max(max_x);
        let label = label_rect(e.label_center.unwrap(), g.edges[i].label.unwrap());
        for &node in &out.nodes {
            assert!(disjoint(label, node), "loop {i} label hits node {node:?}");
        }
        for &prev in &label_boxes {
            assert!(
                disjoint(label, prev),
                "loop {i} label overlaps earlier loop label: {label:?} vs {prev:?}"
            );
        }
        label_boxes.push(label);
    }
    for (k, label) in label_boxes.iter().enumerate() {
        assert!(
            label.x >= outer_x - 1e-6,
            "stacked coincident loop label {k} must sit outside outermost ring front {outer_x}: {label:?}"
        );
    }
}
