use crate::{
    Direction, EdgeSpec, Endpoint, Graph, GroupId, GroupSpec, Insets, LayoutScratch, MarkerMetrics,
    NodeId, NodeSpec, Options, OrderHint, Point, PortSideHint, RankConstraint, Rect, RoutePoint,
    Side, Size, TitlePosition, WidthPolicy, WorkControl, WorkError, layout,
    layout_geometry_with_control, layout_with_control,
};

const EPS: f64 = 1e-7;

fn size(width: f64, height: f64) -> Size {
    Size { width, height }
}

fn group(seq: u32, parent: Option<u32>, title: Size) -> GroupSpec {
    let mut spec = GroupSpec::new(seq);
    spec.parent = parent.map(GroupId);
    spec.padding = Insets {
        top: 11.,
        right: 13.,
        bottom: 17.,
        left: 19.,
    };
    spec.title = Some(title);
    spec
}

fn node(seq: u32, parent: Option<u32>) -> NodeSpec {
    let mut spec = NodeSpec::new(size(52., 26.), seq);
    spec.parent = parent.map(GroupId);
    spec
}

fn edge(source: impl Into<Endpoint>, target: impl Into<Endpoint>) -> EdgeSpec {
    EdgeSpec::new(source.into(), target.into())
}

#[test]
fn rank_constraints_project_to_group_proxies_without_inheriting_flow_or_reserving_ports() {
    let mut inner = group(1, Some(0), size(40.0, 16.0));
    inner.direction = Some(Direction::Right);
    let mut graph = Graph::default();
    graph.groups = vec![group(0, None, size(40.0, 16.0)), inner];
    graph.nodes = vec![node(0, Some(1)), node(1, Some(1)), node(2, None)];
    graph.edges = vec![edge(NodeId(0), NodeId(1))];
    graph.rank_constraints = vec![
        RankConstraint::new(NodeId(2).into(), NodeId(0).into(), 1),
        RankConstraint::new(GroupId(0).into(), NodeId(1).into(), 4),
    ];
    let solved = layout(&graph, &Options::default()).unwrap();
    assert_eq!(solved.edges.len(), 1);
    assert!(solved.border_stitches.is_empty() && solved.truncated_routes.is_empty());
    assert_eq!(solved.groups[1].effective_direction, Direction::Right);
    assert!(solved.nodes[2].y + solved.nodes[2].height < solved.groups[0].rect.y);
    assert!(solved.nodes[0].x + solved.nodes[0].width < solved.nodes[1].x);
    graph.rank_constraints.pop();
    let control = layout(&graph, &Options::default()).unwrap();
    assert_eq!(solved.groups, control.groups);
    assert_eq!(solved.nodes, control.nodes);
}

fn label(center: Point, size: Size) -> Rect {
    Rect {
        x: center.x - size.width / 2.,
        y: center.y - size.height / 2.,
        width: size.width,
        height: size.height,
    }
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x + EPS
        && outer.y <= inner.y + EPS
        && inner.x + inner.width <= outer.x + outer.width + EPS
        && inner.y + inner.height <= outer.y + outer.height + EPS
}

fn overlaps(first: Rect, second: Rect) -> bool {
    first.x.max(second.x) + EPS < (first.x + first.width).min(second.x + second.width)
        && first.y.max(second.y) + EPS < (first.y + first.height).min(second.y + second.height)
}

fn on_border(point: &RoutePoint, rect: Rect) -> bool {
    let dx = point.x - rect.x;
    let dy = point.y - rect.y;
    (-EPS..=rect.width + EPS).contains(&dx)
        && (-EPS..=rect.height + EPS).contains(&dy)
        && dx
            .abs()
            .min((dx - rect.width).abs())
            .min(dy.abs())
            .min((dy - rect.height).abs())
            <= EPS
}

fn enters(from: &RoutePoint, to: &RoutePoint, rect: Rect) -> bool {
    let (mut enter, mut leave) = (0_f64, 1_f64);
    for (origin, end, low, extent) in [
        (from.x, to.x, rect.x, rect.width),
        (from.y, to.y, rect.y, rect.height),
    ] {
        let (low, high) = (low + EPS, low + extent - EPS);
        if end == origin {
            if origin <= low || origin >= high {
                return false;
            }
        } else {
            let first = (low - origin) / (end - origin);
            let last = (high - origin) / (end - origin);
            enter = enter.max(first.min(last));
            leave = leave.min(first.max(last));
        }
    }
    enter < leave
}

#[test]
fn nested_and_empty_group_titles_are_contained_and_clear_of_siblings() {
    use TitlePosition::{BottomCenter, BottomLeft, BottomRight, TopCenter, TopLeft, TopRight};

    let mut graph = Graph::default();
    graph.groups = vec![
        group(0, None, size(136., 20.)),
        group(1, Some(0), size(97., 19.)),
        group(2, Some(0), size(72., 17.)),
    ];
    graph.groups[0].min_size.width = 320.;
    graph.groups[2].min_size = size(110., 55.);
    graph.nodes.push(node(3, Some(1)));
    for position in [
        TopLeft,
        TopCenter,
        TopRight,
        BottomLeft,
        BottomCenter,
        BottomRight,
    ] {
        graph.groups[0].title_position = position;
        let drawing = layout(&graph, &Options::default()).unwrap();
        assert_eq!(drawing.groups.len(), 3);
        assert_eq!(drawing.nodes.len(), 1);
        assert!(drawing.edges.is_empty());
        let [outer, nested, empty] = drawing.groups.as_slice() else {
            unreachable!()
        };
        assert!(contains(outer.rect, nested.rect) && contains(outer.rect, empty.rect));
        assert!(contains(nested.rect, drawing.nodes[0]));
        assert!(!overlaps(nested.rect, empty.rect));
        assert!(empty.rect.width >= 110. && empty.rect.height >= 55.);
        for (index, geometry) in drawing.groups.iter().enumerate() {
            let title = label(
                geometry.title_center.unwrap(),
                graph.groups[index].title.unwrap(),
            );
            assert!(
                contains(geometry.rect, title),
                "{position:?} title {index}: {title:?}"
            );
            let contents: &[Rect] = match index {
                0 => &[nested.rect, empty.rect],
                1 => &drawing.nodes,
                _ => &[],
            };
            assert!(contents.iter().all(|&body| !overlaps(title, body)));
            if index == 0 {
                let padding = graph.groups[0].padding;
                let left = outer.rect.x + padding.left + title.width / 2.;
                let right = outer.rect.x + outer.rect.width - padding.right - title.width / 2.;
                assert!(right - left > EPS);
                assert_eq!(
                    title.center().y < outer.rect.center().y,
                    matches!(position, TopLeft | TopCenter | TopRight),
                    "{position:?}"
                );
                let expected = match position {
                    TopLeft | BottomLeft => left,
                    TopRight | BottomRight => right,
                    TopCenter | BottomCenter => outer.rect.center().x.clamp(left, right),
                    TitlePosition::TopAuto => {
                        unreachable!("the test supplies explicit title positions")
                    }
                };
                assert!(
                    (title.center().x - expected).abs() <= EPS,
                    "{position:?}: {title:?}, [{left}, {right}]"
                );
            }
        }
    }
    graph.groups.truncate(1);
    graph.groups[0].min_size = Size::default();
    graph.nodes.clear();
    for position in [TopLeft, TopCenter, TopRight] {
        graph.groups[0].title_position = position;
        let drawing = layout(&graph, &Options::default()).unwrap();
        let outer = &drawing.groups[0];
        let padding = graph.groups[0].padding;
        let width = graph.groups[0].title.unwrap().width;
        let left = outer.rect.x + padding.left + width / 2.;
        let right = outer.rect.x + outer.rect.width - padding.right - width / 2.;
        assert!((right - left).abs() <= EPS);
        assert!((outer.title_center.unwrap().x - left).abs() <= EPS);
    }
}

#[test]
fn mixed_direction_crossings_share_ordered_border_knots_and_clear_siblings() {
    let mut graph = Graph::default();
    graph.groups = vec![
        group(0, None, size(77., 16.)),
        group(1, Some(0), size(85., 18.)),
        group(2, None, size(93., 16.)),
    ];
    graph.nodes = vec![node(3, Some(1)), node(4, Some(1)), node(5, Some(2))];
    graph.edges = vec![
        edge(NodeId(0), NodeId(1)),
        edge(NodeId(0), NodeId(2)),
        edge(NodeId(0), NodeId(2)),
    ];
    let mut options = Options::default();
    options.group_policy.inherit_crossed_direction = false;
    for (root, child) in [
        (Direction::Down, Direction::Right),
        (Direction::Up, Direction::Left),
        (Direction::Right, Direction::Up),
        (Direction::Left, Direction::Down),
    ] {
        graph.direction = root;
        graph.groups[1].direction = Some(child);
        let drawing = layout(&graph, &options).unwrap();
        assert_eq!(drawing.groups[1].effective_direction, child);
        assert_eq!(drawing.edges.len(), 3);
        for (occurrence, route) in drawing.edges.iter().enumerate().skip(1) {
            let knots = &route.points;
            assert!(on_border(knots.first().unwrap(), drawing.nodes[0]));
            assert!(on_border(knots.last().unwrap(), drawing.nodes[2]));
            let mut interior = knots[1..knots.len() - 1].iter();
            for id in [1, 0, 2] {
                assert!(
                    interior.any(|point| on_border(point, drawing.groups[id].rect)),
                    "{root:?} edge #{occurrence}: missing ordered group {id} stitch in {knots:?}"
                );
            }
            let declared: Vec<_> = drawing
                .border_stitches
                .iter()
                .filter(|stitch| stitch.edge.0 as usize == occurrence)
                .collect();
            assert_eq!(
                declared
                    .iter()
                    .map(|stitch| stitch.group.0)
                    .collect::<Vec<_>>(),
                [1, 0, 2]
            );
            assert!(
                declared
                    .windows(2)
                    .all(|pair| pair[0].point < pair[1].point)
            );
            for stitch in declared {
                let point = knots[stitch.point as usize];
                let group = drawing.groups[stitch.group.0 as usize].rect;
                assert!(on_border(&point, group));
                let gap = match stitch.side {
                    crate::Side::Top => point.y - group.y,
                    crate::Side::Bottom => point.y - (group.y + group.height),
                    crate::Side::Left => point.x - group.x,
                    crate::Side::Right => point.x - (group.x + group.width),
                };
                assert!(gap.abs() <= EPS);
            }
            let sibling = drawing.nodes[1];
            assert!(
                knots
                    .windows(2)
                    .all(|pair| !enters(&pair[0], &pair[1], sibling)),
                "{root:?} edge #{occurrence} crosses sibling {sibling:?}"
            );
        }
    }
}

#[test]
fn own_member_edges_keep_the_group_contact_and_label_inside_the_owner() {
    let mut graph = Graph::default();
    graph.groups.push(group(0, None, size(101., 19.)));
    graph.nodes = vec![node(1, Some(0)), node(2, Some(0))];
    graph.edges = vec![edge(GroupId(0), NodeId(0)), edge(NodeId(0), GroupId(0))];
    graph.edges[0].label = Some(size(83., 17.));
    let drawing = layout(&graph, &Options::default()).unwrap();
    let owner = &drawing.groups[0];
    let title = label(owner.title_center.unwrap(), graph.groups[0].title.unwrap());
    let caption = label(
        drawing.edges[0].label_center.unwrap(),
        graph.edges[0].label.unwrap(),
    );
    assert!(contains(owner.rect, caption));
    assert!(!overlaps(title, caption));
    assert!(drawing.nodes.iter().all(|&node| !overlaps(caption, node)));
    for (index, route) in drawing.edges.iter().enumerate() {
        let mut ends = [route.points.first().unwrap(), route.points.last().unwrap()];
        if index == 1 {
            ends.swap(0, 1);
        }
        assert!(on_border(ends[0], owner.rect) && on_border(ends[1], drawing.nodes[0]));
        for point in &route.points {
            assert!(contains(
                owner.rect,
                label(
                    Point {
                        x: point.x,
                        y: point.y
                    },
                    Size::default()
                )
            ));
        }
        for pair in route.points.windows(2) {
            assert!(
                !enters(&pair[0], &pair[1], title),
                "own-member edge #{index} crosses title"
            );
            assert!(!enters(&pair[0], &pair[1], drawing.nodes[1]));
        }
    }
}

#[test]
fn repaired_parentage_and_sparse_truncation_identify_physical_contacts() {
    let mut graph = Graph::default();
    graph.groups = vec![
        group(0, Some(1), size(76., 13.)),
        group(1, Some(0), size(84., 14.)),
        group(2, None, size(70., 14.)),
    ];
    graph.nodes = vec![node(3, Some(1)), node(4, Some(1)), node(5, Some(2))];
    graph.edges = vec![edge(NodeId(0), NodeId(1)), edge(NodeId(1), NodeId(2))];
    let mut options = Options::default();
    let complete = layout(&graph, &options).unwrap();
    assert_eq!(complete.groups[0].parent, None);
    assert_eq!(complete.groups[1].parent, Some(GroupId(0)));
    assert!(contains(complete.groups[0].rect, complete.groups[1].rect));
    assert!(complete.truncated_routes.is_empty());
    assert_eq!(complete.stats.truncated_border_ports, 0);
    for cap in [0, 1] {
        options.caps.max_border_ports = cap;
        let drawing = layout(&graph, &options).unwrap();
        assert!(drawing.stats.truncated_border_ports > 0);
        let [cut] = drawing.truncated_routes.as_slice() else {
            panic!(
                "only the cross-group occurrence can be truncated: {:?}",
                drawing.truncated_routes
            )
        };
        assert_eq!(cut.edge.0, 1);
        assert_ne!(
            (cut.source, cut.target),
            (graph.edges[1].source, graph.edges[1].target)
        );
        let physical = |endpoint| match endpoint {
            Endpoint::Group(id) => drawing.groups[id.0 as usize].rect,
            Endpoint::Node(id) => drawing.nodes[id.0 as usize],
        };
        let route = &drawing.edges[1].points;
        assert!(on_border(route.first().unwrap(), physical(cut.source)));
        assert!(on_border(route.last().unwrap(), physical(cut.target)));
        let intact = &drawing.edges[0].points;
        assert!(on_border(intact.first().unwrap(), drawing.nodes[0]));
        assert!(on_border(intact.last().unwrap(), drawing.nodes[1]));
    }
}

#[test]
fn beside_title_zero_shoulder_capacity_widens_or_reserves_header_and_flags_fixed_strikes() {
    // Part A & B: TopLeft wide title with a FixedOffset port consuming the shoulder alongside
    // movable top border ports forces `beside_title` into its capacity-shortfall path.
    let mut graph = Graph::default();
    let mut g = group(0, None, size(160.0, 20.0));
    g.title_position = TitlePosition::TopLeft;
    g.padding = Insets {
        top: 12.0,
        right: 12.0,
        bottom: 12.0,
        left: 12.0,
    };
    graph.groups = vec![g];
    graph.nodes = vec![
        node(0, None),
        node(1, None),
        node(2, None),
        node(3, None),
        node(4, Some(0)),
        node(5, Some(0)),
        node(6, Some(0)),
        node(7, Some(0)),
    ];
    graph.edges = vec![
        edge(NodeId(1), NodeId(5)),
        edge(NodeId(2), NodeId(6)),
        edge(NodeId(3), NodeId(7)),
    ];

    // Natural width: container widens so every movable border port clears the title cleanly.
    let mut natural = Options::default();
    natural.group_policy.adaptive_title_clearance = false;
    let solved = layout(&graph, &natural).unwrap();
    let title = label(
        solved.groups[0].title_center.unwrap(),
        graph.groups[0].title.unwrap(),
    );
    assert!(!solved.groups[0].title_struck);
    for (ei, route) in solved.edges.iter().enumerate() {
        assert!(
            route
                .points
                .windows(2)
                .all(|p| !enters(&p[0], &p[1], title)),
            "movable edge {ei} struck title under Natural: {route:?}, title={title:?}"
        );
    }

    // Tight FitWidth: container cannot widen past `max_width`, so `solve_shell` reserves header
    // room instead of panicking or overflowing.
    let mut fitted = natural;
    fitted.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 190.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: false,
        ..crate::FitWidthOptions::new(190.0)
    });
    let compact = layout(&graph, &fitted).unwrap();
    let compact_title = label(
        compact.groups[0].title_center.unwrap(),
        graph.groups[0].title.unwrap(),
    );
    assert!(contains(compact.groups[0].rect, compact_title));
    assert!(!compact.groups[0].title_struck);

    // Part C: An unmovable FixedOffset port aimed dead-center through a TopCenter title
    // cannot yield horizontally and must still report `title_struck == true`.
    let mut pinned_graph = Graph::default();
    let mut centered = group(0, None, size(180.0, 20.0));
    centered.title_position = TitlePosition::TopCenter;
    pinned_graph.groups = vec![centered];
    pinned_graph.nodes = vec![node(0, Some(0))];
    let mut straight_through = edge(GroupId(0), NodeId(0));
    straight_through.source_port = PortSideHint::FixedOffset {
        side: Side::Top,
        offset: 0.0,
    };
    pinned_graph.edges = vec![straight_through];
    let struck = layout(&pinned_graph, &natural).unwrap();
    assert!(
        struck.groups[0].title_struck,
        "fixed-offset center port through TopCenter title must flag title_struck"
    );
}

#[test]
fn group_proxy_order_hint_propagates_descendant_cross_order() {
    // 1. Symmetric connected two-cluster fork (Entry -> S1, Entry -> S2): flipping member
    //    OrderHint cross_key values must flip the side-by-side order of Group 0 and Group 1
    //    via Endpoint::Group proxy hints.
    let make_symmetric = |s1_key: f64, s2_key: f64| {
        let mut graph = Graph::default();
        graph.groups = vec![
            group(0, None, size(64.0, 16.0)),
            group(1, None, size(64.0, 16.0)),
        ];
        graph.nodes = vec![
            node(0, None),    // Entry
            node(1, Some(0)), // S1 member 0
            node(2, Some(0)), // S1 member 1
            node(3, Some(1)), // S2 member 0
            node(4, Some(1)), // S2 member 1
        ];
        for (i, rank, key) in [
            (0, 0, 200.0),
            (1, 1, s1_key),
            (2, 2, s1_key),
            (3, 1, s2_key),
            (4, 2, s2_key),
        ] {
            graph.nodes[i].order_hint = Some(OrderHint {
                rank,
                cross_key: key,
            });
            graph.nodes[i].order_hint_direction = Some(Direction::Down);
        }
        graph.edges = vec![
            edge(NodeId(0), NodeId(1)),
            edge(NodeId(0), NodeId(3)),
            edge(NodeId(1), NodeId(2)),
            edge(NodeId(3), NodeId(4)),
        ];
        graph
    };
    let left_first = layout(&make_symmetric(10.0, 400.0), &Options::default()).unwrap();
    let right_first = layout(&make_symmetric(400.0, 10.0), &Options::default()).unwrap();
    assert!(
        left_first.groups[0].rect.center().x < left_first.groups[1].rect.center().x,
        "expected S1 left of S2: {:?}",
        left_first.groups
    );
    assert!(
        right_first.groups[1].rect.center().x < right_first.groups[0].rect.center().x,
        "expected S2 left of S1 when descendant OrderHints are swapped: {:?}",
        right_first.groups
    );

    // 2. G16 base -> edit scenario: adding A4 inside S1 with OrderHints copied from G16 base
    //    keeps S1 and S2's relative ordering stable across the edit.
    let mut base = Graph::default();
    base.groups = vec![
        group(0, None, size(72.0, 18.0)),
        group(1, None, size(72.0, 18.0)),
    ];
    base.nodes = vec![
        node(0, Some(0)), // A1
        node(1, Some(0)), // A2
        node(2, Some(0)), // A3
        node(3, Some(1)), // B1
        node(4, Some(1)), // B2
    ];
    base.edges = vec![
        edge(NodeId(0), NodeId(1)),
        edge(NodeId(1), NodeId(2)),
        edge(NodeId(3), NodeId(4)),
        edge(NodeId(1), NodeId(3)),
        edge(NodeId(4), NodeId(2)),
    ];
    let mut opts = Options::default();
    opts.capture_node_ranks = true;
    let base_out = layout(&base, &opts).unwrap();

    let mut edit = base.clone();
    edit.nodes.push(node(5, Some(0))); // A4
    edit.edges.push(edge(NodeId(1), NodeId(5)));
    edit.edges.push(edge(NodeId(5), NodeId(4)));
    for i in 0..5 {
        edit.nodes[i].order_hint = Some(OrderHint {
            rank: base_out.node_ranks[i] as i32,
            cross_key: base_out.nodes[i].center().x,
        });
        edit.nodes[i].order_hint_direction = Some(Direction::Down);
    }
    let edit_out = layout(&edit, &opts).unwrap();
    assert_eq!(
        base_out.groups[0].rect.center().y <= base_out.groups[1].rect.center().y,
        edit_out.groups[0].rect.center().y <= edit_out.groups[1].rect.center().y,
        "G16 edit flipped vertical cluster order"
    );
    assert_eq!(
        base_out.groups[0].rect.center().x <= base_out.groups[1].rect.center().x,
        edit_out.groups[0].rect.center().x <= edit_out.groups[1].rect.center().x,
        "G16 edit flipped horizontal cluster order"
    );
}

#[test]
fn p09b_six_cluster_compound_projects_flow_ports_cleanly_with_low_crossings() {
    let mut graph = Graph::default();
    graph.direction = Direction::Down;
    for c in 0..6_u32 {
        let mut g = group(c, None, size(58.0, 18.0));
        g.title_position = TitlePosition::TopCenter;
        graph.groups.push(g);
        for k in 0..6_u32 {
            let mut n = NodeSpec::new(size(88.0, 40.0), c * 6 + k);
            n.parent = Some(GroupId(c));
            graph.nodes.push(n);
        }
        for k in 0..5_u32 {
            let mut e = edge(NodeId(c * 6 + k), NodeId(c * 6 + k + 1));
            e.end_marker = MarkerMetrics {
                length: 8.0,
                width: 8.0,
            };
            graph.edges.push(e);
        }
    }
    let idx = |c: u32, k: u32| NodeId(c * 6 + k);
    let cross_edges = [
        (idx(0, 0), idx(1, 0), true),
        (idx(2, 0), idx(3, 0), true),
        (idx(4, 0), idx(5, 0), true),
        (idx(1, 1), idx(2, 2), true),
        (idx(3, 1), idx(4, 2), true),
        (idx(0, 2), idx(1, 2), true),
        (idx(2, 2), idx(3, 2), true),
        (idx(4, 2), idx(5, 2), true),
        (idx(1, 3), idx(2, 4), true),
        (idx(3, 3), idx(4, 4), true),
        (idx(0, 4), idx(1, 4), true),
        (idx(2, 4), idx(3, 4), true),
        (idx(4, 4), idx(5, 4), true),
        (idx(1, 5), idx(2, 5), true),
        (idx(3, 5), idx(4, 5), true),
        // Feedback edges fb0..fb7
        (idx(5, 2), idx(0, 0), false),
        (idx(4, 3), idx(1, 1), false),
        (idx(3, 4), idx(2, 2), false),
        (idx(2, 5), idx(1, 3), false),
        (idx(1, 2), idx(0, 0), false),
        (idx(5, 3), idx(0, 1), false),
        (idx(4, 4), idx(2, 2), false),
        (idx(3, 5), idx(1, 3), false),
    ];
    for (src, dst, _fwd) in cross_edges {
        let mut e = edge(src, dst);
        e.label = Some(size(34.0, 16.0));
        e.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        graph.edges.push(e);
    }

    let options = Options::default();
    let first = layout(&graph, &options).unwrap();
    let second = layout(&graph, &options).unwrap();
    assert_eq!(first, second, "P09b layout must be strictly deterministic");
    assert!(
        first.stats.routed_crossings <= 25,
        "P09b routed crossings regressed: {}",
        first.stats.routed_crossings
    );
    assert!(
        !first.border_stitches.is_empty(),
        "P09b cross-cluster edges must emit border stitches"
    );
    for stitch in &first.border_stitches {
        let pts = &first.edges[stitch.edge.0 as usize].points;
        let p = pts[stitch.point as usize];
        let rect = first.groups[stitch.group.0 as usize].rect;
        assert!(
            on_border(&p, rect),
            "stitch {:?} off group border {:?}",
            stitch,
            rect
        );
        // Flow-face stitches must meet the group border cleanly along the flow axis.
        if matches!(stitch.side, Side::Top | Side::Bottom) && stitch.point > 0 {
            let prev = pts[stitch.point as usize - 1];
            assert!(
                (prev.x - p.x).abs() <= EPS || (prev.y - p.y).abs() <= EPS,
                "non-axis-aligned segment into border stitch {:?}",
                stitch
            );
        }
    }

    // FitWidth 520 must stay narrower than Natural and keep routed crossings <= 25.
    let mut fitted = options;
    fitted.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 520.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: true,
        ..crate::FitWidthOptions::new(520.0)
    });
    let fit_out = layout(&graph, &fitted).unwrap();
    assert_eq!(fit_out.edges.len(), graph.edges.len());
    assert!(
        fit_out.bounds.width <= 715.0 && fit_out.bounds.width < first.bounds.width,
        "P09b FitWidth 520 width regressed: fit={:.2}, natural={:.2}",
        fit_out.bounds.width,
        first.bounds.width
    );
    assert!(
        fit_out.stats.routed_crossings <= 25,
        "P09b FitWidth 520 routed crossings regressed: {}",
        fit_out.stats.routed_crossings
    );
}

#[test]
fn p09b_measured_fit_width_520_stays_narrow_low_crossing_and_within_budget() {
    let mut graph = Graph::default();
    graph.direction = Direction::Down;
    for c in 0..6_u32 {
        let mut g = group(c, None, size(48.0, 21.0));
        g.padding = Insets {
            top: 26.0,
            right: 8.0,
            bottom: 8.0,
            left: 8.0,
        };
        g.title_position = TitlePosition::TopAuto;
        graph.groups.push(g);
        for k in 0..6_u32 {
            let mut n = NodeSpec::new(size(152.0, 45.0), c * 6 + k);
            n.parent = Some(GroupId(c));
            graph.nodes.push(n);
        }
        for k in 0..5_u32 {
            let mut e = edge(NodeId(c * 6 + k), NodeId(c * 6 + k + 1));
            e.end_marker = MarkerMetrics {
                length: 8.0,
                width: 8.0,
            };
            graph.edges.push(e);
        }
    }
    let idx = |c: u32, k: u32| NodeId(c * 6 + k);
    let forward_edges = [
        (idx(0, 0), idx(1, 0)),
        (idx(2, 0), idx(3, 0)),
        (idx(4, 0), idx(5, 0)),
        (idx(1, 1), idx(2, 2)),
        (idx(3, 1), idx(4, 2)),
        (idx(0, 2), idx(1, 2)),
        (idx(2, 2), idx(3, 2)),
        (idx(4, 2), idx(5, 2)),
        (idx(1, 3), idx(2, 4)),
        (idx(3, 3), idx(4, 4)),
        (idx(0, 4), idx(1, 4)),
        (idx(2, 4), idx(3, 4)),
        (idx(4, 4), idx(5, 4)),
        (idx(1, 5), idx(2, 5)),
        (idx(3, 5), idx(4, 5)),
    ];
    for (src, dst) in forward_edges {
        let mut e = edge(src, dst);
        e.label = Some(size(31.22, 21.0));
        e.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        graph.edges.push(e);
    }
    // Feedback edges fb0..fb7
    let feedback_edges = [
        (idx(5, 2), idx(0, 0)),
        (idx(4, 3), idx(1, 1)),
        (idx(3, 4), idx(2, 2)),
        (idx(2, 5), idx(1, 3)),
        (idx(1, 2), idx(0, 0)),
        (idx(5, 3), idx(0, 1)),
        (idx(4, 4), idx(2, 2)),
        (idx(3, 5), idx(1, 3)),
    ];
    for (src, dst) in feedback_edges {
        let mut e = edge(src, dst);
        e.label = Some(size(21.0, 21.0));
        e.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        graph.edges.push(e);
    }

    struct CappedMeter {
        used: u64,
        limit: u64,
    }
    impl WorkControl for CappedMeter {
        fn check(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
        fn charge(&mut self, units: u64) -> Result<(), WorkError> {
            self.used = self.used.saturating_add(units);
            if self.used > self.limit {
                Err(WorkError::Interrupted)
            } else {
                Ok(())
            }
        }
    }

    let mut natural_opts = Options::default();
    natural_opts.spacing.node = 50.0;
    natural_opts.spacing.rank = 50.0;
    let natural = layout(&graph, &natural_opts).unwrap();

    let mut fitted = natural_opts;
    fitted.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
        max_width: 520.0,
        allow_turn: false,
        turn_breakpoint: 0.0,
        fold_wide_ranks: true,
        ..crate::FitWidthOptions::new(520.0)
    });
    let mut full_meter = CappedMeter {
        used: 0,
        limit: 115_000,
    };
    let fit_out = layout_with_control(
        &graph,
        &fitted,
        &mut LayoutScratch::default(),
        &mut full_meter,
    )
    .expect("measured P09b FitWidth 520 must stay inside 115k work units");
    let mut geom_meter = CappedMeter {
        used: 0,
        limit: 115_000,
    };
    let fit_geom = layout_geometry_with_control(
        &graph,
        &fitted,
        &mut LayoutScratch::default(),
        &mut geom_meter,
    )
    .expect("measured P09b FitWidth 520 geometry must stay inside 115k work units");

    assert_eq!(fit_out.edges.len(), graph.edges.len());
    assert!(
        (fit_out.bounds.width - fit_geom.bounds.width).abs() < 1e-6,
        "full and geometry FitWidth 520 bounds must match"
    );
    assert!(
        fit_out.bounds.width <= 715.0 && fit_out.bounds.width < natural.bounds.width,
        "measured P09b FitWidth 520 width regressed: fit={:.2}, natural={:.2}",
        fit_out.bounds.width,
        natural.bounds.width
    );
    assert!(
        fit_out.stats.routed_crossings <= 25,
        "measured P09b FitWidth 520 routed crossings regressed: {}",
        fit_out.stats.routed_crossings
    );
    assert!(
        full_meter.used <= 115_000 && geom_meter.used <= 115_000,
        "measured P09b FitWidth 520 work regressed: full={}, geom={}",
        full_meter.used,
        geom_meter.used
    );
}

#[test]
fn s104_four_deep_nested_clusters_with_group_endpoints_avoid_top_rank_crossings() {
    let mut graph = Graph::default();
    graph.direction = Direction::Down;
    let make_group = |seq: u32, parent: Option<u32>, title_w: f64| {
        let mut g = GroupSpec::new(seq);
        g.parent = parent.map(GroupId);
        g.padding = Insets {
            top: 33.0,
            right: 8.0,
            bottom: 8.0,
            left: 8.0,
        };
        g.title = Some(size(title_w, 21.0));
        g.title_position = TitlePosition::TopCenter;
        g
    };
    // 0: L1, 1: L2, 2: L3, 3: L4
    graph.groups = vec![
        make_group(0, None, 220.0),
        make_group(1, Some(0), 200.0),
        make_group(2, Some(1), 190.0),
        make_group(3, Some(2), 185.0),
    ];
    let make_node = |seq: u32, parent: Option<u32>, w: f64, h: f64| {
        let mut n = NodeSpec::new(size(w, h), seq);
        n.parent = parent.map(GroupId);
        n
    };
    // Match parser seq order from S104_flow_cluster_4deep_parent_child.mmd:
    // 0: Ext1 (Client A), 1: L4N1 (Engine), 2: Ext2 (Client B),
    // 3: L3N1 (Router), 4: Ext3 (Client C), 5: L4N2 (Ledger), 6: Sink (Analytics)
    graph.nodes = vec![
        make_node(0, None, 110.0, 45.0),
        make_node(1, Some(3), 100.0, 45.0),
        make_node(2, None, 110.0, 45.0),
        make_node(3, Some(2), 100.0, 45.0),
        make_node(4, None, 110.0, 45.0),
        make_node(5, Some(3), 100.0, 60.0),
        make_node(6, None, 115.0, 45.0),
    ];
    let add = |src: Endpoint, dst: Endpoint, lbl: Option<f64>| {
        let mut e = edge(src, dst);
        e.label = lbl.map(|w| size(w, 21.0));
        e.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        e
    };
    graph.edges = vec![
        add(NodeId(0).into(), NodeId(1).into(), None), // Ext1 -> L4N1
        add(NodeId(2).into(), NodeId(3).into(), None), // Ext2 -> L3N1
        add(NodeId(4).into(), GroupId(1).into(), None), // Ext3 -> L2
        add(NodeId(3).into(), NodeId(1).into(), None), // L3N1 -> L4N1
        add(NodeId(1).into(), NodeId(5).into(), None), // L4N1 -> L4N2
        add(NodeId(5).into(), GroupId(1).into(), Some(68.0)), // L4N2 -->|escalate| L2
        add(GroupId(0).into(), NodeId(1).into(), Some(52.0)), // L1 -->|policy| L4N1
        add(GroupId(2).into(), NodeId(6).into(), Some(56.0)), // L3 -->|events| Sink
        add(GroupId(3).into(), NodeId(6).into(), Some(50.0)), // L4 -->|alerts| Sink
    ];
    let mut options = Options::default();
    options.spacing.node = 50.0;
    options.spacing.rank = 50.0;
    for (label_name, title_pos, adapt_center, routing, fit_w, max_crossings) in [
        (
            "TopAuto/Curved/Nat",
            TitlePosition::TopAuto,
            false,
            crate::RoutingStyle::Curved,
            None,
            1,
        ),
        (
            "TopAuto/Curved/Fit640",
            TitlePosition::TopAuto,
            false,
            crate::RoutingStyle::Curved,
            Some(640.0),
            1,
        ),
        (
            "TopAuto/Ortho/Nat",
            TitlePosition::TopAuto,
            false,
            crate::RoutingStyle::Orthogonal,
            None,
            1,
        ),
        (
            "TopLeft/Curved/Nat",
            TitlePosition::TopLeft,
            false,
            crate::RoutingStyle::Curved,
            None,
            1,
        ),
        (
            "TopRight/Curved/Nat",
            TitlePosition::TopRight,
            false,
            crate::RoutingStyle::Curved,
            None,
            1,
        ),
        (
            "TopCenter/Curved/Nat",
            TitlePosition::TopCenter,
            false,
            crate::RoutingStyle::Curved,
            None,
            0,
        ),
        (
            "TopCenter+adapt/Curved/Nat",
            TitlePosition::TopCenter,
            true,
            crate::RoutingStyle::Curved,
            None,
            1,
        ),
    ] {
        for g in &mut graph.groups {
            g.title_position = title_pos;
        }
        options.group_policy.adaptive_centered_titles = adapt_center;
        options.routing = routing;
        options.width_policy = match fit_w {
            Some(max_width) => WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width,
                allow_turn: false,
                turn_breakpoint: 0.0,
                fold_wide_ranks: true,
                ..crate::FitWidthOptions::new(max_width)
            }),
            None => WidthPolicy::Natural,
        };
        let out = layout(&graph, &options).unwrap();
        assert!(
            out.stats.routed_crossings <= max_crossings,
            "S104 [{label_name}] crossings regressed: got {}, max {max_crossings}",
            out.stats.routed_crossings,
        );
        // The three top-rank clients (edges 0, 1, 2) entering L1's Top border must
        // arrive in the exact same left-to-right order as their source nodes (zero
        // top-rank inversions).
        let mut pairs = Vec::new();
        for (edge_idx, node_idx) in [(0_usize, 0_usize), (1, 2), (2, 4)] {
            let stitch = out
                .border_stitches
                .iter()
                .find(|s| {
                    s.edge.0 as usize == edge_idx && s.group == GroupId(0) && s.side == Side::Top
                })
                .expect("top client edge must stitch L1 top border");
            let stitch_x = out.edges[edge_idx].points[stitch.point as usize].x;
            pairs.push((out.nodes[node_idx].center().x, stitch_x));
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(
            pairs.windows(2).all(|w| w[0].1 <= w[1].1 + EPS),
            "S104 [{label_name}] top-rank entries inverted on L1 Top border: {pairs:?}"
        );
    }
}

#[test]
fn port_turn_hints_keeps_stitched_face_when_own_group_endpoint_present() {
    // Group 0 (Down) has two parallel leaves (1, 2) exiting Bottom to Group 1 (Right,
    // pinned order 3 left of 4), PLUS an own-member edge ending directly on Group(0)
    // itself (which creates a border on Group 0's Bottom face with NO BorderStitch).
    // The own-group border must not abort turn-hint emission for the stitched member borders.
    let mut graph = Graph::default();
    graph.direction = Direction::Down;
    let mut g0 = group(0, None, size(60.0, 18.0));
    g0.direction = Some(Direction::Down);
    let mut g1 = group(1, None, size(60.0, 18.0));
    g1.direction = Some(Direction::Right);
    graph.groups.push(g0);
    graph.groups.push(g1);

    // Group 0: root 0 -> parallel leaves 1, 2, and 5 (5 terminates on Group 0's Bottom face).
    graph.nodes.push(node(0, Some(0)));
    graph.nodes.push(node(1, Some(0)));
    graph.nodes.push(node(2, Some(0)));
    // Group 1 (Right): 3 -> 4 (pinned 3 left of 4).
    graph.nodes.push(node(3, Some(1)));
    graph.nodes.push(node(4, Some(1)));
    // Own-member leaf inside Group 0 targeting Group(0) itself:
    graph.nodes.push(node(5, Some(0)));

    graph.edges.push(edge(NodeId(0), NodeId(1)));
    graph.edges.push(edge(NodeId(0), NodeId(2)));
    graph.edges.push(edge(NodeId(0), NodeId(5)));
    graph.edges.push(edge(NodeId(3), NodeId(4)));
    // Crossed default seq handoffs: leaf 1 -> right target 4, leaf 2 -> left target 3.
    graph.edges.push(edge(NodeId(1), NodeId(4)));
    graph.edges.push(edge(NodeId(2), NodeId(3)));
    // Own-member edge ending on Group(0) itself (shares Group 0's Bottom face without a stitch):
    graph
        .edges
        .push(edge(Endpoint::Node(NodeId(5)), Endpoint::Group(GroupId(0))));

    let out = layout(&graph, &Options::default()).unwrap();
    assert!(
        !out.border_stitches.iter().any(|s| s.edge.0 == 6),
        "own-member edge 6 must not emit a BorderStitch on its owner"
    );
    assert_eq!(
        out.stats.routed_crossings, 0,
        "own-group endpoint border must not prevent uncrossing stitched borders on the same face"
    );
}

#[test]
fn port_turn_hints_uncrosses_opposite_direction_facing_groups() {
    // Group 0 flows Down and Group 1 flows Up, stacked vertically with Group 0 above Group 1
    // (or vice versa via flow), so both facing borders are logical `end` faces.
    // The Low/High face-split fallback in port_turn_hints must still uncross their parallel
    // cross-group handoffs cleanly.
    let mut graph = Graph::default();
    graph.direction = Direction::Down;
    let mut g0 = group(0, None, size(60.0, 18.0));
    g0.direction = Some(Direction::Down);
    let mut g1 = group(1, None, size(60.0, 18.0));
    g1.direction = Some(Direction::Up);
    graph.groups.push(g0);
    graph.groups.push(g1);

    // Group 0 (Down): two parallel leaves 0 and 1 fed by root 4, exiting Bottom (end face).
    // Group 1 (Up): two parallel nodes 2 and 3 feeding sink 5, entering Top (end face of Up!).
    for id in [0_u32, 1, 4] {
        graph.nodes.push(node(id, Some(0)));
    }
    for id in [2_u32, 3, 5] {
        graph.nodes.push(node(id, Some(1)));
    }
    // Note node indices in graph.nodes: 0->id0, 1->id1, 2->id4, 3->id2, 4->id3, 5->id5
    graph.edges.push(edge(NodeId(2), NodeId(0)));
    graph.edges.push(edge(NodeId(2), NodeId(1)));
    graph.edges.push(edge(NodeId(5), NodeId(3)));
    graph.edges.push(edge(NodeId(5), NodeId(4)));
    // Cross-group edges from g0's bottom (end) to g1's top (end):
    graph.edges.push(edge(NodeId(0), NodeId(4)));
    graph.edges.push(edge(NodeId(1), NodeId(3)));

    let mut options = Options::default();
    options.group_policy.inherit_crossed_direction = false;
    let out = layout(&graph, &options).unwrap();
    assert_eq!(out.groups[0].effective_direction, Direction::Down);
    assert_eq!(out.groups[1].effective_direction, Direction::Up);
    assert_eq!(
        out.stats.routed_crossings, 0,
        "opposite-direction facing groups (both facing faces are logical `end`) should uncross"
    );
}

#[test]
fn nested_mixed_direction_clusters_keep_parallel_handoffs_uncrossed() {
    use crate::MarkerMetrics;

    let mut graph = Graph::default();
    graph.direction = Direction::Down;
    let mut group = |seq: u32, parent: Option<u32>, dir: Direction| {
        let mut g = GroupSpec::new(seq);
        g.parent = parent.map(GroupId);
        g.direction = Some(dir);
        g.padding = Insets {
            top: 24.0,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        };
        g.title = Some(size(64.0, 16.0));
        graph.groups.push(g);
    };
    // 0: RegionA (LR), 1: AZ1 (TB), 2: AZ2 (TB), 3: RegionB (LR), 4: AZ3 (TB), 5: AZ4 (TB)
    group(0, None, Direction::Right);
    group(1, Some(0), Direction::Down);
    group(2, Some(0), Direction::Down);
    group(3, None, Direction::Right);
    group(4, Some(3), Direction::Down);
    group(5, Some(3), Direction::Down);

    for (az_idx, group_id) in [1_u32, 2, 4, 5].into_iter().enumerate() {
        for k in 0..3_u32 {
            let mut n = node(az_idx as u32 * 3 + k, Some(group_id));
            n.size = size(100.0, 36.0);
            graph.nodes.push(n);
        }
        let base = az_idx as u32 * 3;
        for (a, b) in [(base, base + 1), (base + 1, base + 2)] {
            let mut e = edge(NodeId(a), NodeId(b));
            e.end_marker = MarkerMetrics {
                length: 8.0,
                width: 8.0,
            };
            graph.edges.push(e);
        }
    }
    for (a, b, labeled) in [
        (1, 4, false),
        (2, 5, false),
        (7, 10, false),
        (8, 11, false),
        (4, 7, true),
        (5, 8, true),
        (10, 1, true),
    ] {
        let mut e = edge(NodeId(a), NodeId(b));
        if labeled {
            e.label = Some(size(56.0, 16.0));
        }
        e.end_marker = MarkerMetrics {
            length: 8.0,
            width: 8.0,
        };
        graph.edges.push(e);
    }

    let out = layout(&graph, &Options::default()).unwrap();
    assert_eq!(
        out.stats.routed_crossings, 0,
        "nested parallel cluster handoffs should not cross"
    );
}
