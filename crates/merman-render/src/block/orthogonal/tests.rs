use super::*;
use crate::block::{BlockAllocatedBounds, prepare_block_layout};
use crate::resources::{RenderResourcePolicy, ResourceLimitId};
use kurbo::{BezPath, Line, ParamCurve, PathSeg, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::{OperationControl, OperationPhase, presentation::RenderSemanticModel};
use merman_render_core::text::DeterministicTextMeasurer;
use merman_theme_contract::v2::{Appearance, BuiltinPreset, FamilyTheme, ThemeCompiler};

fn placed(
    source: &str,
) -> (
    BlockDiagramRenderModel,
    BlockDiagramLayout,
    BlockTypographyThemePlan,
    Arc<OperationWorkMeter>,
) {
    placed_with_theme(source, None)
}

fn placed_with_theme(
    source: &str,
    theme: Option<&FamilyTheme>,
) -> (
    BlockDiagramRenderModel,
    BlockDiagramLayout,
    BlockTypographyThemePlan,
    Arc<OperationWorkMeter>,
) {
    let presentation = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = presentation.model() else {
        panic!("expected a Block diagram");
    };
    let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
    let (layout, _, typography) = prepare_block_layout(
        model,
        &presentation.metadata().effective_config,
        theme.map(|theme| (theme, None)),
        &DeterministicTextMeasurer::default(),
        &meter,
    )
    .unwrap();
    (model.clone(), layout, typography, meter)
}

#[test]
fn cramped_grid_edges_keep_the_original_points_and_caption() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for (config, edge, theme) in [
        ("", "A -- \"long cross label\" --> B7", None),
        (
            "  block: {padding: 4}\n",
            "A --> B7",
            Some(studio.family("block")),
        ),
        (
            "  block: {padding: 0}\n",
            "A --> B7",
            Some(studio.family("block")),
        ),
    ] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n{config}---\nblock-beta\n  columns 4\n  B1 B2 B3 B4\n  B5 A B6 B7\n  B8 B9 B10 B11\n  {edge}\n"
        );
        let (model, mut layout, typography, meter) = placed_with_theme(&source, theme);
        let original = serde_json::to_value(&layout.edges).unwrap();
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        assert!(matches!(routes.as_slice(), [None]));
        assert_eq!(serde_json::to_value(&layout.edges).unwrap(), original);
    }
}

#[test]
fn crowded_self_loop_stays_on_the_grid_path() {
    let source = "block-beta\n  columns 3\n  B1 B2 B3\n  B4 A B6\n  B7 B8 B9\n  A --> A\n";
    let (model, mut layout, typography, meter) = placed(source);
    let neighbor = layout.nodes.iter().find(|node| node.id == "B6").unwrap();
    let midpoint = LayoutPoint {
        x: neighbor.x,
        y: neighbor.y,
    };
    for points in [
        layout.edges[0].points.clone(),
        [
            layout.edges[0].points[0].clone(),
            midpoint,
            layout.edges[0].points[2].clone(),
        ]
        .to_vec(),
    ] {
        layout.edges[0].points = points;
        let original = serde_json::to_value(&layout.edges).unwrap();
        let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
        assert!(matches!(routes.as_slice(), [None]));
        assert_eq!(serde_json::to_value(&layout.edges).unwrap(), original);
    }
}

#[test]
fn facing_lanes_keep_parallel_and_reverse_edges_on_nonrectangular_contours() {
    let source = r#"---
config:
  layout: shoal
  look: handDrawn
  htmlLabels: false
---
block-beta
  columns 4
  A(("Start Circle")) space B{"Decision<br/>Diamond"} C(["Stadium"])
  space:4
  D{{"Hexagon"}} E[/"Trapezoid"\] F[("Primary<br/>Cylinder")] G((("Double<br/>Circle")))
  A -- "fwd" --> B
  B -- "rev" --> A
  B -- "p1" --> C
  B -- "p2" --> C
  A -- "fan1" --> F
  D -- "fan2" --> F
  E -- "fan3" --> F
  F -- "sync" --> G
  C -- "loop" --> G
"#;
    assert_facing_routes(
        source,
        &["1-A-B", "1-B-A", "1-B-C", "2-B-C", "1-E-F", "1-F-G"],
    );
}

#[test]
fn facing_lanes_clear_sibling_captions_in_a_composite_grid() {
    let source = r#"---
config:
  layout: shoal
  look: handDrawn
  htmlLabels: false
---
block-beta
  columns 5
  block:G1:3
    columns 3
    A(("Entry<br/>Node")) B{"Split<br/>Gate"} C(["Worker<br/>Pool"])
  end
  space D[("Primary<br/>Vault")]
  space:5
  E{{"Policy<br/>Hex"}} F[/"Transform<br/>Trap"\] G((("Audit<br/>Ring"))) space H["Archive<br/>Sink"]
  A -- "req" --> B
  B -- "ack" --> A
  B -- "fast" --> C
  B -- "slow" --> C
  B -- "bulk" --> C
  C -- "write" --> D
  E -- "rule" --> B
  F -- "feed" --> G
  G -- "flush" --> H
  D -- "mirror" --> H
  A -- "audit" --> G
"#;
    assert_facing_routes(
        source,
        &["1-A-B", "1-B-A", "1-B-C", "2-B-C", "3-B-C", "1-F-G"],
    );
}

fn assert_facing_routes(source: &str, facing: &[&str]) {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_theme(source, Some(studio.family("block")));
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), model.edges.len());
    let mut parallel = HashMap::<(&str, &str), Vec<[f64; 2]>>::new();
    for ((edge, link), route) in model.edges.iter().zip(&layout.edges).zip(routes) {
        let id = edge.id.as_str();
        let route = route.unwrap_or_else(|| panic!("{id} needs a routed shaft"));
        let path = BezPath::from_svg(&route.path).unwrap();
        assert!(path.bounding_box().is_finite(), "{id}");
        assert_simple_orthogonal(id, &link.points);
        for other in &layout.edges {
            let caption = label_box(other.label.as_ref().unwrap()).inflate(-0.01, -0.01);
            let enters = path.segments().any(|segment| {
                caption.contains(segment.start())
                    || caption.path_segments(0.0).any(|side| {
                        !segment
                            .intersect_line(Line::new(side.start(), side.end()))
                            .is_empty()
                    })
            });
            assert_eq!(enters, other.id == id, "{id} uses caption {}", other.id);
        }
        if !facing.contains(&id) {
            continue;
        }
        let [from, to] = [&link.from, &link.to].map(|id| {
            layout
                .shape_geometries
                .iter()
                .find(|shape| &shape.id == id)
                .unwrap()
        });
        let last = link.points.len() - 1;
        let forwards = from.allocated.x < to.allocated.x;
        let direction = if forwards { 1.0 } else { -1.0 };
        assert!(
            link.points
                .windows(2)
                .all(|pair| (pair[1].x - pair[0].x) * direction >= 0.0),
            "{id} doubles back"
        );
        let mut ports = [0.0; 2];
        for (slot, (shape, terminal, neighbor)) in
            [(from, 0, 1), (to, last, last - 1)].into_iter().enumerate()
        {
            let [contact, next] = [terminal, neighbor].map(|i| to_point(&link.points[i]));
            let sign = if slot == 0 { direction } else { -direction };
            assert!(
                contact.y == next.y && (next.x - contact.x) * sign > 0.0,
                "{id} has an unfaced terminal"
            );
            let side = if sign > 0.0 { Side::Right } else { Side::Left };
            let contour = shape.face_contact(side, contact.y).unwrap();
            assert!(
                (contact - to_point(&contour)).hypot() < 1e-6,
                "{id} misses {}",
                shape.id
            );
            if let Some(marker) = edge_marker_geometry(edge, slot == 0) {
                let reference = contact + normal(side) * marker.routing.trim;
                let tip = if slot == 0 {
                    path.segments().next().unwrap().start()
                } else {
                    path.segments().last().unwrap().end()
                };
                assert!(
                    (tip - reference).hypot() < 1e-5,
                    "{id} moved the marker reference"
                );
                assert!(
                    !intersects(
                        marker_bounds(marker, reference, normal(side)),
                        label_box(link.label.as_ref().unwrap())
                    ),
                    "{id} marker overlaps its caption"
                );
            }
            ports[slot] = contact.y;
        }
        let keys = if forwards {
            (from.id.as_str(), to.id.as_str())
        } else {
            ports.reverse();
            (to.id.as_str(), from.id.as_str())
        };
        parallel.entry(keys).or_default().push(ports);
    }
    for ports in parallel.values_mut() {
        ports.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        for pair in ports.windows(2) {
            for slot in 0..2 {
                assert!(
                    pair[1][slot] - pair[0][slot] >= 8.0,
                    "ports cross or overlap: {pair:?}"
                );
            }
        }
    }
}

fn assert_simple_orthogonal(id: &str, points: &[LayoutPoint]) {
    let legs: Vec<_> = points
        .windows(2)
        .map(|pair| Line::new(to_point(&pair[0]), to_point(&pair[1])))
        .collect();
    for (index, &line) in legs.iter().enumerate() {
        let delta = line.p1 - line.p0;
        assert!(
            (delta.x == 0.0) != (delta.y == 0.0),
            "{id} has a non-orthogonal or empty leg"
        );
        for (other_index, &other) in legs[..index].iter().enumerate() {
            let a = line.bounding_box();
            let b = other.bounding_box();
            if let Some(crossing) = PathSeg::Line(line).intersect_line(other).first() {
                assert!(
                    other_index + 1 == index && crossing.segment_t.abs() < 1e-6,
                    "{id} crosses itself"
                );
            } else if delta.x == 0.0 && other.p0.x == other.p1.x && a.x0 == b.x0 {
                assert!(
                    a.y0.max(b.y0) >= a.y1.min(b.y1),
                    "{id} retraces a vertical rail"
                );
            } else if delta.y == 0.0 && other.p0.y == other.p1.y && a.y0 == b.y0 {
                assert!(
                    a.x0.max(b.x0) >= a.x1.min(b.x1),
                    "{id} retraces a horizontal rail"
                );
            }
        }
    }
}

#[test]
fn route_work_failures_leave_points_and_captions_unpublished() {
    let source =
        "block\n  columns 3\n  A((\"Source\")) space B{\"Target\"}\n  A -- \"route\" --> B\n";
    let (model, layout, typography, _) = placed(source);
    let policy = RenderResourcePolicy::constrained();
    let full = Arc::new(OperationWorkMeter::new(policy));
    let mut routed = layout.clone();
    assert!(prepare(&model, &mut routed, &typography, &full).unwrap()[0].is_some());
    let original = serde_json::to_value(&layout.edges).unwrap();

    let limited = policy
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, full.used() - 1)
        .unwrap();
    let budget = Arc::new(OperationWorkMeter::new(limited));
    let mut rejected = layout.clone();
    let error = prepare(&model, &mut rejected, &typography, &budget).unwrap_err();
    assert!(
        matches!(error, crate::Error::ResourceLimitExceeded(error) if error.limit == "max_layout_work_units")
    );
    assert_eq!(serde_json::to_value(&rejected.edges).unwrap(), original);

    let control = OperationControl::new();
    let cancelled = Arc::new(OperationWorkMeter::new_with_control(
        policy,
        control.clone(),
    ));
    control.cancel();
    let error = prepare(&model, &mut rejected, &typography, &cancelled).unwrap_err();
    assert!(
        matches!(error, crate::Error::Cancelled(error) if error.phase == OperationPhase::Layout)
    );
    assert_eq!(serde_json::to_value(&rejected.edges).unwrap(), original);
}

#[test]
fn repaired_edge_clears_existing_marker_runways() {
    let source = r#"---
config: {layout: shoal, htmlLabels: false}
---
block-beta
  columns 3
  A["wide block"] B C["wide block"]
  D(("Long")) E(("Long")) F["wide block"]
  G H(("Long")) I(("Long"))
  F --> E
  C -- "test" --> D
  F --> E
  I --> B
"#;
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let (model, mut layout, typography, meter) =
        placed_with_theme(source, Some(studio.family("block")));
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let repaired = &layout.edges[3];
    assert_simple_orthogonal(&repaired.id, &repaired.points);
    for index in [0, 2] {
        let points = &layout.edges[index].points;
        let tail = to_point(points.last().unwrap());
        let outward = (to_point(&points[points.len() - 2]) - tail).normalize();
        let marker = edge_marker_geometry(&model.edges[index], false).unwrap();
        let reference = to_point(&routes[index].as_ref().unwrap().marker_refs[1]);
        let ink = marker_bounds(marker, reference, outward);
        assert!(
            repaired.points.windows(2).all(|leg| {
                !intersects(Rect::from_points(to_point(&leg[0]), to_point(&leg[1])), ink)
            }),
            "{} intersects the marker on {}",
            repaired.id,
            layout.edges[index].id
        );
    }
}

fn facing_ports(connections: &str) {
    let source = format!(
        "block\n  columns 1\n  A[\"First wide block\"]\n  space\n  B[\"Second wide block\"]\n{connections}"
    );
    let (model, mut layout, typography, meter) = placed(&source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), model.edges.len());
    let [upper, lower] = layout.shape_geometries.as_slice() else {
        panic!("expected two placed shapes");
    };
    let mut rails = [Vec::new(), Vec::new()];
    for (edge, route) in layout.edges.iter().zip(routes) {
        assert!(route.is_some(), "{} fell back to its grid path", edge.id);
        let first = edge.points.first().unwrap();
        let last = edge.points.last().unwrap();
        let (a, b) = if edge.from == upper.id {
            (first, last)
        } else {
            (last, first)
        };
        assert_eq!(a.y, shape_box(upper).y1, "{} left the facing side", edge.id);
        assert_eq!(b.y, shape_box(lower).y0, "{} left the facing side", edge.id);
        rails[0].push(a.x);
        rails[1].push(b.x);
    }
    for rails in rails {
        assert!(
            rails.windows(2).all(|pair| pair[1] - pair[0] >= 8.0),
            "expected distinct ports in the same order at both blocks: {rails:?}"
        );
    }
}

#[test]
fn reciprocal_routes_keep_distinct_facing_ports() {
    facing_ports("  A --> B\n  B --> A\n");
}

#[test]
fn parallel_routes_keep_distinct_facing_ports() {
    facing_ports("  A --> B\n  A --> B\n  A --> B\n");
}

#[test]
fn top_face_fan_in_orders_equal_projections_outward() {
    let source = "block\n  columns 1\n  Far\n  space\n  Near\n  space\n  Hub[\"Wide target\"]\n  Far --> Hub\n  Near --> Hub\n";
    let (model, mut layout, typography, meter) = placed(source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let top = shape_box(&layout.shape_geometries[2]).y0;
    let far = layout.edges[0].points.last().unwrap();
    let near = layout.edges[1].points.last().unwrap();
    assert_eq!([near.y, far.y], [top; 2]);
    assert!(far.x - near.x >= 8.0, "near {near:?}, far {far:?}");
}

#[test]
fn bottom_face_fanout_uses_the_outward_angle_for_peers_in_one_column() {
    let source = "block\n  columns 2\n  A[\"A wide source\"] space\n  space:2\n  space B\n  space:2\n  space C\n  A --> B\n  A --> C\n";
    let (model, mut layout, typography, meter) = placed(source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes.iter().all(Option::is_some));
    let bottom = shape_box(&layout.shape_geometries[0]).y1;
    let near = &layout.edges[0].points[0];
    let far = &layout.edges[1].points[0];
    assert_eq!([near.y, far.y], [bottom; 2]);
    assert!(near.x - far.x >= 8.0, "near {near:?}, far {far:?}");
}

#[test]
fn crowded_parallel_routes_keep_spacing_on_retried_faces() {
    let source = format!(
        "block\n  columns 3\n  A space B\n{}",
        "  A --> B\n".repeat(5)
    );
    let (model, mut layout, typography, meter) = placed(&source);
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert_eq!(routes.len(), 5);
    assert!(routes.iter().all(Option::is_some));
    let mut retried_face = false;
    for from in [true, false] {
        let bounds = shape_box(&layout.shape_geometries[usize::from(!from)]);
        let ports: Vec<_> = layout
            .edges
            .iter()
            .map(|edge| {
                to_point(if from {
                    &edge.points[0]
                } else {
                    edge.points.last().unwrap()
                })
            })
            .collect();
        let facing = if from { bounds.x1 } else { bounds.x0 };
        retried_face |= ports.iter().any(|port| port.x != facing);
        for (i, port) in ports.iter().enumerate() {
            assert!(
                ports[..i]
                    .iter()
                    .all(|other| (*port - *other).hypot() >= 8.0),
                "ports {ports:?}"
            );
        }
    }
    assert!(retried_face);
}

#[test]
fn blocked_label_fallback_preserves_its_grid_path_and_marker_clearance() {
    let source = "block\n  columns 5\n  space:2 C space:2\n  space:5\n  A space X space B\n  C --\"Blocked\"--x X\n  A --> B\n";
    let (mut model, mut layout, typography, meter) = placed(source);
    let body = layout.nodes.iter().find(|node| node.id == "X").unwrap();
    let label = layout.edges[0].label.as_mut().unwrap();
    label.x = body.x;
    label.y = body.y;
    let original: Vec<_> = layout.edges[0].points.iter().map(to_point).collect();
    let geometries: HashMap<_, _> = layout
        .shape_geometries
        .iter()
        .map(|shape| (shape.id.as_str(), shape))
        .collect();
    let points = block_render_edge_points(&model.edges[0], &layout.edges[0], &geometries, None);
    let tip = to_point(points.rendered_points.last().unwrap());
    let footprint = Rect::new(tip.x - 5.8, tip.y - 12.0, tip.x + 5.8, tip.y - 1.0);
    let mut marked = layout.clone();
    let routes = prepare(&model, &mut marked, &typography, &meter).unwrap();
    assert!(routes[0].is_none());
    assert!(routes[1].is_some());
    assert_eq!(
        marked.edges[0]
            .points
            .iter()
            .map(to_point)
            .collect::<Vec<_>>(),
        original
    );
    let crosses_marker = |layout: &BlockDiagramLayout| {
        layout.edges[1].points.windows(2).any(|leg| {
            intersects(
                Rect::from_points(to_point(&leg[0]), to_point(&leg[1])),
                footprint,
            )
        })
    };
    assert!(!crosses_marker(&marked));
    model.edges[0].arrow_type_end = None;
    let routes = prepare(&model, &mut layout, &typography, &meter).unwrap();
    assert!(routes[1].is_some());
    assert!(crosses_marker(&layout));
}

#[test]
fn restoring_failed_routes_evicts_conflicts_without_stale_markers() {
    let (_, layout, _, meter) = placed("block\n  A B\n  A --> B\n");
    let make_route = |occurrence, offset| {
        let ends = [0, 1].map(|index| {
            let mut shape = layout.shape_geometries[index].clone();
            shape.allocated.y += offset;
            Terminal::new(&shape, shape_box(&shape), Side::Top, None, 2.0, None).unwrap()
        });
        let anchors = ends.each_ref().map(|end| end.anchor);
        Request {
            placement: EdgePlacement {
                index: 0,
                occurrence,
                bodies: [0, 1],
            },
            ends,
            label: None,
        }
        .solve(anchors.into_iter())
    };
    let middle = make_route(1, 50.0);
    let next = make_route(2, 100.0);
    let last = make_route(3, 150.0);
    let blocker = |route: &SolvedRequest, occurrence| {
        let point = knot_point(route.points[1]);
        Wall::marker(
            Rect::from_center_size(point, (4.0, 4.0)),
            occurrence,
            0,
            route.points[1],
        )
    };
    let grid = [
        [Some(blocker(&middle, 0)), None],
        [Some(blocker(&next, 1)), None],
        [None; 2],
        [Some(blocker(&last, 3)), None],
    ]
    .map(|markers| fallback::GridEdge {
        markers,
        ..Default::default()
    });
    let mut solved = vec![None, Some(middle), Some(next), Some(last)];
    let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
    fallback::restore(&mut solved, &grid, 2.0, &mut work).unwrap();
    assert!(solved[1].is_none());
    assert!(solved[2].is_none());
    assert!(solved[3].is_some());
}

#[test]
fn off_center_circle_anchors_clear_the_inflated_bounding_box() {
    let shape = BlockShapeGeometry {
        id: "circle".into(),
        allocated: BlockAllocatedBounds {
            x: 40.0,
            y: 60.0,
            width: 80.0,
            height: 80.0,
        },
        boundary: BlockShapeBoundary::Circle {
            radius: 25.0,
            width_attribute: 50.0,
            height_attribute: 50.0,
        },
    };
    let margin = 2.0;
    let marker = BlockEdgeMarkerGeometry::from_kind(BaseEdgeMarkerKind::PointEnd).unwrap();
    let body = shape_box(&shape);
    let bounds = body.inflate(margin, margin);
    for (side, across) in [
        (Side::Top, 64.0),
        (Side::Right, 84.0),
        (Side::Bottom, 64.0),
        (Side::Left, 84.0),
    ] {
        let end = Terminal::new(&shape, body, side, None, margin, Some(across)).unwrap();
        let anchor = knot_point(end.anchor);
        let expected = match side {
            Side::Top => Point::new(across, bounds.y0.next_down()),
            Side::Right => Point::new(bounds.x1.next_up(), across),
            Side::Bottom => Point::new(across, bounds.y1.next_up()),
            Side::Left => Point::new(bounds.x0.next_down(), across),
        };
        assert_eq!(anchor, expected, "{side:?} anchor touches the padded box");
        assert!(Terminal::new(&shape, body, side, Some(marker), margin, Some(across)).is_none());
    }
}
