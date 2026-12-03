use super::*;
use crate::{EdgeSpec, NoopWorkControl, RoutingStyle};

fn centered_loop(owner: Endpoint, side: Side) -> EdgeSpec {
    let mut edge = EdgeSpec::new(owner, owner);
    edge.source_port = PortSideHint::FixedOffset { side, offset: 0.0 };
    edge.target_port = edge.source_port;
    edge
}

pub(super) fn grid_node(seq: u32, width: f64, height: f64) -> NodeSpec {
    NodeSpec::new(Size { width, height }, seq)
}

#[test]
fn fixed_loop_cannot_pass_through_a_neighbor_on_its_terminal_lead() {
    let mut edge = centered_loop(NodeId(0).into(), Side::Right);
    edge.start_marker = MarkerMetrics {
        length: 10.0,
        width: 8.0,
    };
    edge.set_marker_runways([104.0, 0.0]);
    let graph = Graph {
        nodes: vec![grid_node(0, 60.0, 40.0), grid_node(1, 20.0, 40.0)],
        edges: vec![edge],
        ..Default::default()
    };
    let row = Alignment {
        first: NodeId(0),
        next: NodeId(1),
        axis: Axis::Horizontal,
    };
    let mut options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Options::default()
    };
    options.spacing.node = 48.0;
    assert!(matches!(
        layout(
            &graph,
            GridOptions {
                alignments: &[row],
                ..Default::default()
            },
            &options,
            &mut NoopWorkControl
        )
        .map(|result| result.geometry),
        Err(LayoutError::Unroutable(_))
    ));
}

#[test]
fn single_fixed_loop_has_the_search_inset_reserved_before_routing() {
    let mut node = grid_node(0, 60.0, 40.0);
    node.parent = Some(GroupId(0));
    let graph = Graph {
        nodes: vec![node],
        groups: vec![GroupSpec::new(0)],
        edges: vec![centered_loop(NodeId(0).into(), Side::Right)],
        ..Default::default()
    };
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Options::default()
    };
    let metrics = Metrics::new(&options);
    for drawing in [
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry)
        .unwrap(),
        crate::card_grid::tests::geometry(
            &graph,
            &options,
            Default::default(),
            &mut NoopWorkControl,
        )
        .unwrap(),
    ] {
        let group_right = drawing.groups[0].rect.x + drawing.groups[0].rect.width;
        let node_right = drawing.nodes[0].x + drawing.nodes[0].width;
        let loop_right = drawing.edges[0]
            .points
            .iter()
            .map(|at| at.x)
            .fold(0.0, f64::max);
        assert!(group_right - node_right >= 2.0 * metrics.separation + metrics.loop_inset());
        assert!(group_right - loop_right >= metrics.loop_inset());
    }
}

#[test]
fn group_self_loop_occurrences_take_distinct_outward_tiers() {
    let mut group = GroupSpec::new(0);
    group.min_size = Size {
        width: 80.0,
        height: 80.0,
    };
    let graph = Graph {
        groups: vec![group],
        edges: vec![centered_loop(GroupId(0).into(), Side::Right); 2],
        ..Default::default()
    };
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Options::default()
    };
    for drawing in [
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry)
        .unwrap(),
        crate::card_grid::tests::geometry(
            &graph,
            &options,
            Default::default(),
            &mut NoopWorkControl,
        )
        .unwrap(),
    ] {
        let bounds = drawing.groups[0].rect;
        let anchor = point([bounds.x + bounds.width, bounds.center().y]);
        let depth = |edge: &EdgeGeometry| {
            assert_eq!(position(edge.points[0]), anchor);
            assert_eq!(position(*edge.points.last().unwrap()), anchor);
            edge.points
                .iter()
                .map(|point| point.x - anchor.x)
                .fold(0.0, f64::max)
        };
        assert!(depth(&drawing.edges[1]) > depth(&drawing.edges[0]));
    }
}

#[test]
fn native_group_ports_use_the_resolved_shaft_and_marker_width() {
    let mut group = GroupSpec::new(0);
    group.min_size = Size {
        width: 160.0,
        height: 160.0,
    };
    let mut loop_edge = EdgeSpec::new(GroupId(0).into(), GroupId(0).into());
    loop_edge.source_port = PortSideHint::Side(Side::Right);
    loop_edge.target_port = loop_edge.source_port;
    loop_edge.start_marker = MarkerMetrics {
        length: 8.0,
        width: 40.0,
    };
    loop_edge.shaft_width = 48.0;
    let graph = Graph {
        groups: vec![group],
        edges: vec![loop_edge],
        ..Default::default()
    };
    let drawing = crate::card_grid::tests::geometry(
        &graph,
        &Options::default(),
        Default::default(),
        &mut NoopWorkControl,
    )
    .unwrap();
    let points = &drawing.edges[0].points;
    assert!((points[0].y - points.last().unwrap().y).abs() >= 48.0);
}

#[test]
fn grid_terminal_leads_keep_the_derived_runway_without_a_measured_override() {
    let mut edge = centered_loop(NodeId(0).into(), Side::Right);
    edge.start_marker = MarkerMetrics {
        length: 40.0,
        width: 14.0,
    };
    edge.set_marker_runways([6.0, 0.0]);
    let graph = Graph {
        nodes: vec![grid_node(0, 60.0, 40.0)],
        edges: vec![edge],
        ..Default::default()
    };
    let options = Options {
        routing: RoutingStyle::Orthogonal,
        ..Options::default()
    };
    for drawing in [
        layout(
            &graph,
            GridOptions::default(),
            &options,
            &mut NoopWorkControl,
        )
        .map(|result| result.geometry)
        .unwrap(),
        crate::card_grid::tests::geometry(
            &graph,
            &options,
            Default::default(),
            &mut NoopWorkControl,
        )
        .unwrap(),
    ] {
        let points = &drawing.edges[0].points;
        assert_eq!(points[1].x - points[0].x, 80.0);
        assert_eq!(points[1].y, points[0].y);
    }
}

#[test]
fn canonical_card_retry_keeps_the_original_border_port_owner() {
    let mut graph = Graph {
        nodes: (0..4)
            .map(|seq| {
                NodeSpec::new(
                    Size {
                        width: 20.0,
                        height: 20.0,
                    },
                    seq,
                )
            })
            .collect(),
        groups: vec![GroupSpec::new(0)],
        edges: (0..2)
            .map(|source| crate::EdgeSpec::new(NodeId(source).into(), NodeId(source + 2).into()))
            .collect(),
        ..Default::default()
    };
    graph.nodes[0].parent = Some(GroupId(0));
    graph.nodes[1].parent = Some(GroupId(0));
    let mut options = Options {
        routing: crate::RoutingStyle::Orthogonal,
        ..Default::default()
    };
    options.caps.max_border_ports = 1;
    let mut control = NoopWorkControl;
    let mut work = Work::new(&mut control);
    let mut hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
    let mut metrics = Metrics::new(&options);
    let projections = hierarchy.edges(&graph, &mut metrics, &mut work).unwrap();
    let borders = BorderPlan::new(&hierarchy, &projections, &options, &mut work).unwrap();
    let edges = [0, 1].map(|i| (projections[i], [Side::Right, Side::Left]));
    let mut route = |order: &[usize]| {
        let mut drawing = LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: [(60.0, 60.0), (60.0, 125.0), (250.0, 60.0), (250.0, 125.0)]
                    .map(|(x, y)| Rect {
                        x,
                        y,
                        width: 20.0,
                        height: 20.0,
                    })
                    .to_vec(),
                groups: vec![crate::GroupGeometry {
                    effective_padding: Default::default(),
                    parent: None,
                    rect: Rect {
                        x: 20.0,
                        y: 20.0,
                        width: 160.0,
                        height: 160.0,
                    },
                    title_center: None,
                    title_struck: false,
                    effective_direction: graph.direction,
                }],
                bounds: Size {
                    width: 400.0,
                    height: 240.0,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        draw(
            &graph,
            &hierarchy,
            &edges,
            &borders,
            metrics,
            &options,
            &mut drawing,
            Gutters::CardGrid {
                tracks: &[[Vec::new(), Vec::new()], [Vec::new(), Vec::new()]],
                profile: CardGridGeometryProfile::Native,
                edge_order: order,
                congested: &mut None,
            },
            &mut work,
        )
        .unwrap();
        drawing
    };
    let natural = route(&[]);
    let retried = route(&[1, 0]);
    assert_eq!(
        retried.truncated_routes,
        [TruncatedRoute {
            edge: EdgeId(1),
            source: GroupId(0).into(),
            target: NodeId(3).into(),
        }]
    );
    assert_eq!(retried.truncated_routes, natural.truncated_routes);
    assert_eq!(retried.border_stitches.len(), 1);
    assert_eq!(retried.border_stitches[0].edge, EdgeId(0));
    assert_eq!(retried.border_stitches, natural.border_stitches);
    let node = retried.nodes[0];
    let boundary = retried.groups[0].rect;
    assert_eq!(retried.edges[0].points[0].x, node.x + node.width);
    assert_eq!(retried.edges[1].points[0].x, boundary.x + boundary.width);
}
