#![forbid(unsafe_code)]

use std::fmt::Debug;
#[cfg(feature = "card-grid")]
use std::num::NonZeroU32;

#[cfg(feature = "card-grid")]
use merman_layout_shoal::card_grid;
#[cfg(feature = "grid")]
use merman_layout_shoal::grid;
use merman_layout_shoal::{
    Axis, Direction, EdgeSpec, Endpoint, Graph, Insets, LayoutError, LayoutGeometry, LayoutOutput,
    LayoutScratch, MarkerMetrics, NodeId, NodeSpec, NoopWorkControl, Options, Point, PortSideHint,
    Rect, RoutePoint, RoutingStyle, ShapeContourHint, Side, Size, WorkControl, WorkError,
    layout_with_control, ortho,
};
#[cfg(any(feature = "adaptive", feature = "card-grid"))]
use merman_layout_shoal::{FitWidthOptions, WidthPolicy};
#[cfg(any(feature = "compound", feature = "grid"))]
use merman_layout_shoal::{GroupId, GroupSpec, TitlePosition};

const DIRECTIONS: [Direction; 4] = [
    Direction::Down,
    Direction::Up,
    Direction::Right,
    Direction::Left,
];
const ROUTINGS: [RoutingStyle; 3] = [
    RoutingStyle::Curved,
    RoutingStyle::Orthogonal,
    RoutingStyle::Polyline,
];

struct SplitMix64(u64);

impl SplitMix64 {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % u64::from(limit)) as u32
    }
}

fn size(width: f64, height: f64) -> Size {
    Size { width, height }
}

fn node(rng: &mut SplitMix64, seq: u32, scale: f64) -> NodeSpec {
    let width = scale * (1.0 + f64::from(rng.below(17)) / 8.0);
    let height = scale * (1.0 + f64::from(rng.below(9)) / 8.0);
    let mut node = NodeSpec::new(size(width, height), seq);
    node.contour = match seq % 6 {
        0 => ShapeContourHint::Rectangle,
        1 => ShapeContourHint::Rounded {
            rx: width / 6.0,
            ry: height / 5.0,
        },
        2 => ShapeContourHint::Stadium,
        3 => ShapeContourHint::Diamond,
        4 => ShapeContourHint::OffsetDiamond {
            x: width / 12.0,
            y: -height / 12.0,
        },
        _ => ShapeContourHint::Ellipse,
    };
    node
}

fn marker(rng: &mut SplitMix64) -> MarkerMetrics {
    match rng.below(3) {
        0 => MarkerMetrics::default(),
        1 => MarkerMetrics {
            length: 6.0,
            width: 4.0,
        },
        _ => MarkerMetrics {
            length: 8.0 + f64::from(rng.below(6)),
            width: 10.0 + f64::from(rng.below(6)),
        },
    }
}

fn edge(source: impl Into<Endpoint>, target: impl Into<Endpoint>) -> EdgeSpec {
    EdgeSpec::new(source.into(), target.into())
}

fn layered_edge(rng: &mut SplitMix64, from: u32, to: u32) -> EdgeSpec {
    let mut edge = edge(NodeId(from), NodeId(to));
    edge.start_marker = marker(rng);
    edge.end_marker = marker(rng);
    edge.shaft_width = f64::from(rng.below(4));
    edge.weight = (1 + rng.below(4)) as f32;
    edge.min_rank_span = 1 + rng.below(2);
    if rng.below(2) == 0 {
        edge.label = Some(size(16.0 + f64::from(rng.below(35)), 10.0));
    }
    if rng.below(3) == 0 {
        edge.start_label = Some(size(12.0, 8.0));
        edge.end_label = Some(size(10.0, 8.0));
    }
    edge
}

fn flat(seed: u64, direction: Direction, loops: u32, scale: f64) -> Graph {
    let mut rng = SplitMix64(seed);
    let count = 8 + rng.below(4);
    let mut graph = Graph::default();
    graph.direction = direction;
    graph.nodes = (0..count).map(|seq| node(&mut rng, seq, scale)).collect();
    for width in [20.0, 44.0] {
        let mut parallel = layered_edge(&mut rng, 0, 1);
        parallel.label = Some(size(width, 12.0));
        graph.edges.push(parallel);
    }
    for (from, to) in [(1, 2), (2, 3), (0, 3), (0, 4)] {
        graph.edges.push(layered_edge(&mut rng, from, to));
    }
    for to in 5..count - 3 {
        let from = rng.below(to);
        graph.edges.push(layered_edge(&mut rng, from, to));
    }
    if loops > 0 {
        graph.edges.push(layered_edge(&mut rng, 3, 0));
        let hub = rng.below(4);
        for _ in 0..loops {
            graph.edges.push(layered_edge(&mut rng, hub, hub));
        }
    }
    let (exit, entry) = match direction {
        Direction::Down => (Side::Bottom, Side::Top),
        Direction::Up => (Side::Top, Side::Bottom),
        Direction::Right => (Side::Right, Side::Left),
        Direction::Left => (Side::Left, Side::Right),
    };
    let mut paired = layered_edge(&mut rng, count - 2, count - 1);
    paired.source_port = PortSideHint::Side(exit);
    paired.target_port = PortSideHint::FixedOffset {
        side: entry,
        offset: scale * f64::from(rng.below(13)) / 48.0 - scale / 8.0,
    };
    graph.edges.push(paired);
    if scale == 1.0 {
        // Exercise tiny contours without fixed-size decoration dominating the geometry.
        for edge in &mut graph.edges {
            edge.start_marker = MarkerMetrics::default();
            edge.end_marker = MarkerMetrics::default();
            edge.shaft_width = 0.0;
        }
    }
    graph
}

#[cfg(any(feature = "compound", feature = "grid"))]
fn group(rng: &mut SplitMix64, seq: u32, parent: Option<GroupId>) -> GroupSpec {
    let mut group = GroupSpec::new(seq);
    group.parent = parent;
    group.padding = Insets {
        top: 18.0 + f64::from(rng.below(9)),
        right: 12.0 + f64::from(rng.below(9)),
        bottom: 12.0 + f64::from(rng.below(9)),
        left: 12.0 + f64::from(rng.below(9)),
    };
    if seq.is_multiple_of(2) {
        group.title = Some(size(28.0 + f64::from(rng.below(38)), 12.0));
        group.title_position =
            [TitlePosition::TopAuto, TitlePosition::TopCenter][rng.below(2) as usize];
    }
    group
}

#[cfg(feature = "compound")]
fn compound(seed: u64, direction: Direction, depth: u32, lanes: bool) -> Graph {
    let mut rng = SplitMix64(seed);
    let mut graph = Graph::default();
    graph.direction = direction;
    graph.groups = (0..3).map(|seq| group(&mut rng, seq, None)).collect();
    let mut innermost = GroupId(0);
    for seq in 3..depth + 2 {
        let mut nested = group(&mut rng, seq, Some(innermost));
        nested.direction = Some(DIRECTIONS[rng.below(4) as usize]);
        graph.groups.push(nested);
        innermost = GroupId(seq);
    }
    for (seq, parent) in [
        innermost,
        GroupId(1),
        GroupId(2),
        GroupId(0),
        innermost,
        GroupId(1),
    ]
    .into_iter()
    .enumerate()
    {
        let mut child = node(&mut rng, seq as u32, 27.0);
        child.parent = Some(parent);
        graph.nodes.push(child);
    }
    for (from, to) in [(0, 1), (1, 2), (2, 0), (0, 4), (1, 5), (3, 4)] {
        let mut relation = edge(NodeId(from), NodeId(to));
        relation.end_marker = marker(&mut rng);
        if rng.below(2) == 0 {
            relation.label = Some(size(30.0, 12.0));
        }
        graph.edges.push(relation);
    }
    graph.edges.extend([
        edge(innermost, GroupId(1)),
        edge(NodeId(1), GroupId(2)),
        edge(GroupId(2), NodeId(5)),
    ]);
    if lanes {
        graph.lane_order = vec![GroupId(1), GroupId(0), GroupId(2)];
    }
    graph
}

#[cfg(any(feature = "adaptive", feature = "card-grid"))]
fn fit_width(options: &mut Options, graph: &mut Graph, width: f64, rng: &mut SplitMix64) {
    options.width_policy = WidthPolicy::FitWidth(
        FitWidthOptions::new(width)
            .with_turn_breakpoint(320.0)
            .with_rank_folding(true),
    );
    graph.fit_width_node_outsets = graph
        .nodes
        .iter()
        .map(|_| [f64::from(rng.below(9)), f64::from(rng.below(9))])
        .collect();
}

fn finite_bits<const N: usize>(values: [f64; N], what: &str, case: &str) -> [u64; N] {
    assert!(
        values.iter().all(|value| value.is_finite()),
        "{case}: {what} {values:?}"
    );
    values.map(f64::to_bits)
}

fn length_bits<const N: usize>(values: [f64; N], what: &str, case: &str) -> [u64; N] {
    assert!(
        values.iter().all(|&value| value >= 0.0),
        "{case}: {what} {values:?}"
    );
    finite_bits(values, what, case)
}

fn in_bounds(x: f64, y: f64, bounds: Size, case: &str) {
    let slack = 128.0 * f64::EPSILON * bounds.width.max(bounds.height).max(1.0);
    assert!(
        (-slack..=bounds.width + slack).contains(&x)
            && (-slack..=bounds.height + slack).contains(&y),
        "{case}: point ({x}, {y}) outside drawing {bounds:?}",
    );
}

fn rect_bits(rect: Rect, bounds: Size, case: &str, bits: &mut Vec<u64>) {
    bits.extend(finite_bits([rect.x, rect.y], "rect origin", case));
    bits.extend(length_bits([rect.width, rect.height], "rect size", case));
    in_bounds(rect.x, rect.y, bounds, case);
    in_bounds(rect.x + rect.width, rect.y + rect.height, bounds, case);
}

fn route_bits(points: &[RoutePoint], case: &str, bits: &mut Vec<u64>) {
    assert!(
        points.len() >= 2,
        "{case}: route has {} points: {points:?}",
        points.len()
    );
    for point in points {
        bits.extend(finite_bits([point.x, point.y], "route point", case));
    }
}

fn geometry_bits(graph: &Graph, geometry: &LayoutGeometry, case: &str) -> Vec<u64> {
    assert_eq!(geometry.nodes.len(), graph.nodes.len(), "{case}: nodes");
    assert_eq!(geometry.groups.len(), graph.groups.len(), "{case}: groups");
    assert_eq!(geometry.edges.len(), graph.edges.len(), "{case}: edges");
    let mut bits = Vec::new();
    bits.extend(length_bits(
        [geometry.bounds.width, geometry.bounds.height],
        "bounds",
        case,
    ));
    for &rect in &geometry.nodes {
        rect_bits(rect, geometry.bounds, case, &mut bits);
    }
    for (group, spec) in geometry.groups.iter().zip(&graph.groups) {
        assert_eq!(group.parent, spec.parent, "{case}: group parent");
        rect_bits(group.rect, geometry.bounds, case, &mut bits);
        let Insets {
            top,
            right,
            bottom,
            left,
        } = group.effective_padding;
        bits.extend(length_bits(
            [top, right, bottom, left],
            "effective padding",
            case,
        ));
        if let Some(Point { x, y }) = group.title_center {
            bits.extend(finite_bits([x, y], "title center", case));
            in_bounds(x, y, geometry.bounds, case);
        }
    }
    for (index, edge) in geometry.edges.iter().enumerate() {
        route_bits(&edge.points, &format!("{case} edge {index}"), &mut bits);
        for point in &edge.points {
            in_bounds(point.x, point.y, geometry.bounds, case);
        }
        bits.extend(length_bits(
            [edge.corridor_clearance],
            "corridor clearance",
            case,
        ));
        for Point { x, y } in [
            edge.label_center,
            edge.start_label_center,
            edge.end_label_center,
        ]
        .into_iter()
        .flatten()
        {
            bits.extend(finite_bits([x, y], "edge label center", case));
            in_bounds(x, y, geometry.bounds, case);
        }
    }
    let mut previous = None;
    for stitch in &geometry.border_stitches {
        let key = (stitch.edge, stitch.point);
        assert!(
            previous.is_none_or(|previous| previous <= key),
            "{case}: unsorted stitch {stitch:?}"
        );
        previous = Some(key);
        let edge = geometry
            .edges
            .get(stitch.edge.0 as usize)
            .unwrap_or_else(|| panic!("{case}: invalid stitch edge {stitch:?}"));
        let group = geometry
            .groups
            .get(stitch.group.0 as usize)
            .unwrap_or_else(|| panic!("{case}: invalid stitch group {stitch:?}"));
        let point = edge
            .points
            .get(stitch.point as usize)
            .unwrap_or_else(|| panic!("{case}: invalid stitch point {stitch:?}"));
        let Rect {
            x,
            y,
            width,
            height,
        } = group.rect;
        let (actual, face, along, start, end) = match stitch.side {
            Side::Top => (point.y, y, point.x, x, x + width),
            Side::Right => (point.x, x + width, point.y, y, y + height),
            Side::Bottom => (point.y, y + height, point.x, x, x + width),
            Side::Left => (point.x, x, point.y, y, y + height),
        };
        assert!(
            (actual - face).abs() <= 128.0 * f64::EPSILON * face.abs().max(1.0),
            "{case}: {stitch:?} at {point:?} is off its face {face}"
        );
        let slack = 128.0 * f64::EPSILON * start.abs().max(end.abs()).max(1.0);
        assert!(
            (start - slack..=end + slack).contains(&along),
            "{case}: {stitch:?} at {point:?} lies beyond the face span {start}..={end}"
        );
    }
    bits
}

fn check_layered(
    graph: &Graph,
    options: &Options,
    reused: &mut LayoutScratch,
    case: &str,
) -> LayoutOutput {
    let solve = |scratch: &mut LayoutScratch| {
        layout_with_control(graph, options, scratch, &mut NoopWorkControl)
            .unwrap_or_else(|error| panic!("{case}: {error:?}"))
    };
    let first = solve(&mut LayoutScratch::default());
    // PartialEq also covers discrete fields; compare float bits to distinguish signed zero.
    let bits = geometry_bits(graph, &first.geometry, case);
    for other in [
        solve(&mut LayoutScratch::default()),
        solve(reused),
        solve(reused),
    ] {
        assert_eq!(other, first, "{case}: layout changed on repeat");
        assert_eq!(
            geometry_bits(graph, &other.geometry, case),
            bits,
            "{case}: geometry bits"
        );
    }
    first
}

#[test]
fn seeded_flat_dags_cycles_parallel_edges_and_loop_hubs() {
    let mut scratch = LayoutScratch::default();
    for direction in DIRECTIONS {
        for routing in ROUTINGS {
            let mut options = Options::default();
            options.routing = routing;
            options.capture_node_ranks = true;
            options.reuse_unchanged_components = true;
            for loops in 0..=6 {
                let seed = 0xf1a7 + u64::from(loops);
                let graph = flat(seed, direction, loops, 30.0);
                let case = format!("flat {seed:#x} {direction:?} {routing:?} loops={loops}");
                let output = check_layered(&graph, &options, &mut scratch, &case);
                assert_eq!(output.node_ranks.len(), graph.nodes.len(), "{case}");
                assert!(
                    output.edges[..2]
                        .iter()
                        .all(|edge| edge.label_center.is_some()),
                    "{case}"
                );
                assert_eq!(output.stats.scc_cyclic_count > 0, loops > 0, "{case}");
            }
        }
    }
}

#[cfg(feature = "compound")]
#[test]
fn seeded_compound_scopes_and_ordered_swimlanes() {
    let mut scratch = LayoutScratch::default();
    for (index, direction) in DIRECTIONS.into_iter().enumerate() {
        for routing in ROUTINGS {
            for lanes in [
                false,
                #[cfg(feature = "lanes")]
                true,
            ] {
                let depth = index as u32 + 1;
                let seed = 0xc0a0 + u64::from(depth) + if lanes { 16 } else { 0 };
                let graph = compound(seed, direction, depth, lanes);
                let mut options = Options::default();
                options.routing = routing;
                options.strict_lane_routing = lanes;
                let case = format!(
                    "compound {seed:#x} {direction:?} {routing:?} depth={depth} lanes={lanes}"
                );
                let output = check_layered(&graph, &options, &mut scratch, &case);
                if depth > 1 {
                    assert!(
                        !output.border_stitches.is_empty(),
                        "{case}: missing border contacts"
                    );
                }
            }
        }
    }
}

#[cfg(feature = "adaptive")]
#[test]
fn fit_width_cliffs_with_zero_spacing_and_extreme_measured_sizes() {
    let mut scratch = LayoutScratch::default();
    for (index, (widths, scale, zero)) in [
        (&[40.0][..], 1.0, [true, true, true]),
        (&[41.0], 30.0, [true, false, false]),
        (&[96.0], 1.0, [false, true, false]),
        (&[160.0], 30.0, [false, false, true]),
        (&[240.0], 1e4, [true, true, true]),
        (&[400.0], 1e4, [true, false, true]),
        (&[319.0, 320.0], 30.0, [false, false, false]),
    ]
    .into_iter()
    .enumerate()
    {
        let seed = 0xf170 + index as u64;
        let direction = DIRECTIONS[index % DIRECTIONS.len()];
        let routing = ROUTINGS[index % ROUTINGS.len()];
        let mut options = Options::default();
        options.routing = routing;
        for (zero, gap) in zero.into_iter().zip([
            &mut options.spacing.rank,
            &mut options.spacing.edge,
            &mut options.spacing.node,
        ]) {
            if zero {
                *gap = 0.0;
            }
        }
        let graph = flat(seed, direction, (index % 3) as u32, scale);
        if zero.into_iter().any(|zero| zero) {
            check_layered(
                &graph,
                &options,
                &mut scratch,
                &format!("natural {seed:#x} {direction:?} {routing:?} scale={scale} zero={zero:?}"),
            );
        }
        for &width in widths {
            let mut rng = SplitMix64(seed);
            let mut options = options;
            let mut graph = graph.clone();
            fit_width(&mut options, &mut graph, width, &mut rng);
            let case =
                format!("fit {seed:#x} {direction:?} {routing:?} width={width} scale={scale}");
            check_layered(&graph, &options, &mut scratch, &case);
            if scale == 30.0 {
                for lanes in [false, true] {
                    let mut graph = compound(seed, direction, 3, lanes);
                    fit_width(&mut options, &mut graph, width, &mut rng);
                    check_layered(
                        &graph,
                        &options,
                        &mut scratch,
                        &format!("{case} compound lanes={lanes}"),
                    );
                }
            }
        }
    }
}

#[cfg(feature = "grid")]
struct GridGraph {
    graph: Graph,
    alignments: [grid::Alignment; 2],
    junctions: [NodeId; 1],
    group_ports: Vec<[Option<grid::GroupPortAnchor>; 2]>,
}

#[cfg(feature = "grid")]
impl GridGraph {
    fn new(seed: u64) -> Self {
        let mut rng = SplitMix64(seed);
        let mut graph = Graph::default();
        graph.direction = Direction::Right;
        graph.groups = vec![
            group(&mut rng, 0, None),
            group(&mut rng, 1, None),
            group(&mut rng, 2, Some(GroupId(0))),
        ];
        let count = 5 + rng.below(2);
        for seq in 0..count {
            let mut service = node(&mut rng, seq, 28.0);
            service.parent = Some(if seq < 3 { GroupId(2) } else { GroupId(1) });
            service.contour = ShapeContourHint::Rectangle;
            if seq == 2 {
                service.size = size(8.0, 8.0);
            }
            graph.nodes.push(service);
        }
        let mut join = edge(NodeId(0), NodeId(2));
        join.source_port = PortSideHint::Side(Side::Bottom);
        join.target_port = PortSideHint::Side(Side::Top);
        let mut network = edge(GroupId(2), GroupId(1));
        network.label = Some(size(22.0 + f64::from(rng.below(23)), 12.0));
        network.end_marker = marker(&mut rng);
        graph.edges = vec![join, network, edge(NodeId(3), NodeId(4))];
        if count > 5 {
            graph.edges.push(edge(NodeId(4), NodeId(5)));
        }
        let mut group_ports = vec![[None; 2]; graph.edges.len()];
        group_ports[1] = [
            Some(grid::GroupPortAnchor::Junction(NodeId(2))),
            Some(grid::GroupPortAnchor::Service(NodeId(3))),
        ];
        Self {
            graph,
            alignments: [
                grid::Alignment {
                    first: NodeId(0),
                    next: NodeId(1),
                    axis: Axis::Horizontal,
                },
                grid::Alignment {
                    first: NodeId(3),
                    next: NodeId(4),
                    axis: Axis::Horizontal,
                },
            ],
            junctions: [NodeId(2)],
            group_ports,
        }
    }

    fn layout(
        &self,
        options: &Options,
        control: &mut impl WorkControl,
    ) -> Result<grid::GroupPortLayout, LayoutError> {
        let mut hints = grid::GridOptions::default();
        hints.alignments = &self.alignments;
        hints.junctions = &self.junctions;
        hints.group_ports = &self.group_ports;
        grid::layout(&self.graph, hints, options, control)
    }

    fn bits(&self, layout: &grid::GroupPortLayout, case: &str) -> Vec<u64> {
        let mut bits = geometry_bits(&self.graph, &layout.geometry, case);
        assert!(
            !layout.geometry.border_stitches.is_empty(),
            "{case}: missing nested grid contacts"
        );
        assert_eq!(layout.junction_wires.len(), 1, "{case}");
        let wire = &layout.junction_wires[0];
        assert_eq!(wire.edge.0, 1, "{case}");
        assert!(wire.points[1].is_empty(), "{case}: unexpected target wire");
        route_bits(&wire.points[0], case, &mut bits);
        for point in &wire.points[0] {
            in_bounds(point.x, point.y, layout.geometry.bounds, case);
        }
        bits
    }

    fn assert_repeated(&self, [first, second]: [grid::GroupPortLayout; 2], case: &str) {
        assert_eq!(first.geometry, second.geometry, "{case}");
        assert_eq!(
            self.bits(&first, case),
            self.bits(&second, case),
            "{case}: geometry bits"
        );
        assert_eq!(
            first.junction_wires[0].points, second.junction_wires[0].points,
            "{case}"
        );
    }
}

#[cfg(feature = "card-grid")]
fn cards(seed: u64) -> Graph {
    let mut rng = SplitMix64(seed);
    let mut graph = Graph::default();
    graph.groups = vec![
        group(&mut rng, 0, None),
        group(&mut rng, 1, Some(GroupId(0))),
        group(&mut rng, 2, None),
    ];
    let mut parents = vec![
        None,
        Some(GroupId(1)),
        Some(GroupId(1)),
        Some(GroupId(2)),
        Some(GroupId(2)),
        Some(GroupId(0)),
    ];
    parents.extend(std::iter::repeat_n(Some(GroupId(1)), rng.below(3) as usize));
    for (seq, parent) in parents.into_iter().enumerate() {
        let mut card = node(&mut rng, seq as u32, 42.0);
        card.contour = ShapeContourHint::Rectangle;
        card.parent = parent;
        graph.nodes.push(card);
    }
    let mut relation = edge(NodeId(0), NodeId(1));
    relation.end_marker = marker(&mut rng);
    relation.label = Some(size(28.0 + f64::from(rng.below(32)), 12.0));
    graph.edges = vec![
        relation,
        edge(NodeId(1), NodeId(2)),
        edge(NodeId(2), NodeId(3)),
        edge(GroupId(2), NodeId(5)),
    ];
    graph
}

#[cfg(feature = "card-grid")]
fn placed(layout: card_grid::CardGridLayout, case: &str) -> card_grid::CardGridCandidate {
    match layout {
        card_grid::CardGridLayout::Placed(drawing) => drawing,
        other => panic!("{case}: expected placed cards, got {other:?}"),
    }
}

#[cfg(feature = "card-grid")]
fn assert_cards_repeated(graph: &Graph, outputs: [card_grid::CardGridLayout; 2], case: &str) {
    let [first, second] = outputs.map(|output| placed(output, case));
    assert_eq!(first.geometry, second.geometry, "{case}");
    assert_eq!(
        geometry_bits(graph, &first.geometry, case),
        geometry_bits(graph, &second.geometry, case),
        "{case}: geometry bits"
    );
    assert_eq!(
        length_bits([first.painted_width], "painted width", case),
        length_bits([second.painted_width], "painted width", case)
    );
    assert!(first.painted_width >= first.geometry.bounds.width, "{case}");
}

#[cfg(feature = "card-grid")]
#[test]
fn seeded_architecture_grids_and_card_grids() {
    for (index, width) in [None, Some(160.0), Some(240.0), Some(400.0)]
        .into_iter()
        .enumerate()
    {
        for sample in 0..3 {
            let seed = 0xca40 + 3 * index as u64 + sample;
            let mut rng = SplitMix64(seed);
            let mut grid = GridGraph::new(seed);
            let mut card_graph = cards(seed);
            let mut grid_options = Options::default();
            grid_options.routing = RoutingStyle::Orthogonal;
            let mut card_options = Options::default();
            card_options.routing = ROUTINGS[sample as usize];
            if let Some(width) = width {
                fit_width(&mut grid_options, &mut grid.graph, width, &mut rng);
                fit_width(&mut card_options, &mut card_graph, width, &mut rng);
            }
            let case = format!("grid {seed:#x} width={width:?}");
            let solve = || {
                grid.layout(&grid_options, &mut NoopWorkControl)
                    .unwrap_or_else(|error| panic!("{case}: {error:?}"))
            };
            grid.assert_repeated([solve(), solve()], &case);

            let columns = [
                None,
                NonZeroU32::new(1 + rng.below(3)),
                NonZeroU32::new(1 + rng.below(3)),
            ];
            let hints = card_grid::CardGridOptions::with_column_limits(
                columns[sample as usize],
                columns[(sample as usize + index) % columns.len()],
            )
            .prefer_columns(sample == 2, sample == 1);
            let case = format!("card grid {seed:#x} width={width:?} {hints:?}");
            let solve = || {
                card_grid::layout(&card_graph, &card_options, hints, &mut NoopWorkControl)
                    .unwrap_or_else(|error| panic!("{case}: {error:?}"))
            };
            assert_cards_repeated(&card_graph, [solve(), solve()], &case);
        }
    }
}

#[test]
fn seeded_obstacle_spans_keep_their_fixed_knots() {
    for routing in ROUTINGS {
        for seed in 0x5a00..0x5a08 {
            let mut rng = SplitMix64(seed);
            let walls = [
                Rect {
                    x: 27.0 + f64::from(rng.below(5)),
                    y: 12.0,
                    width: 10.0,
                    height: 67.0,
                },
                Rect {
                    x: 65.0 + f64::from(rng.below(8)),
                    y: 33.0,
                    width: 10.0,
                    height: 54.0,
                },
            ];
            let spans = [34.0, 52.0].map(|row| ortho::OrthogonalSpan {
                start: (RoutePoint::new(5.0, row, Axis::Horizontal), Side::Right),
                end: (
                    RoutePoint::new(104.0, row + f64::from(rng.below(12)), Axis::Horizontal),
                    Side::Left,
                ),
            });
            let mut request = ortho::SpanRouteRequest::new(&walls, &spans, f64::from(rng.below(5)));
            request.bounds = Some(Rect {
                x: 0.0,
                y: 0.0,
                width: 114.0,
                height: 100.0,
            });
            request.routing = routing;
            request.parallel_spacing = 4.0;
            if seed.is_multiple_of(2) {
                request.mode = ortho::SpanRouteMode::Grid;
            }
            let case = format!("spans {seed:#x} {routing:?}");
            let solve = || {
                ortho::route_spans(&request, &mut NoopWorkControl)
                    .unwrap_or_else(|error| panic!("{case}: {error:?}"))
            };
            let (first, second) = (solve(), solve());
            assert_eq!(first, second, "{case}");
            assert_eq!(first.len(), spans.len(), "{case}");
            for ((paths, copies), span) in first.iter().zip(&second).zip(&spans) {
                let points = paths
                    .as_deref()
                    .unwrap_or_else(|| panic!("{case}: missing route"));
                let mut bits = Vec::new();
                route_bits(points, &case, &mut bits);
                let mut repeated = Vec::new();
                route_bits(copies.as_deref().unwrap(), &case, &mut repeated);
                assert_eq!(bits, repeated, "{case}: route bits");
                assert_eq!(points.first(), Some(&span.start.0), "{case}");
                assert_eq!(points.last(), Some(&span.end.0), "{case}");
                assert!(
                    points.iter().all(|point| (0.0..=114.0).contains(&point.x)
                        && (0.0..=100.0).contains(&point.y)),
                    "{case}: escaped the routing box"
                );
                if routing == RoutingStyle::Orthogonal {
                    for [a, b] in points.array_windows() {
                        assert!(a.x == b.x || a.y == b.y, "{case}: diagonal orthogonal leg");
                        for wall in walls {
                            let right = wall.x + wall.width;
                            let bottom = wall.y + wall.height;
                            let crosses = if a.y == b.y {
                                wall.y < a.y
                                    && a.y < bottom
                                    && a.x.min(b.x).max(wall.x) < a.x.max(b.x).min(right)
                            } else {
                                wall.x < a.x
                                    && a.x < right
                                    && a.y.min(b.y).max(wall.y) < a.y.max(b.y).min(bottom)
                            };
                            assert!(
                                !crosses,
                                "{case}: {a:?} to {b:?} crosses the interior of {wall:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

struct StopAtCharge {
    charged: u64,
    stop: u64,
}

impl WorkControl for StopAtCharge {
    fn check(&mut self) -> Result<(), WorkError> {
        if self.charged >= self.stop {
            Err(WorkError::Interrupted)
        } else {
            Ok(())
        }
    }

    fn charge(&mut self, units: u64) -> Result<(), WorkError> {
        self.check()?;
        self.charged = self
            .charged
            .checked_add(units)
            .ok_or(WorkError::ArithmeticOverflow)?;
        self.check()
    }

    fn try_charge_optional(&mut self, units: u64, _headroom: u64) -> Result<bool, WorkError> {
        self.charge(units)?;
        Ok(true)
    }
}

fn interruption_sweep<T: Debug>(
    case: &str,
    mut solve: impl FnMut(&mut StopAtCharge) -> Result<T, LayoutError>,
) -> [T; 2] {
    let mut meter = StopAtCharge {
        charged: 0,
        stop: u64::MAX,
    };
    let first = solve(&mut meter).unwrap_or_else(|error| panic!("{case}: {error:?}"));
    let total = meter.charged;
    assert!(total > 8, "{case}: expected multiple work stages");
    for stop in [0, 1]
        .into_iter()
        .chain((1..=8).map(|step| total * step / 8))
    {
        let mut meter = StopAtCharge { charged: 0, stop };
        assert_eq!(
            solve(&mut meter).expect_err(case),
            LayoutError::Work(WorkError::Interrupted),
            "{case}: stop at {stop}/{total}"
        );
        assert_eq!(
            meter.check(),
            Err(WorkError::Interrupted),
            "{case}: threshold was not reached"
        );
    }
    let recovered = solve(&mut StopAtCharge {
        charged: 0,
        stop: total + 1,
    })
    .unwrap_or_else(|error| panic!("{case}: recovery solve failed: {error:?}"));
    [first, recovered]
}

#[test]
fn stepped_interruption_releases_scratch_and_leaves_inputs_reusable() {
    let mut options = Options::default();
    options.routing = RoutingStyle::Orthogonal;
    for (family, graph) in [
        ("flat", flat(0x1a0, Direction::Right, 5, 30.0)),
        #[cfg(feature = "compound")]
        ("compound", compound(0x1a1, Direction::Right, 4, false)),
        #[cfg(feature = "lanes")]
        ("swimlane", compound(0x1a2, Direction::Right, 3, true)),
    ] {
        let mut invalid = graph.clone();
        invalid.fit_width_node_outsets = vec![[1.0, 2.0]; graph.nodes.len() + 1];
        let expected = layout_with_control(
            &graph,
            &options,
            &mut LayoutScratch::default(),
            &mut NoopWorkControl,
        )
        .unwrap_or_else(|error| panic!("{family}: {error:?}"));
        let bits = geometry_bits(&graph, &expected.geometry, family);
        for cap in [0, 128, 4_096, 64 * 1024] {
            let case = format!("{family} cap={cap}");
            let mut scratch = LayoutScratch::with_max_retained_bytes(cap);
            let repeats = interruption_sweep(&case, |meter| {
                let result = layout_with_control(&graph, &options, &mut scratch, meter);
                assert!(
                    scratch.retained_bytes() <= cap,
                    "{case}: retained {} bytes",
                    scratch.retained_bytes()
                );
                result
            });
            for output in repeats {
                assert_eq!(output, expected, "{case}");
                assert_eq!(
                    geometry_bits(&graph, &output.geometry, &case),
                    bits,
                    "{case}: geometry bits"
                );
            }
            let result =
                layout_with_control(&invalid, &options, &mut scratch, &mut NoopWorkControl);
            assert_eq!(
                result.unwrap_err(),
                LayoutError::InvalidInput("invalid FitWidth node outsets"),
                "{case}"
            );
            assert!(
                scratch.retained_bytes() <= cap,
                "{case}: validation error exceeded cap"
            );
        }
    }

    // The grid APIs own their scratch internally.
    #[cfg(feature = "grid")]
    {
        let grid = GridGraph::new(0x1a3);
        let repeats = interruption_sweep("grid", |meter| grid.layout(&options, meter));
        grid.assert_repeated(repeats, "grid interruption");
    }
    #[cfg(feature = "card-grid")]
    {
        let graph = cards(0x1a4);
        let repeats = interruption_sweep("card grid", |meter| {
            card_grid::layout(
                &graph,
                &options,
                card_grid::CardGridOptions::default(),
                meter,
            )
        });
        assert_cards_repeated(&graph, repeats, "card grid interruption");
    }
}
