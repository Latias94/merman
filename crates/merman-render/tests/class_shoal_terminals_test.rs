#![cfg(all(feature = "diagram-class", feature = "layout-shoal"))]

use kurbo::{BezPath, Line, Point, Rect, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{ClassDiagramLayout, LayoutEdge, LayoutLabel, LayoutPoint};
use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_render_core::graph_layout::{Axis, RoutePoint, Side};
use merman_render_core::route_paint::marker_bounds;
use merman_render_graph::class::class_canonical_marker;
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

fn render_class(source: &str, work_limit: usize) -> (ClassDiagramLayout, String) {
    render_class_with_theme(source, work_limit, None)
}

fn render_class_with_theme(
    source: &str,
    work_limit: usize,
    theme: Option<NativeTheme>,
) -> (ClassDiagramLayout, String) {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let policy = RenderResourcePolicy::trusted_native()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, work_limit)
        .unwrap();
    let environment = RenderEnvironment::deterministic().with_resource_policy(policy);
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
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
fn studio_class_compacts_empty_compartments_in_html_and_svg() {
    use kurbo::PathEl;

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/G07_class_all8arrows_generics_rl.mmd"
    );
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let render = |source: &str| {
        render_class_with_theme(source, 1_000_000, Some(NativeTheme::new(studio.clone())))
    };
    let read_card = |document: &roxmltree::Document<'_>, id: &str| {
        let prefix = format!("-classId-{id}-");
        let owner = document
            .descendants()
            .find(|node| node.attribute("id").is_some_and(|id| id.contains(&prefix)))
            .unwrap();
        let shell = owner
            .descendants()
            .find(|node| node.attribute("class") == Some("class-native-box"))
            .unwrap();
        let height = shell.attribute("height").unwrap().parse::<f64>().unwrap();
        let dividers: Vec<_> = owner
            .children()
            .filter(|node| {
                node.attribute("class").is_some_and(|classes| {
                    classes.split_whitespace().any(|class| class == "divider")
                })
            })
            .map(|node| {
                let path =
                    BezPath::from_svg(node.first_element_child().unwrap().attribute("d").unwrap())
                        .unwrap();
                match path.elements()[0] {
                    PathEl::MoveTo(at) => at.y,
                    _ => panic!("expected a divider path"),
                }
            })
            .collect();
        (height, dividers)
    };
    for html in [true, false] {
        let source = source.replace(
            "  layout: shoal",
            &format!("  layout: shoal\n  htmlLabels: {html}"),
        );
        let (layout, svg) = render(&source);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let (height, dividers) = read_card(&doc, "EmptyBox");
        assert!(height <= 54.0, "html={html}, height={height}");
        assert_eq!(
            height,
            layout
                .nodes
                .iter()
                .find(|node| node.id == "EmptyBox")
                .unwrap()
                .height
        );
        assert!((dividers[1] - dividers[0] - 10.0).abs() < 1e-6);
        assert!((height / 2.0 - dividers[1] - 10.0).abs() < 1e-6);

        let (_, dividers) = read_card(&doc, "Repository");
        assert!((dividers[1] - dividers[0] - 10.0).abs() < 1e-6);
        let (height, dividers) = read_card(&doc, "BaseService");
        assert!((height / 2.0 - dividers[1] - 10.0).abs() < 1e-6);

        let authored = source.replace("  layout: shoal", "  layout: shoal\n  class: {padding: 12}");
        let (_, svg) = render(&authored);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let (height, _) = read_card(&doc, "EmptyBox");
        assert!(height > 70.0, "explicit padding: {height}");

        let hidden = source.replace(
            "  layout: shoal",
            "  layout: shoal\n  class: {hideEmptyMembersBox: true}",
        );
        let (_, svg) = render(&hidden);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        assert!(read_card(&doc, "EmptyBox").1.is_empty());
    }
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
fn shoal_class_ports_and_multiplicities_clear_the_authored_relation_stroke() {
    let source = r#"---
config:
  layout: shoal
  look: classic
  htmlLabels: false
  themeVariables: {strokeWidth: 12px}
---
classDiagram
direction LR
A "1" -- "1" B
A "2" -- "2" B
A "3" -- "3" B
"#;
    let (layout, svg) = render_class(source, 125_000);
    assert!(svg.contains(".relation{") && svg.contains("stroke-width:12px;fill:none;"));
    assert_eq!(layout.edges.len(), 3);
    let mut ports = layout
        .edges
        .iter()
        .map(|edge| edge.points.first().unwrap().y)
        .collect::<Vec<_>>();
    ports.sort_unstable_by(f64::total_cmp);
    for pair in ports.windows(2) {
        assert!(pair[1] - pair[0] >= 12.0 - 1e-6, "{ports:?}");
    }
    for edge in &layout.edges {
        let label = edge
            .start_label_right
            .as_ref()
            .expect("source multiplicity");
        let shaft_clearance_box = label_rect(label).inflate(6.0 - 1e-6, 6.0 - 1e-6);
        assert!(
            layout
                .edges
                .iter()
                .all(|shaft| !hits(shaft_clearance_box, shaft)),
            "{} multiplicity overlaps a 12 px shaft",
            edge.id
        );
    }
}

#[test]
fn shoal_class_absolute_relation_widths_share_ports_fit_width_and_viewbox() {
    use merman_render::LayoutAdaptation;

    let prepare = |stroke| {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n  themeVariables: {{strokeWidth: {stroke}}}\n---\n\
             classDiagram\ndirection LR\nA -- B\nA -- B\nA -- B\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let options = LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(340.0, 600.0);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &options, session).unwrap();
        let layout =
            artifact.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"]["edges"].clone();
        let actual_width = artifact.layout_adaptation().unwrap().actual_width();
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        (
            layout,
            actual_width,
            doc.root_element().attribute("viewBox").unwrap().to_owned(),
        )
    };

    for (absolute, pixels) in [("18pt", "24px"), ("24pt", "32px"), ("1in", "96px")] {
        let with_absolute = prepare(absolute);
        let with_pixels = prepare(pixels);
        assert_eq!(with_absolute.0.as_array().unwrap().len(), 3);
        assert_eq!(with_absolute, with_pixels, "{absolute} / {pixels}");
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
fn shoal_class_widens_only_tight_port_gaps_inside_the_namespace() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S114_class_lollipop_hub5_dark.mmd"
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Tokyo, Some(Appearance::Dark))
        .unwrap();
    let (layout, _) = render_class_with_theme(source, 125_000, Some(NativeTheme::new(theme)));
    let group = layout
        .clusters
        .iter()
        .find(|group| group.id == "Core-namespace")
        .unwrap();
    assert_eq!(group.title, "Core");
    let exit = group.y + group.height / 2.0;
    let mut fan: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.from == "Order")
        .collect();
    assert_eq!(fan.len(), 5);
    fan.sort_unstable_by(|a, b| a.points[0].x.total_cmp(&b.points[0].x));
    let pitch = merman_layout_shoal::Spacing::default().port_pitch;
    assert!(
        fan.windows(2)
            .all(|pair| pair[1].points[0].x - pair[0].points[0].x >= pitch - 1e-6)
    );
    for edge in fan {
        let tip = edge.points.first().unwrap();
        assert!(edge.start_label_right.is_some() && edge.end_label_left.is_some());
        assert!(
            edge.points.iter().any(|p| (p.y - exit).abs() < 1e-6),
            "{} must cross the bottom of Core",
            edge.id
        );
        assert!(
            edge.points
                .iter()
                .filter(|p| p.y <= exit + 1e-6)
                .all(|p| (p.x - tip.x).abs() < 1e-6 && p.y >= tip.y - 1e-6),
            "{} must leave Core without doubling back: {:?}",
            edge.id,
            edge.points
        );
    }
}

#[test]
fn shoal_class_svg_heading_stays_at_the_top_of_an_enlarged_face() {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for direction in ["LR", "RL"] {
        let render = |relations: &str| {
            let source = format!(
                "---\nconfig:\n  layout: shoal\n  look: neo\n  htmlLabels: false\n  class: {{htmlLabels: false}}\n---\nclassDiagram\ndirection {direction}\nclass A {{\n  +UUID id\n  +fetch() Item\n}}\n{relations}"
            );
            let (layout, svg) =
                render_class_with_theme(&source, 125_000, Some(NativeTheme::new(theme.clone())));
            let height = layout
                .nodes
                .iter()
                .find(|node| node.id == "A")
                .unwrap()
                .height;
            let parsed = roxmltree::Document::parse(&svg).unwrap();
            let heading = parsed
                .descendants()
                .find(|node| {
                    node.attribute("class") == Some("class-native-header")
                        && node.ancestors().any(|parent| {
                            parent
                                .attribute("id")
                                .is_some_and(|id| id.ends_with("-classId-A-0"))
                        })
                })
                .unwrap();
            let bounds = BezPath::from_svg(heading.attribute("d").unwrap())
                .unwrap()
                .bounding_box();
            (height, bounds.height(), bounds.y0 + height / 2.0)
        };
        let base = render("A --> B\n");
        let dense = render(&"A \"1\" --> \"1\" B\n".repeat(12));
        assert!(dense.0 > base.0 + 16.0, "{direction}: {base:?} {dense:?}");
        assert!(
            (dense.1 - base.1).abs() < 1e-6,
            "{direction}: {base:?} {dense:?}"
        );
        assert!(
            (dense.2 - base.2).abs() < 1e-6,
            "{direction}: {base:?} {dense:?}"
        );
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
    let (layout, svg) = render_class(source, 240_000);
    assert_eq!(layout.edges.len(), 10);
    assert!(layout.edges.iter().all(|edge| {
        [
            edge.start_label_right.as_ref(),
            edge.end_label_left.as_ref(),
        ]
        .into_iter()
        .all(|label| label.is_some_and(|label| label_rect(label).is_finite()))
    }));
    let parsed = roxmltree::Document::parse(&svg).unwrap();
    assert_eq!(
        parsed
            .descendants()
            .filter(|node| node.attribute("class") == Some("edgeTerminals"))
            .count(),
        20
    );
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
