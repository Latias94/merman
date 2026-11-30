#![cfg(all(feature = "diagram-class", feature = "layout-shoal"))]

use kurbo::{Line, Point, Rect, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{ClassDiagramLayout, LayoutEdge, LayoutLabel, LayoutPoint};
use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};
use merman_render::{LayoutOptions, family};
use merman_render_core::graph_layout::{Axis, RoutePoint, Side};
use merman_render_core::route_paint::marker_bounds;
use merman_render_graph::class::class_canonical_marker;

fn render_class(source: &str, work_limit: usize) -> (ClassDiagramLayout, String) {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let policy = RenderResourcePolicy::trusted_native()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, work_limit)
        .unwrap();
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::headless_svg_defaults(),
        RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session()
            .unwrap(),
    )
    .unwrap();
    let layout = serde_json::from_value(
        artifact.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
    )
    .unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    (layout, svg.svg().to_owned())
}

fn class_diagram(body: &str, font: &str) -> (ClassDiagramLayout, String) {
    let source = format!(
        "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n  rankSpacing: 0\n  class: {{htmlLabels: false}}\n  themeVariables: {{fontFamily: {font}}}\n---\nclassDiagram\n{body}"
    );
    render_class(&source, 125_000)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect::from_center_size((x, y), (w, h))
}

fn label_rect(label: &LayoutLabel) -> Rect {
    rect(label.x, label.y, label.width, label.height)
}

fn point(p: &LayoutPoint) -> Point {
    Point::new(p.x, p.y)
}

fn axes(port: &LayoutPoint, axis: Axis) -> [f64; 2] {
    match axis {
        Axis::Horizontal => [port.x, port.y],
        Axis::Vertical => [port.y, port.x],
    }
}

fn hits(ink: Rect, edge: &LayoutEdge) -> bool {
    edge.points.windows(2).any(|pair| {
        let (start, end) = (point(&pair[0]), point(&pair[1]));
        ink.contains(start)
            || ink.contains(end)
            || ink
                .path_segments(0.0)
                .any(|side| !side.intersect_line(Line::new(start, end)).is_empty())
    })
}

#[test]
fn shoal_lollipops_share_the_attached_class_namespace() {
    let source = "direction LR\nnamespace Outer {\n  namespace Inner {\n    class A\n  }\n}\n\
                  A --() ProvidedInterface\nRequiredInterface ()-- A\nRootClass --() RootInterface\n";
    for font in ["Arial", "Georgia"] {
        let (layout, svg) = class_diagram(source, font);
        assert_eq!(layout.edges.len(), 3);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        for (index, owner, label) in [
            (0, "A", "ProvidedInterface"),
            (1, "A", "RequiredInterface"),
            (2, "RootClass", "RootInterface"),
        ] {
            let id = format!("interface{index}");
            let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
            let ink = rect(node.x, node.y, node.width, node.height);
            let edge = layout
                .edges
                .iter()
                .find(|edge| {
                    (edge.from == id && edge.to == owner) || (edge.to == id && edge.from == owner)
                })
                .unwrap();
            for namespace in &layout.clusters {
                let frame = rect(namespace.x, namespace.y, namespace.width, namespace.height);
                if owner == "A" {
                    assert!(
                        frame.contains_rect(ink),
                        "{font}: {id} must stay inside {}",
                        namespace.id
                    );
                    assert!(
                        edge.points
                            .iter()
                            .all(|p| frame.inflate(1e-6, 1e-6).contains(point(p)))
                    );
                } else {
                    assert_eq!(frame.intersect(ink).area(), 0.0);
                }
            }
            let interface = doc
                .descendants()
                .find(|element| {
                    element
                        .attribute("id")
                        .and_then(|id| id.rsplit_once('-'))
                        .is_some_and(|(_, suffix)| suffix == id)
                })
                .unwrap();
            let text = interface
                .descendants()
                .find(|element| element.has_tag_name("text"))
                .unwrap();
            assert_eq!(text.attribute("text-anchor"), Some("middle"));
            assert!(text.descendants().any(|node| node.text() == Some(label)));
        }
    }
}

const FOUR_RELATIONS: &str = "A \"up to eight\" --> \"from seven to twelve\" B\n\
    A \"zero or more\" o-- \"exactly one\" B\n\
    A \"at least five\" *-- \"at most nine\" B\n\
    A \"one or two\" ..> \"four or more\" B\n";

fn assert_terminal_lanes(
    layout: &ClassDiagramLayout,
    svg: &str,
    axis: Axis,
    marker_types: &[[i32; 2]],
    case: &str,
) {
    let [start_side, end_side] = match axis {
        Axis::Horizontal => [Side::Right, Side::Left],
        Axis::Vertical => [Side::Bottom, Side::Top],
    };
    let mut markers = Vec::new();
    for (edge, [start, end]) in layout.edges.iter().zip(marker_types.iter().copied()) {
        for (port, side, is_start, marker) in [
            (&edge.points[0], start_side, true, start),
            (edge.points.last().unwrap(), end_side, false, end),
        ] {
            let marker = class_canonical_marker(marker, is_start, true);
            if let Some(ink) = marker_bounds(RoutePoint::new(port.x, port.y, axis), side, marker) {
                markers.push(ink);
            }
        }
        let gap = axes(edge.points.last().unwrap(), axis)[0] - axes(&edge.points[0], axis)[0];
        let label_and_marker_depth = [
            (&edge.start_label_right, start, true),
            (&edge.end_label_left, end, false),
        ]
        .into_iter()
        .map(|(label, marker, is_start)| {
            let label = label.as_ref().expect("authored terminal label");
            let marker = class_canonical_marker(marker, is_start, true);
            let depth = match axis {
                Axis::Horizontal => label.width,
                Axis::Vertical => label.height,
            };
            marker.trim + marker.depth + depth
        })
        .sum::<f64>();
        assert!(
            gap >= label_and_marker_depth,
            "{case}: {} lacks rank space: {gap} vs {label_and_marker_depth}",
            edge.id
        );
    }
    let mut placed = Vec::new();
    for (index, edge) in layout.edges.iter().enumerate() {
        for label in [&edge.start_label_right, &edge.end_label_left] {
            let label = label.as_ref().expect("authored terminal label");
            let ink = label_rect(label);
            for node in &layout.nodes {
                let bounds = rect(node.x, node.y, node.width, node.height);
                assert_eq!(ink.intersect(bounds).area(), 0.0, "{case}: {}", node.id);
            }
            for namespace in &layout.clusters {
                let frame = rect(namespace.x, namespace.y, namespace.width, namespace.height);
                assert!(
                    frame.contains_rect(ink) || frame.intersect(ink).is_zero_area(),
                    "{case}: {ink:?} crosses {}",
                    namespace.id
                );
                assert!(
                    !ink.overlaps(label_rect(&namespace.title_label)),
                    "{case}: namespace title"
                );
            }
            for (peer, other_edge) in layout.edges.iter().enumerate() {
                if peer != index {
                    assert!(
                        !hits(ink.inflate(0.5, 0.5), other_edge),
                        "{case}: {} terminal crosses {}",
                        edge.id,
                        other_edge.id
                    );
                }
            }
            for previous in &placed {
                assert!(!ink.overlaps(*previous), "{case}: paired terminal ink");
            }
            for marker in &markers {
                assert!(
                    !ink.overlaps(*marker),
                    "{case}: terminal ink overlaps marker"
                );
            }
            placed.push(ink);
        }
    }
    for namespace in &layout.clusters {
        let title = label_rect(&namespace.title_label);
        assert!(
            layout.edges.iter().all(|edge| !hits(title, edge)),
            "{case}: {} title runway",
            namespace.id
        );
    }
    let doc = roxmltree::Document::parse(svg).unwrap();
    assert_eq!(
        doc.descendants()
            .filter(|node| node.attribute("class") == Some("edgeTerminals"))
            .count(),
        placed.len()
    );
}

const FOUR_MARKERS: [[i32; 2]; 4] = [[-1, 3], [0, -1], [2, -1], [-1, 3]];

fn assert_distinct_ordered_ports(edges: &[LayoutEdge], axis: Axis) {
    let mut contacts: Vec<_> = edges
        .iter()
        .map(|edge| {
            (
                axes(&edge.points[0], axis)[1],
                axes(edge.points.last().unwrap(), axis)[1],
            )
        })
        .collect();
    contacts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let pitch = merman_layout_shoal::Spacing::default().min_port_pitch - 1e-6;
    for pair in contacts.windows(2) {
        assert!(
            pair[1].0 - pair[0].0 >= pitch && pair[1].1 - pair[0].1 >= pitch,
            "{contacts:?}"
        );
    }
}

#[test]
fn shoal_class_budgets_both_faces_for_captionless_multiplicities() {
    let source = format!("direction TB\n{FOUR_RELATIONS}");
    for font in ["Arial", "Georgia"] {
        let (layout, svg) = class_diagram(&source, font);
        assert_eq!(layout.edges.len(), 4);
        assert_distinct_ordered_ports(&layout.edges, Axis::Vertical);
        assert_terminal_lanes(&layout, &svg, Axis::Vertical, &FOUR_MARKERS, font);
    }
}

#[test]
fn shoal_class_keeps_namespace_leads_and_multiplicities_clear() {
    let namespaces = "namespace World {\n  namespace LeftGroup {\n    class A\n  }\n\
                      namespace RightGroup {\n    class B\n  }\n}\n";
    for font in ["Arial", "Georgia"] {
        for (direction, axis) in [("TB", Axis::Vertical), ("LR", Axis::Horizontal)] {
            let (layout, svg) = class_diagram(
                &format!("direction {direction}\n{namespaces}{FOUR_RELATIONS}"),
                font,
            );
            assert_eq!(layout.clusters.len(), 3);
            assert_eq!(layout.edges.len(), 4);
            assert_distinct_ordered_ports(&layout.edges, axis);
            assert_terminal_lanes(
                &layout,
                &svg,
                axis,
                &FOUR_MARKERS,
                &format!("{font}/{direction}"),
            );
            for namespace in layout.clusters.iter().filter(|group| group.id != "World") {
                let sign = if namespace.id.ends_with("LeftGroup") {
                    1.0
                } else {
                    -1.0
                };
                let boundary = match axis {
                    Axis::Horizontal => namespace.x + sign * namespace.width / 2.0,
                    Axis::Vertical => namespace.y + sign * namespace.height / 2.0,
                };
                let mut stitches = layout
                    .edges
                    .iter()
                    .map(|edge| {
                        edge.points
                            .iter()
                            .map(|port| axes(port, axis))
                            .find(|[along, _]| (along - boundary).abs() <= 1e-6)
                            .unwrap_or_else(|| {
                                panic!(
                                    "{font}/{direction}: missing {} stitch for {}",
                                    namespace.id, edge.id
                                )
                            })[1]
                    })
                    .collect::<Vec<_>>();
                stitches.sort_by(f64::total_cmp);
                let pitch = merman_layout_shoal::Spacing::default().min_port_pitch;
                assert!(
                    stitches.windows(2).all(|p| p[1] - p[0] + 1e-6 >= pitch),
                    "{font}/{direction}: {} stitches {stitches:?}",
                    namespace.id
                );
            }
        }
    }
}

#[test]
fn shoal_class_separates_parallel_namespace_entrances_past_the_title() {
    let source = "direction TB\nnamespace World {\n  namespace LeftGroup {\n    class A\n  }\n}\n\
    Before \"source one\" --> \"target one\" A\n\
    Before \"source two\" --> \"target two\" A\n\
    Before \"source three\" --> \"target three\" A\n";
    for font in ["Arial", "Georgia"] {
        let (layout, svg) = class_diagram(source, font);
        assert_eq!(layout.clusters.len(), 2);
        assert_eq!(layout.edges.len(), 3);
        assert_distinct_ordered_ports(&layout.edges, Axis::Vertical);
        assert_terminal_lanes(&layout, &svg, Axis::Vertical, &[[-1, 3]; 3], font);
    }
}

#[test]
fn shoal_class_dense_fans_fit_the_single_solve_work_budget() {
    let fixture = include_str!("../../merman/benches/fixtures/class_large.mmd");
    let source = format!("---\nconfig:\n  layout: shoal\n---\n{fixture}");
    // The original second routing pass raised the minimum from 200,997 to 347,093 units.
    let (layout, _) = render_class(&source, 240_000);
    assert_eq!((layout.nodes.len(), layout.edges.len()), (32, 47));
    assert!(
        layout
            .edges
            .iter()
            .any(|edge| edge.end_label_left.is_some())
    );
}

#[test]
fn shoal_class_recovers_when_presizing_closes_a_namespace_corridor() {
    let source = r#"---
config:
  layout: shoal
  htmlLabels: false
  class: {htmlLabels: false}
---
classDiagram
direction TB
namespace LeftSide {
}
namespace RightSide {
  class D
  class F
}
namespace ExtraSide {
  class A
  class G
  class H
}
A "several items" --> "up to four remaining records" H
A "only active subscriptions" ..> "only active subscriptions" F
A "1" ..> "up to four remaining records" E
A "several items" --> "only active subscriptions" G
A "several items" --> "1" C
G "up to four remaining records" o-- "several items" F
C "only active subscriptions" *-- "several items" H
H "1" ..> "0..*" F
D "0..*" --> "0..*" C
B "up to four remaining records" --> "only active subscriptions" E
"#;
    let (layout, _) = render_class(source, 240_000);
    assert_eq!(layout.edges.len(), 10);
}

#[test]
fn shoal_class_sparse_multiplicities_keep_measured_boxes() {
    for direction in ["TB", "BT", "LR", "RL"] {
        let labeled = format!("direction {direction}\nA \"0..1\" --> \"*\" B\nB --> C\n");
        let plain = format!("direction {direction}\nA --> B\nB --> C\n");
        let measure = |body| {
            let (layout, _) = class_diagram(body, "Georgia");
            layout
                .nodes
                .iter()
                .map(|node| (node.width, node.height))
                .collect::<Vec<_>>()
        };
        assert_eq!(measure(&labeled), measure(&plain), "{direction}");
    }
}
