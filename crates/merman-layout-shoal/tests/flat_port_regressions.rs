use merman_layout_shoal::{
    Direction, EdgeSpec, Graph, LayoutScratch, MarkerMetrics, NodeId, NodeSpec, NoopWorkControl,
    Options, PORT_INK_GAP, PortSideHint, RoutePoint, RoutingStyle, ShapeContourHint, Side, Size,
    layout, layout_geometry_arena_with_control,
};
#[cfg(feature = "compound")]
use merman_layout_shoal::{GroupId, GroupSpec};

fn node(width: f64, height: f64, seq: u32) -> NodeSpec {
    NodeSpec::new(Size { width, height }, seq)
}

fn edge(from: u32, to: u32) -> EdgeSpec {
    EdgeSpec::new(NodeId(from).into(), NodeId(to).into())
}

fn at_x(points: &[RoutePoint], x: f64) -> f64 {
    points
        .array_windows()
        .find_map(|&[a, b]| {
            if a.x.min(b.x) <= x && x <= a.x.max(b.x) && a.x != b.x {
                Some(a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x)))
            } else {
                None
            }
        })
        .expect("the route traverses the rank gap")
}

#[test]
fn measured_flowchart_arena_keeps_the_caption_and_marker_clear_of_node_boxes() {
    let mut decision = node(96.0, 52.0, 0);
    decision.contour = ShapeContourHint::Diamond;
    let mut wire = edge(0, 1);
    let caption = Size {
        width: 48.0,
        height: 18.0,
    };
    wire.label = Some(caption);
    wire.end_marker = MarkerMetrics {
        length: 10.0,
        width: 8.0,
    };
    let mut graph = Graph::default();
    graph.direction = Direction::Right;
    graph.nodes = vec![decision, node(80.0, 40.0, 1)];
    graph.edges = vec![wire];

    let mut scratch = LayoutScratch::default();
    for routing in [RoutingStyle::Polyline, RoutingStyle::Orthogonal] {
        let mut options = Options::default();
        options.routing = routing;
        let output = layout_geometry_arena_with_control(
            &graph,
            &options,
            &mut scratch,
            &mut NoopWorkControl,
        )
        .unwrap();
        let [source, target] = output.geometry.nodes.as_slice() else {
            panic!("expected two measured nodes");
        };
        let [route] = output.geometry.edges.as_slice() else {
            panic!("expected one measured edge");
        };
        let knots = output.routes.get(route.points.clone()).unwrap();
        let [first, .., last] = knots else {
            panic!("expected source and target contacts");
        };
        assert_eq!(output.geometry.direction, Direction::Right);
        assert_eq!(route.ports, (Side::Right, Side::Left));
        assert_eq!(first.x, source.x + source.width);
        assert_eq!(last.x, target.x);
        let label_center = route.label_center.expect("measured edge caption");
        assert!(label_center.x - caption.width * 0.5 >= first.x);
        assert!(label_center.x + caption.width * 0.5 <= last.x - wire.end_marker.length);
    }
}

#[test]
fn ten_parallel_edges_keep_ink_clearance_after_leaving_a_tight_diamond() {
    let mut hub = node(150.02, 93.7625, 0);
    hub.contour = ShapeContourHint::Diamond;
    hub.port_span = Some(hub.size.height * 0.54);
    let mut target = node(152.0, 88.0, 1);
    target.contour = ShapeContourHint::Rounded { rx: 6.0, ry: 6.0 };
    // The tight variant can fit the sum of the mixed gaps, but cannot fit nine thick gaps.
    for span in [76.0, 66.0] {
        target.port_span = Some(span);
        for shaft_width_field in [true, false] {
            let mut graph = Graph::default();
            graph.direction = Direction::Right;
            graph.nodes.extend([hub, target]);
            let widths = [3.5, 3.5, 3.5, 3.5, 3.5, 3.5, 3.5, 3.5, 1.5, 1.5];
            for (i, width) in widths.into_iter().enumerate() {
                let mut wire = if (6..8).contains(&i) {
                    edge(1, 0)
                } else {
                    edge(0, 1)
                };
                if i < 8 {
                    wire.label = Some(Size {
                        width: 15.54,
                        height: 21.0,
                    });
                }
                if shaft_width_field {
                    wire.shaft_width = width;
                } else {
                    // The Native Flowchart adapter also represents unmarked shaft ink this way.
                    wire.start_marker.width = width;
                    wire.end_marker.width = width;
                }
                graph.edges.push(wire);
            }
            let drawing = layout(&graph, &Options::default()).unwrap();
            assert_eq!(drawing.edges.len(), 10);
            assert_eq!(drawing.stats.reversed_edges, 2);
            let hub = drawing.nodes[0];
            let target = drawing.nodes[1];
            for (index, wire) in drawing.edges.iter().enumerate() {
                let first = wire.points.first().unwrap();
                let last = wire.points.last().unwrap();
                let [hub_contact, target_contact] = if (6..8).contains(&index) {
                    [last, first]
                } else {
                    [first, last]
                };
                assert!((hub_contact.y - hub.center().y).abs() <= hub.height * 0.54 * 0.5 + 1e-6);
                assert!((target_contact.y - target.center().y).abs() <= span * 0.5 + 1e-6);
            }
            for x in [hub.x + hub.width + 10.0, target.x - 10.0] {
                let mut tracks: Vec<_> = drawing
                    .edges
                    .iter()
                    .zip(widths)
                    .map(|(wire, width)| (at_x(&wire.points, x), width))
                    .collect();
                tracks.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                for &[(a, wa), (b, wb)] in tracks.array_windows() {
                    let minimum = (wa + wb) * 0.5 + PORT_INK_GAP;
                    assert!(
                        b - a + 1e-6 >= minimum,
                        "x={x}, available span={span}, shaft_width field={shaft_width_field}: {a} -> {b}, need {minimum}"
                    );
                }
            }
        }
    }
}

#[test]
fn unmarked_parallel_fans_use_explicit_rectangular_contacts_instead_of_widening_them() {
    let mut source = node(120.0, 88.0, 0);
    source.port_span = Some(10.0);
    let mut target = node(120.0, 88.0, 1);
    target.port_span = Some(10.0);
    let mut graph = Graph::default();
    graph.direction = Direction::Right;
    graph.nodes = vec![source, target];
    for _ in 0..3 {
        let mut wire = edge(0, 1);
        wire.shaft_width = 6.0;
        graph.edges.push(wire);
    }
    let drawing = layout(&graph, &Options::default()).unwrap();
    let [source, target] = [drawing.nodes[0], drawing.nodes[1]];
    for wire in &drawing.edges {
        assert!((wire.points.first().unwrap().y - source.center().y).abs() <= 5.0 + 1e-6);
        assert!((wire.points.last().unwrap().y - target.center().y).abs() <= 5.0 + 1e-6);
    }
    let mut tracks: Vec<_> = drawing
        .edges
        .iter()
        .map(|wire| at_x(&wire.points, source.x + source.width + 10.0))
        .collect();
    tracks.sort_unstable_by(f64::total_cmp);
    for [first, next] in tracks.array_windows() {
        assert!(next - first + 1e-6 >= 6.0 + PORT_INK_GAP);
    }
}

#[cfg(feature = "compound")]
#[test]
fn zero_padding_concurrent_state_loop_keeps_ten_pixels_between_its_arms() {
    let mut graph = Graph::default();
    graph.groups.push(GroupSpec::new(0));
    for seq in 1..=3 {
        let mut region = GroupSpec::new(seq);
        region.parent = Some(GroupId(0));
        graph.groups.push(region);
    }
    let mut start = node(14.0, 14.0, 0);
    start.parent = Some(GroupId(3));
    let mut syncing = node(136.0, 37.0, 1);
    syncing.parent = start.parent;
    syncing.contour = ShapeContourHint::Rounded { rx: 12.0, ry: 12.0 };
    syncing.port_span = Some(112.0);
    syncing.perpendicular_port_span = Some(13.0);
    graph.nodes.extend([start, syncing]);
    for region in 1..=2 {
        let mut sibling = node(136.0, 37.0, region + 1);
        sibling.parent = Some(GroupId(region));
        graph.nodes.push(sibling);
    }
    let mut tick = edge(1, 1);
    tick.end_marker = MarkerMetrics {
        length: 10.0,
        width: 14.0,
    };
    tick.label = Some(Size {
        width: 26.0,
        height: 21.0,
    });
    graph.edges.extend([edge(0, 1), tick]);

    let drawing = layout(&graph, &Options::default()).unwrap();
    let route = &drawing.edges[1];
    let [first, outgoing, .., incoming, last] = route.points.as_slice() else {
        panic!("expected distinct loop arms: {route:?}");
    };
    assert_eq!(route.ports, (Side::Right, Side::Right));
    assert_eq!(first.y, outgoing.y);
    assert_eq!(last.y, incoming.y);
    assert!((incoming.y - outgoing.y).abs() + 1e-6 >= 10.0, "{route:?}");
    assert!(route.label_center.is_some());
}

#[test]
fn fixed_self_loop_contacts_keep_their_measured_runways_after_redraw() {
    let mut graph = Graph::default();
    graph.nodes.push(node(80.0, 112.0, 0));
    let mut wire = edge(0, 0);
    wire.start_marker = MarkerMetrics {
        length: 3.0,
        width: 4.0,
    };
    wire.end_marker = MarkerMetrics {
        length: 10.0,
        width: 6.0,
    };
    wire.set_marker_runways([64.0, 80.0]);
    for (source, target) in [(0.0, 0.0), (-12.0, 12.0)] {
        [wire.source_port, wire.target_port] =
            [source, target].map(|offset| PortSideHint::FixedOffset {
                side: Side::Right,
                offset,
            });
        graph.edges.clear();
        graph.edges.push(wire);
        let drawing = layout(&graph, &Options::default()).unwrap();
        let route = &drawing.edges[0];
        let [first, outgoing, .., incoming, last] = route.points.as_slice() else {
            panic!("expected a marked loop: {route:?}");
        };
        assert_eq!(first.y, outgoing.y);
        assert_eq!(last.y, incoming.y);
        assert!(outgoing.x - first.x >= 64.0, "{route:?}");
        assert!(incoming.x - last.x >= 80.0, "{route:?}");
    }
}

#[test]
fn self_loop_on_different_faces_keeps_both_measured_runways() {
    let mut graph = Graph::default();
    graph.nodes.push(node(80.0, 112.0, 0));
    let mut wire = edge(0, 0);
    wire.source_port = PortSideHint::Side(Side::Right);
    wire.target_port = PortSideHint::Side(Side::Top);
    wire.start_marker = MarkerMetrics {
        length: 3.0,
        width: 4.0,
    };
    wire.end_marker = MarkerMetrics {
        length: 10.0,
        width: 6.0,
    };
    wire.set_marker_runways([64.0, 80.0]);
    graph.edges.push(wire);

    let drawing = layout(&graph, &Options::default()).unwrap();
    let route = &drawing.edges[0];
    let [first, outgoing, .., incoming, last] = route.points.as_slice() else {
        panic!("expected a cross-face loop: {route:?}");
    };
    assert_eq!(route.ports, (Side::Right, Side::Top));
    assert_eq!(first.y, outgoing.y);
    assert_eq!(last.x, incoming.x);
    assert!(outgoing.x - first.x >= 64.0, "{route:?}");
    assert!(last.y - incoming.y >= 80.0, "{route:?}");
}

#[test]
fn an_unmarked_self_loop_bank_reserves_its_shaft_width() {
    let mut graph = Graph::default();
    graph.nodes.push(node(80.0, 20.0, 0));
    let mut wire = edge(0, 0);
    wire.shaft_width = 12.0;
    wire.source_port = PortSideHint::Side(Side::Right);
    wire.target_port = wire.source_port;
    graph.edges.extend([wire; 2]);
    let drawing = layout(&graph, &Options::default()).unwrap();
    let mut contacts: Vec<_> = drawing
        .edges
        .iter()
        .flat_map(|wire| [wire.points[0].y, wire.points.last().unwrap().y])
        .collect();
    contacts.sort_unstable_by(f64::total_cmp);
    assert!(
        contacts.array_windows().all(|[a, b]| b - a + 1e-6 >= 12.0),
        "{contacts:?}"
    );
}
