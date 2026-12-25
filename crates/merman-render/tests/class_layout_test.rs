use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::model::ClassDiagramLayout;
use std::path::PathBuf;

const CLASS_LAYOUT_BACKENDS: &[&str] = &[
    #[cfg(feature = "layout-dagre")]
    "dagre",
    #[cfg(feature = "layout-elk")]
    "elk",
    #[cfg(feature = "layout-grid")]
    "grid",
    #[cfg(feature = "layout-layered")]
    "layered",
    #[cfg(feature = "layout-shoal")]
    "shoal",
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn parse_class(text: &str) -> PresentationDiagram {
    MermaidEngine::new()
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation()
}

#[cfg(all(feature = "diagram-class", not(feature = "layout-dagre")))]
#[test]
fn class_without_dagre_reports_the_missing_layout_capability() {
    use merman_render::{DiagramFamilyId, RenderCapability};

    let parsed = parse_class(
        "---\nconfig: {layout: dagre}\n---\n\
         classDiagram\nA --> B\n",
    );
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let plan = family::plan_render(&parsed, &session).unwrap();
    assert_eq!(plan.family_id(), DiagramFamilyId::CLASS);
    assert_eq!(
        plan.required_capabilities(),
        [RenderCapability::LayoutDagre]
    );
    assert_eq!(plan.missing_capabilities(), [RenderCapability::LayoutDagre]);
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_preserves_a_class_sharing_its_name_with_a_namespace() {
    use kurbo::Rect;

    for (body, belongs_to_core) in [
        ("namespace Core {\n  class Core\n}\n", true),
        ("class Core\nnamespace Core {\n  class Member\n}\n", false),
    ] {
        let parsed = parse_class(&format!(
            "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\nclassDiagram\n{body}"
        ));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout: ClassDiagramLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
        )
        .unwrap();
        let [namespace] = layout.clusters.as_slice() else {
            panic!("expected one namespace")
        };
        let class = layout.nodes.iter().find(|node| node.id == "Core").unwrap();
        assert_eq!(namespace.id, "Core-namespace");
        assert_eq!(namespace.title, "Core");
        assert_eq!(layout.nodes.len(), if belongs_to_core { 1 } else { 2 });
        let (x0, y0, x1, y1) = rect_from_cluster(namespace);
        let frame = Rect::new(x0, y0, x1, y1);
        let (x0, y0, x1, y1) = rect_from_node(class);
        let leaf = Rect::new(x0, y0, x1, y1);
        if belongs_to_core {
            assert!(frame.contains_rect(leaf));
        } else {
            assert!(frame.intersect(leaf).is_zero_area());
            let member = layout
                .nodes
                .iter()
                .find(|node| node.id == "Member")
                .unwrap();
            assert!(rect_contains(
                rect_from_cluster(namespace),
                rect_from_node(member),
                1e-6
            ));
        }
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        let class_dom_id = class_model(&parsed).class("Core").unwrap().dom_id;
        let root_id = doc.root_element().attribute("id").unwrap();
        for id in [
            format!("{root_id}-{class_dom_id}"),
            format!("{root_id}-Core-namespace"),
        ] {
            assert_eq!(
                doc.descendants()
                    .filter(|node| node.attribute("id") == Some(id.as_str()))
                    .count(),
                1,
                "{id}"
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_reports_the_solved_namespace_direction_after_a_width_turn() {
    use merman_render::LayoutAdaptation;

    let parsed = parse_class(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
         classDiagram\ndirection LR\nnamespace Scope {\n  class A\n  class B\n  class C\n  class D\n}\n\
         A --> B\nB --> C\nC --> D\n",
    );
    let environment = RenderEnvironment::deterministic();
    let options = LayoutOptions::headless_svg_defaults();
    for (options, direction) in [
        (options.clone(), "LR"),
        (
            options
                .with_adaptation(LayoutAdaptation::FitWidth)
                .with_container_size(260.0, 900.0),
            "TB",
        ),
    ] {
        let artifact =
            family::prepare(&parsed, &options, environment.begin_session().unwrap()).unwrap();
        let layout: ClassDiagramLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
        )
        .unwrap();
        assert_eq!(layout.clusters[0].effective_dir, direction);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_keeps_a_member_class_and_the_same_named_root_namespace_separate() {
    use kurbo::Rect;

    let source = "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
                  classDiagram\nnamespace A {\n  class B\n}\nnamespace B {\n  class D\n}\n";
    for (relations, edge_count) in [("", 0), ("B --> D : calls\nD ..> B : returns\n", 2)] {
        let parsed = parse_class(&format!("{source}{relations}"));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout: ClassDiagramLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
        )
        .unwrap();
        assert_eq!((layout.nodes.len(), layout.clusters.len()), (2, 2));
        assert_eq!(layout.edges.len(), edge_count);
        let frame = |id| {
            let cluster = layout
                .clusters
                .iter()
                .find(|cluster| cluster.id == id)
                .unwrap();
            let (x0, y0, x1, y1) = rect_from_cluster(cluster);
            Rect::new(x0, y0, x1, y1)
        };
        let leaf = |id| {
            let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
            let (x0, y0, x1, y1) = rect_from_node(node);
            Rect::new(x0, y0, x1, y1)
        };
        assert!(frame("A").intersect(frame("B-namespace")).is_zero_area());
        assert!(frame("A").contains_rect(leaf("B")));
        assert!(frame("B-namespace").contains_rect(leaf("D")));
        for (edge, (from, to)) in layout.edges.iter().zip([("B", "D"), ("D", "B")]) {
            assert_eq!((edge.from.as_str(), edge.to.as_str()), (from, to));
            assert!(edge.from_cluster.is_none() && edge.to_cluster.is_none());
            for (id, point) in [(from, &edge.points[0]), (to, edge.points.last().unwrap())] {
                assert!(leaf(id).inflate(1e-6, 1e-6).contains((point.x, point.y)));
            }
            assert!(edge.label.is_some());
        }
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let doc = roxmltree::Document::parse(svg.svg()).unwrap();
        assert_eq!(
            doc.descendants()
                .filter(|node| node.attribute("data-edge") == Some("true"))
                .count(),
            edge_count
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_namespace_id_stays_unique_when_it_matches_a_class_dom_id() {
    let parsed = parse_class(
        "---\nconfig: {layout: shoal, htmlLabels: false}\n---\n\
         classDiagram\nclass Core\nnamespace Core {\n  class Member\n}\n\
         namespace classId-Core-0 {\n  class Other\n}\n",
    );
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let rebasing = RenderEnvironment::deterministic().begin_session().unwrap();
    let svg = merman_render::svg::rebase_svg_ids(svg.svg(), "rebased", &rebasing).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let mut ids = std::collections::HashSet::new();
    for id in doc.descendants().filter_map(|node| node.attribute("id")) {
        assert!(ids.insert(id), "duplicate {id}");
    }
    let root_id = doc.root_element().attribute("id").unwrap();
    let class_id = format!("{root_id}-classId-Core-0");
    assert!(ids.contains(class_id.as_str()));
    let namespace = doc
        .descendants()
        .find(|node| node.attribute("data-id") == Some("classId-Core-0"))
        .unwrap();
    assert_ne!(namespace.attribute("id"), Some(class_id.as_str()));
}

#[test]
fn class_accessibility_ids_are_reserved_before_namespace_ids() {
    use merman_render::svg::{SvgRenderOptions, rebase_svg_ids};
    use std::collections::HashSet;

    for &backend in CLASS_LAYOUT_BACKENDS {
        let parsed = parse_class(&format!(
            "---\nconfig: {{layout: {backend}, htmlLabels: false}}\n---\n\
             classDiagram\naccTitle: Accounts\naccDescr: Customer records\n\
             namespace title-chart {{\n  class Customer\n}}\n\
             namespace desc-chart {{\n  class Record\n}}\n\
             Customer --> Record\n"
        ));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(
                &SvgRenderOptions {
                    diagram_id: Some("chart".into()),
                    ..Default::default()
                },
                &Default::default(),
            )
            .unwrap();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let rebased = rebase_svg_ids(rendered.svg(), "rebased", &session).unwrap();
        for svg in [rendered.svg(), rebased.as_str()] {
            let doc = roxmltree::Document::parse(svg).unwrap();
            let root = doc.root_element();
            let mut ids = HashSet::new();
            assert!(
                doc.descendants()
                    .filter_map(|node| node.attribute("id"))
                    .all(|id| ids.insert(id)),
                "{backend}"
            );
            for (attribute, tag, text) in [
                ("aria-labelledby", "title", "Accounts"),
                ("aria-describedby", "desc", "Customer records"),
            ] {
                let target = root.attribute(attribute).unwrap();
                let element = root
                    .children()
                    .find(|node| node.attribute("id") == Some(target))
                    .unwrap();
                assert!(element.has_tag_name(tag), "{backend}: {target}");
                assert_eq!(element.text(), Some(text));
            }
            for id in ["title-chart", "desc-chart"] {
                assert!(doc.descendants().any(|node| {
                    node.attribute("class") == Some("cluster undefined")
                        && node.attribute("data-id") == Some(id)
                }));
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
fn namespace_inheritance_stress_layout() -> ClassDiagramLayout {
    use merman_render::theme::{Appearance, NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let parsed = parse_class(include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S97_class_massive_inheritance_generics_handdrawn.mmd"
    ));
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let geometry = artifact.layout_geometry_json().unwrap();
    serde_json::from_value(geometry["layout"]["ClassDiagramV2"].clone()).unwrap()
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_sibling_inheritance_keeps_its_order_through_namespace_entry() {
    let layout = namespace_inheritance_stress_layout();
    let mut siblings: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| {
            edge.to == "Account"
                && matches!(edge.from.as_str(), "Entity" | "Auditable" | "Cacheable")
        })
        .collect();
    siblings.sort_by(|a, b| a.points[0].x.total_cmp(&b.points[0].x));
    assert_eq!(siblings.len(), 3);
    let span_at = |edge: &merman_render::model::LayoutEdge, y| {
        let mut span = [f64::INFINITY, f64::NEG_INFINITY];
        for points in edge.points.windows(2) {
            let (a, b) = (&points[0], &points[1]);
            if y < a.y.min(b.y) || y > a.y.max(b.y) {
                continue;
            }
            let [left, right] = if a.y == b.y {
                [a.x.min(b.x), a.x.max(b.x)]
            } else {
                let x = a.x + (b.x - a.x) * ((y - a.y) / (b.y - a.y));
                [x, x]
            };
            span[0] = span[0].min(left);
            span[1] = span[1].max(right);
        }
        span
    };
    let namespace = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "Runtime")
        .unwrap();
    let title = &namespace.title_label;
    assert!((title.x - namespace.x).abs() > 1e-6);
    for edge in &siblings {
        let [left, right] = span_at(edge, title.y);
        assert!(left <= right);
        assert!(
            right <= title.x - title.width / 2.0 || left >= title.x + title.width / 2.0,
            "{} crosses the Runtime title at y={}",
            edge.id,
            title.y
        );
    }
    let pitch = merman_layout_shoal::Spacing::default().min_port_pitch;
    for siblings in siblings.windows(2) {
        let (left, right) = (siblings[0], siblings[1]);
        for y in left.points.iter().chain(&right.points).map(|point| point.y) {
            let gap = span_at(right, y)[0] - span_at(left, y)[1];
            assert!(
                gap >= pitch - 1e-6,
                "{} and {}: gap {gap} at {y}",
                left.id,
                right.id
            );
        }
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_self_loop_cardinalities_stay_outside_the_return_leg() {
    use kurbo::{Point, Rect};

    let layout = namespace_inheritance_stress_layout();
    let loops: Vec<_> = layout
        .edges
        .iter()
        .filter(|edge| edge.from == edge.to)
        .collect();
    assert_eq!(loops.len(), 3);
    for edge in loops {
        let start = Point::new(edge.points[0].x, edge.points[0].y);
        let last = edge.points.last().unwrap();
        let end = Point::new(last.x, last.y);
        assert_ne!(start, end);
        for (label, port, peer) in [
            (&edge.start_label_right, start, end),
            (&edge.end_label_left, end, start),
        ] {
            let label = label.as_ref().expect("authored loop cardinality");
            let text = Rect::from_center_size((label.x, label.y), (label.width, label.height));
            let toward_peer = (peer - port).normalize();
            for corner in [
                Point::new(text.x0, text.y0),
                Point::new(text.x1, text.y0),
                Point::new(text.x0, text.y1),
                Point::new(text.x1, text.y1),
            ] {
                assert!(
                    (corner - port).dot(toward_peer) <= 1e-6,
                    "{} cardinality {text:?} lies between its contacts {start:?} and {end:?}",
                    edge.id
                );
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_preserves_nested_namespaces_and_both_terminal_labels() {
    let source = "\
---
config:
  layout: shoal
  htmlLabels: false
  class:
    hierarchicalNamespaces: true
---
classDiagram
  direction TB
  namespace Trading {
    namespace Bookkeeping {
      class Account
      class Ledger
    }
  }
  class Journal
  Account \"1\" *-- \"many\" Ledger : postings
  Journal --|> Ledger : records
";
    let parsed = parse_class(source);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let plan = family::plan_render(&parsed, &session).unwrap();
    assert_eq!(
        plan.required_capabilities(),
        [merman_render::RenderCapability::LayoutShoal]
    );
    let prepared = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("Shoal Class layout");
    let product = prepared.layout_json().unwrap();
    let layout: ClassDiagramLayout =
        serde_json::from_value(product["layout"]["ClassDiagramV2"].clone()).unwrap();
    assert_eq!(
        (
            layout.nodes.len(),
            layout.clusters.len(),
            layout.edges.len()
        ),
        (3, 2, 2)
    );
    let ledger = layout
        .nodes
        .iter()
        .find(|node| node.id == "Ledger")
        .unwrap();
    let outer = layout
        .clusters
        .iter()
        .find(|cluster| cluster.title == "Trading")
        .unwrap();
    let inner = layout
        .clusters
        .iter()
        .find(|cluster| cluster.title == "Bookkeeping")
        .unwrap();
    let (ix0, iy0, ix1, iy1) = rect_from_cluster(inner);
    let (ox0, oy0, ox1, oy1) = rect_from_cluster(outer);
    assert!(ix0 > ox0 && iy0 > oy0 && ix1 < ox1 && iy1 < oy1);
    let entry = layout
        .edges
        .iter()
        .find(|edge| edge.from == "Journal")
        .unwrap();
    for (namespace, top) in [(outer, oy0), (inner, iy0)] {
        assert!(
            entry
                .points
                .iter()
                .any(|point| (point.y - top).abs() < 1e-6)
        );
        assert!((namespace.title_label.x - namespace.x).abs() < 1e-6);
    }
    let (lx0, ly0, lx1, ly1) = rect_from_node(ledger);
    assert!(lx0 > ix0 && ly0 > iy0 && lx1 < ix1 && ly1 < iy1);
    let cardinalities = layout
        .edges
        .iter()
        .find(|edge| edge.from == "Account")
        .unwrap();
    assert!(cardinalities.start_label_right.is_some() && cardinalities.end_label_left.is_some());
    let svg = prepared
        .render_svg(&Default::default(), &Default::default())
        .expect("Shoal Class SVG");
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    let shafts: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-et") == Some("edge"))
        .collect();
    assert_eq!(shafts.len(), 2);
    let has_composition = |path: roxmltree::Node<'_, '_>| {
        path.attribute("marker-start")
            .is_some_and(|marker| marker.contains("compositionStart"))
    };
    assert!(shafts.iter().copied().any(|path| {
        has_composition(path)
            || path.next_sibling_element().is_some_and(|carrier| {
                carrier.has_tag_name("path")
                    && carrier.attribute("stroke") == Some("none")
                    && carrier.attribute("d") == path.attribute("d")
                    && has_composition(carrier)
            })
    }));
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_multiplicity_stays_with_its_own_arrow_on_a_busy_face() {
    use kurbo::{Line, ParamCurveNearest, Point, Rect};
    use merman_render::theme::{Appearance, NativeTheme};
    use merman_render_graph::class::class_native_canonical_marker;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let source = r#"---
config:
  layout: shoal
  look: neo
  htmlLabels: false
  class:
    htmlLabels: false
---
classDiagram
direction LR
namespace Platform {
  namespace Persistence {
    class Repository~K, V~ {
      <<interface>>
      +Map~String, List~Int~~ cache
      +findById(K id) Optional~V~
      +saveAll(List~V~ batch) Map~K, Boolean~
    }
    class PostgresRepo {
      -ConnectionPool pool
      +execute(String sql) ResultSet~Row~
    }
  }
  namespace Domain {
    class OrderService {
      +Map~String, List~OrderItem~~ index
      +placeOrder(Order req) Receipt
    }
    class AuditLogger {
      <<abstract>>
      +record(Event~Map~String, String~~ ev) void
    }
  }
}
class Gateway {
  +dispatch(Request req) Response
}
Repository <|.. PostgresRepo : implements
OrderService "1" --> "1..*" Repository : reads
OrderService "1" <-- "0..*" Repository : notifies
OrderService *-- AuditLogger : owns
OrderService ..> AuditLogger : emits
OrderService --> OrderService : retries
Gateway --> OrderService : routes
Gateway ..> PostgresRepo : healthcheck
"#;
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    for look in ["neo", "handDrawn"] {
        let parsed = parse_class(&source.replace("look: neo", &format!("look: {look}")));
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let prepared =
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
        let projection = prepared.layout_json().unwrap();
        let layout: ClassDiagramLayout =
            serde_json::from_value(projection["layout"]["ClassDiagramV2"].clone()).unwrap();
        let reads = &layout.edges[1];
        let notifies = &layout.edges[2];
        let owns = &layout.edges[3];
        let label = notifies.start_label_right.as_ref().unwrap();
        let port = &notifies.points[0];
        let along = label.x - port.x;
        assert!(
            (16.0 - 1e-6..=24.0 + 1e-6).contains(&along),
            "{look}: {label:?} at {port:?}"
        );

        let center = Point::new(label.x, label.y);
        let ink = Rect::from_center_size(center, (label.width, label.height));
        let own_distance = (center.y - port.y).abs();
        assert!(own_distance > label.height / 2.0);
        for edge in [reads, owns] {
            let distance = edge
                .points
                .windows(2)
                .map(|pair| {
                    let line = Line::new((pair[0].x, pair[0].y), (pair[1].x, pair[1].y));
                    line.nearest(center, 0.0).distance_sq.sqrt()
                })
                .fold(f64::INFINITY, f64::min);
            assert!(
                distance > own_distance,
                "{look}: {label:?} is closer to {}",
                edge.id
            );
        }
        let composition = class_native_canonical_marker(2, true, look == "neo");
        let contact = &owns.points[0];
        let diamond = Rect::new(
            contact.x,
            contact.y - composition.width / 2.0,
            contact.x + composition.trim + composition.depth,
            contact.y + composition.width / 2.0,
        );
        assert_eq!(ink.intersect(diamond).area(), 0.0);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_keeps_six_parallel_cardinalities_near_their_ports() {
    use kurbo::{Point, Rect};
    use merman_render::theme::{Appearance, NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let parsed = parse_class(
        r#"---
config:
  layout: shoal
  htmlLabels: false
  class:
    htmlLabels: false
---
classDiagram
direction LR
class OrderEngine {
  +submit(Order o) void
  +cancel(UUID id) void
}
class PaymentGateway {
  +authorize(Money m) AuthToken
  +capture(AuthToken t) Receipt
  +refund(Receipt r) void
}
class BaseGateway {
  <<abstract>>
  +health() Status
}
BaseGateway <|-- PaymentGateway
OrderEngine "1" --> "0..1" PaymentGateway : authorize
OrderEngine "1" --> "0..*" PaymentGateway : capture
OrderEngine "1" ..> "0..*" PaymentGateway : refund
OrderEngine "0..*" <-- "1" PaymentGateway : webhook
OrderEngine "1" *-- "1" PaymentGateway : circuitBreaker
OrderEngine "1" o-- "0..*" PaymentGateway : fallbackPool
"#,
    );
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("Shoal Class layout");
    let projection = artifact.layout_json().unwrap();
    let layout: ClassDiagramLayout =
        serde_json::from_value(projection["layout"]["ClassDiagramV2"].clone()).unwrap();
    let mut terminals = 0;
    for edge in layout
        .edges
        .iter()
        .filter(|edge| edge.from == "OrderEngine")
    {
        let point = |p: &merman_render::model::LayoutPoint| Point::new(p.x, p.y);
        let start = point(&edge.points[0]);
        let end = point(edge.points.last().unwrap());
        let limit = (0.35 * start.distance(end)).min(56.0);
        for (label, contact) in [
            (&edge.start_label_right, start),
            (&edge.end_label_left, end),
        ] {
            let label = label.as_ref().expect("authored cardinality");
            let center = Point::new(label.x, label.y);
            assert!(
                center.distance(contact) <= limit + 1e-6,
                "{}: {center:?} vs {contact:?}",
                edge.id
            );
            let ink = Rect::from_center_size(center, (label.width, label.height));
            for node in &layout.nodes {
                let bounds = Rect::from_center_size((node.x, node.y), (node.width, node.height));
                assert!(
                    ink.intersect(bounds).area() <= 1e-6,
                    "{}: {}",
                    edge.id,
                    node.id
                );
            }
            terminals += 1;
        }
    }
    assert_eq!(terminals, 12);
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .expect("Shoal Class SVG");
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    assert_eq!(
        document
            .descendants()
            .filter(|node| node.attribute("class") == Some("edgeTerminals"))
            .count(),
        terminals,
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_class_spreads_four_labelled_routes_over_both_facing_sides() {
    let parsed = parse_class(
        r#"---
config:
  layout: shoal
  theme: forest
  htmlLabels: false
  class:
    htmlLabels: false
---
classDiagram
direction BT
class Alpha~T~ {
  <<interface>>
  +Map~String, List~Int~~ items
  +merge(Map~String, T~ other) Alpha~T~
}
class Beta~U~ {
  <<abstract>>
  -List~Map~String, U~~ history
  +sync() void
}
Alpha --> Beta : edge 1 primary
Alpha <-- Beta : edge 2 reverse
Alpha *-- Beta : edge 3 compose
Alpha ..> Beta : edge 4 depend
Alpha --> Alpha : self loop A
Beta --> Beta : self loop B
note for Alpha "Generics & 4 parallel edges"
"#,
    );
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
    let projection = artifact.layout_json().unwrap();
    let layout: ClassDiagramLayout =
        serde_json::from_value(projection["layout"]["ClassDiagramV2"].clone()).unwrap();
    let mut pairs = layout
        .edges
        .iter()
        .filter(|edge| edge.from == "Alpha" && edge.to == "Beta")
        .map(|edge| (edge.points[0].x, edge.points.last().unwrap().x))
        .collect::<Vec<_>>();
    assert_eq!(pairs.len(), 4);
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert!(
        pairs
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1)
    );
    let [span_a, span_b] = [pairs[3].0 - pairs[0].0, pairs[3].1 - pairs[0].1];
    for (id, span) in [("Alpha", span_a), ("Beta", span_b)] {
        let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
        let usable = node.width - 16.0;
        assert!(
            (usable * 0.60 - 1e-6..=usable * 0.75 + 1e-6).contains(&span),
            "{id}: {span} of {usable}"
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_note_padding_expands_each_side_in_both_label_modes() {
    for layout in ["dagre", "elk"]
        .into_iter()
        .filter(|layout| *layout != "elk" || cfg!(feature = "layout-elk"))
    {
        for html in [false, true] {
            let note_size = |padding: f64| {
                let source = format!(
                    "---\nconfig:\n  layout: {layout}\n  htmlLabels: {html}\n  class:\n    padding: {padding}\n---\nclassDiagram\nnote \"Retry on failure\"\n"
                );
                let (layout, _) = layout_class_text(&source);
                let note = layout.nodes.iter().find(|node| node.id == "note0").unwrap();
                (note.width, note.height)
            };
            let (width, height) = note_size(0.0);
            for padding in [6.0, 30.0] {
                let padded = note_size(padding);
                assert!(
                    (padded.0 - width - 2.0 * padding).abs() < 1e-6,
                    "{layout}/{html}/{padding}: width {} vs {width}",
                    padded.0
                );
                assert!(
                    (padded.1 - height - 2.0 * padding).abs() < 1e-6,
                    "{layout}/{html}/{padding}: height {} vs {height}",
                    padded.1
                );
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_viewport_ignores_flowchart_diagram_padding() {
    use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

    for layout in ["dagre", "elk"] {
        if layout == "elk" && !cfg!(feature = "layout-elk") {
            continue;
        }
        let mut baseline: Option<String> = None;
        for padding in [8, 0, 64] {
            let source = format!(
                "---\nconfig:\n  layout: {layout}\n  flowchart:\n    diagramPadding: {padding}\n---\nclassDiagram\nclass A\n"
            );
            let parsed = parse_class(&source);
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let prepared =
                family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
                    .expect("prepare Class viewport regression");
            let artifact = prepared
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .expect("Class SVG");
            let document = roxmltree::Document::parse(artifact.svg()).unwrap();
            let viewbox = document.root_element().attribute("viewBox").unwrap();
            if let Some(expected) = &baseline {
                assert_eq!(
                    viewbox,
                    expected.as_str(),
                    "{layout}: flowchart.diagramPadding={padding}"
                );
            } else {
                baseline = Some(viewbox.to_string());
            }
        }
    }
}

fn class_model(parsed: &PresentationDiagram) -> &merman_model::families::class::ClassDiagram {
    let RenderSemanticModel::Class(model) = parsed.model() else {
        panic!("expected Class render model");
    };
    model
}

fn independent_class_presentation(
    namespaces: serde_json::Value,
    classes: serde_json::Value,
) -> PresentationDiagram {
    independent_class_presentation_for_layout(namespaces, classes, "dagre")
}

fn independent_class_presentation_for_layout(
    namespaces: serde_json::Value,
    classes: serde_json::Value,
    layout: &str,
) -> PresentationDiagram {
    use merman_model::families::class::{ClassDiagram, ClassDiagramModel};
    use merman_model::presentation::{AuthoredPresentationMetadata, PresentationContext};
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};
    use serde_json::json;

    let model: ClassDiagramModel = serde_json::from_value(json!({
        "type": "classDiagram",
        "direction": "TB",
        "classes": classes,
        "namespaces": namespaces,
        "constants": {
            "lineType": {"line": 0, "dottedLine": 1},
            "relationType": {
                "none": -1, "aggregation": 0, "extension": 1,
                "composition": 2, "dependency": 3, "lollipop": 4
            }
        }
    }))
    .expect("independently authored Class data");
    let config = MermaidConfig::from_value(json!({
        "layout": layout,
        "htmlLabels": false,
        "class": {"hierarchicalNamespaces": true}
    }));
    let model = ClassDiagram::new(model, &config);
    PresentationDiagram::try_new(
        AuthoredPresentationMetadata {
            diagram_type: "classDiagram".to_string(),
            config: config.clone(),
            effective_config: config,
            title: None,
        },
        RenderSemanticModel::Class(model),
        PresentationContext::None,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .expect("presentation construction should not cancel")
    .expect("layout owns normalized parent admission")
}

#[test]
fn class_namespaces_paint_ancestors_before_an_earlier_direct_child() {
    use serde_json::json;

    for &backend in CLASS_LAYOUT_BACKENDS {
        let parsed = independent_class_presentation_for_layout(
            json!({
                "AChild": {"id": "AChild", "parent": " ZOuter "},
                "BSeparate": {"id": "BSeparate"},
                "ZOuter": {"id": "ZOuter"}
            }),
            json!({
                "Inner": {"id": "Inner", "label": "Inner", "text": "Inner", "parent": "AChild"},
                "External": {"id": "External", "label": "External", "text": "External", "parent": "BSeparate"},
                "ZOuter": {"id": "ZOuter", "label": "ZOuter", "text": "ZOuter", "parent": "ZOuter"}
            }),
            backend,
        );
        assert_eq!(
            class_model(&parsed).namespaces().next().unwrap().0,
            "AChild"
        );
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let rendered = family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let root = document.root_element().attribute("id").unwrap();
        let cluster_index = |id| {
            let target = format!("{root}-{id}");
            document
                .descendants()
                .position(|node| {
                    node.attribute("class") == Some("cluster undefined")
                        && node.attribute("id") == Some(target.as_str())
                })
                .unwrap_or_else(|| panic!("{backend}: missing {target}"))
        };
        assert!(
            cluster_index("ZOuter-namespace") < cluster_index("AChild"),
            "{backend}: the parent background would cover the child"
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_direct_input_rejects_normalized_namespace_parent_cycles() {
    use serde_json::json;

    for namespaces in [
        json!({"A": {"id": "A", "parent": " A "}}),
        json!({
            "A": {"id": "A", "parent": " B "},
            "B": {"id": "B", "parent": "\tA\n"}
        }),
        json!({
            "A": {"id": "B", "parent": " A "},
            "B": {"id": "A"}
        }),
    ] {
        let parsed = independent_class_presentation(namespaces, json!({}));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let error = family::prepare(&parsed, &LayoutOptions::default(), session)
            .err()
            .expect("normalized namespace cycles must be rejected before graph materialization");
        let merman_render::Error::InvalidModel { message } = error else {
            panic!("expected invalid Class hierarchy, got {error:?}");
        };
        assert!(message.contains("namespace parent cycle"));
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_direct_input_rejects_class_payload_alias_parent_cycles() {
    use serde_json::json;

    for (namespaces, parent) in [
        (json!({"A": {"id": "A"}}), " A "),
        (
            json!({
                "A": {"id": "A"},
                "B": {"id": "B", "parent": " A "}
            }),
            " B ",
        ),
    ] {
        let parsed = independent_class_presentation(
            namespaces,
            json!({"Alias": {
                "id": "A", "label": "Repeated", "text": "Repeated", "parent": parent
            }}),
        );
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let error = family::prepare(&parsed, &LayoutOptions::default(), session)
            .err()
            .expect("class payload aliases must not create a namespace cycle");
        let merman_render::Error::InvalidModel { message } = error else {
            panic!("expected invalid Class hierarchy, got {error:?}");
        };
        assert!(message.contains("namespace parent cycle"));
        assert_eq!(class_model(&parsed).model().classes["Alias"].id, "A");
        assert_eq!(
            class_model(&parsed).model().classes["Alias"]
                .parent
                .as_deref(),
            Some(parent)
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_direct_input_preserves_whitespace_parents_and_repeated_labels() {
    use serde_json::json;

    for root_parent in [" \t ", " Missing "] {
        let parsed = independent_class_presentation(
            json!({
                "A": {"id": "A", "label": "Repeated", "parent": root_parent},
                "B": {"id": "B", "label": "Repeated", "parent": " A "}
            }),
            json!({
                "Leaf": {"id": "Leaf", "label": "Repeated", "text": "Repeated", "parent": " B "},
                "Other": {"id": "Other", "label": "Repeated", "text": "Repeated", "parent": " A "}
            }),
        );
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
            .expect("whitespace parents resolve without changing authored identities or labels");
        let projection = artifact.layout_json().expect("Class layout projection");
        let layout: ClassDiagramLayout =
            serde_json::from_value(projection["layout"]["ClassDiagramV2"].clone())
                .expect("Class layout");
        let outer = layout
            .clusters
            .iter()
            .find(|cluster| cluster.id == "A")
            .unwrap();
        let inner = layout
            .clusters
            .iter()
            .find(|cluster| cluster.id == "B")
            .unwrap();
        let leaf = layout.nodes.iter().find(|node| node.id == "Leaf").unwrap();
        let other = layout.nodes.iter().find(|node| node.id == "Other").unwrap();
        assert!(rect_contains(
            rect_from_cluster(outer),
            rect_from_cluster(inner),
            0.01
        ));
        assert!(rect_contains(
            rect_from_cluster(inner),
            rect_from_node(leaf),
            0.01
        ));
        assert!(rect_contains(
            rect_from_cluster(outer),
            rect_from_node(other),
            0.01
        ));
        assert_eq!(outer.title, "Repeated");
        assert_eq!(inner.title, "Repeated");
        let model = class_model(&parsed).model();
        assert_eq!(model.namespaces["A"].parent.as_deref(), Some(root_parent));
        assert_eq!(model.namespaces["B"].parent.as_deref(), Some(" A "));
        assert_eq!(model.classes["Leaf"].parent.as_deref(), Some(" B "));
        assert_eq!(model.classes["Leaf"].label, model.classes["Other"].label);
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_svg_relationship_wrap_replays_cancellation_from_a_host_probe() {
    use merman_model::OperationControl;
    use merman_render::environment::{
        HostMeasurementResult, HostTextMeasurementRequest, HostTextMeasurer, MeasurementProfileId,
        TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfileIdentity,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CancelEdgeLabel(AtomicUsize);
    impl HostTextMeasurer for CancelEdgeLabel {
        fn measure(&self, _request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(None)
        }

        fn measure_with_control(
            &self,
            request: HostTextMeasurementRequest<'_>,
            control: &OperationControl,
        ) -> HostMeasurementResult {
            if request.text.starts_with("cancelword") {
                self.0.fetch_add(1, Ordering::Relaxed);
                control.cancel();
            }
            Ok(None)
        }
    }

    for word_count in [32, 4096] {
        let source = format!(
            "---\nconfig:\n  htmlLabels: false\n---\nclassDiagram\nA --> B : {}\n",
            std::iter::repeat_n("cancelword", word_count)
                .collect::<Vec<_>>()
                .join(" ")
        );
        let parsed = parse_class(&source);
        let control = OperationControl::new();
        let host = Arc::new(CancelEdgeLabel(AtomicUsize::new(0)));
        let identity = TextMeasurementProfileIdentity::new(
            MeasurementProfileId::new("test.class-edge-wrap-cancellation").unwrap(),
            "v1",
        )
        .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_text_measurement_policy(TextMeasurementPolicy::host_display(
                identity,
                host.clone(),
                TextMeasurementPhase::ALL,
            ))
            .begin_session_with_control(control)
            .unwrap();
        assert!(matches!(
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session),
            Err(merman_render::Error::Cancelled(_))
        ));
        assert_eq!(host.0.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn class_direct_input_parent_validation_preserves_operation_error_priority() {
    use merman_model::OperationControl;
    use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};
    use serde_json::json;

    let parsed = independent_class_presentation(
        json!({"A": {"id": "A", "parent": " A "}}),
        json!({"Leaf": {"id": "Leaf", "label": "Leaf", "text": "Leaf"}}),
    );
    let control = OperationControl::new();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_control(control.clone())
        .unwrap();
    control.cancel();
    assert!(matches!(
        family::prepare(&parsed, &LayoutOptions::default(), session),
        Err(merman_render::Error::Cancelled(_))
    ));

    let control = OperationControl::new();
    let policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxModelItems, 1)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(policy)
        .begin_session_with_control(control.clone())
        .unwrap();
    let error = family::plan_render(&parsed, &session)
        .expect_err("raw resource admission must precede hierarchy validation");
    let merman_render::Error::ResourceLimitExceeded(first) = error else {
        panic!("expected model resource limit, got {error:?}");
    };
    assert_eq!(first.limit, ResourceLimitId::MaxModelItems.as_str());
    control.cancel();
    let error = family::prepare(&parsed, &LayoutOptions::default(), session)
        .err()
        .expect("the resource terminal must survive later cancellation");
    let merman_render::Error::ResourceLimitExceeded(replayed) = error else {
        panic!("expected the first resource terminal, got {error:?}");
    };
    assert_eq!(replayed, first);
}

fn layout_class_with_dagre(text: &str, environment: &RenderEnvironment) -> ClassDiagramLayout {
    let parsed = parse_class(text);
    let session = environment.begin_session().unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::default(), session).expect("Dagre class layout");
    let projection = artifact.layout_json().expect("Class layout projection");
    serde_json::from_value(projection["layout"]["ClassDiagramV2"].clone()).expect("Class layout")
}

fn load_class_layout_fixture(name: &str) -> ClassDiagramLayout {
    let environment = RenderEnvironment::deterministic();
    let path = workspace_root()
        .join("fixtures")
        .join("class")
        .join(format!("{name}.mmd"));
    let text = std::fs::read_to_string(&path).expect("fixture");
    let text = format!("---\nconfig:\n  layout: dagre\n---\n{text}");

    layout_class_with_dagre(&text, &environment)
}

fn layout_class_text(text: &str) -> (ClassDiagramLayout, PresentationDiagram) {
    let environment = RenderEnvironment::deterministic();
    let parsed = parse_class(text);
    let layout = layout_class_with_dagre(text, &environment);
    (layout, parsed)
}

fn nested_class_namespace_text(depth: usize) -> String {
    let mut lines = vec!["classDiagram".to_string()];
    for i in 0..depth {
        lines.push(format!("{}namespace N{i} {{", "  ".repeat(i)));
    }
    lines.push(format!("{}class Leaf", "  ".repeat(depth)));
    for i in (0..depth).rev() {
        lines.push(format!("{}}}", "  ".repeat(i)));
    }
    lines.join("\n")
}

fn rect_from_node(n: &merman_render::model::LayoutNode) -> (f64, f64, f64, f64) {
    let hw = n.width / 2.0;
    let hh = n.height / 2.0;
    (n.x - hw, n.y - hh, n.x + hw, n.y + hh)
}

fn rect_from_cluster(c: &merman_render::model::LayoutCluster) -> (f64, f64, f64, f64) {
    let hw = c.width / 2.0;
    let hh = c.height / 2.0;
    (c.x - hw, c.y - hh, c.x + hw, c.y + hh)
}

fn rect_contains(outer: (f64, f64, f64, f64), inner: (f64, f64, f64, f64), eps: f64) -> bool {
    let (omin_x, omin_y, omax_x, omax_y) = outer;
    let (imin_x, imin_y, imax_x, imax_y) = inner;
    imin_x + eps >= omin_x
        && imax_x <= omax_x + eps
        && imin_y + eps >= omin_y
        && imax_y <= omax_y + eps
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_layout_produces_positions_and_routes() {
    let environment = RenderEnvironment::deterministic();
    let path = workspace_root()
        .join("fixtures")
        .join("class")
        .join("basic.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_class_with_dagre(&text, &environment);

    assert!(layout.nodes.len() >= 2);
    assert!(!layout.edges.is_empty());

    for n in &layout.nodes {
        assert!(n.width.is_finite() && n.width > 0.0);
        assert!(n.height.is_finite() && n.height > 0.0);
        assert!(n.x.is_finite() && n.y.is_finite());
    }

    for e in &layout.edges {
        assert!(
            e.points.len() >= 2,
            "edge {} should have at least two points",
            e.id
        );
        for p in &e.points {
            assert!(p.x.is_finite() && p.y.is_finite());
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_namespaces_contain_member_classes() {
    let environment = RenderEnvironment::deterministic();
    let path = workspace_root()
        .join("fixtures")
        .join("class")
        .join("upstream_namespaces_and_generics.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let parsed = parse_class(&text);
    let layout = layout_class_with_dagre(&text, &environment);

    let mut node_by_id = std::collections::HashMap::new();
    for n in &layout.nodes {
        if !n.is_cluster {
            node_by_id.insert(n.id.as_str(), n);
        }
    }
    let mut cluster_by_id = std::collections::HashMap::new();
    for c in &layout.clusters {
        cluster_by_id.insert(c.id.as_str(), c);
    }

    for (id, class) in class_model(&parsed).classes() {
        let parent = class.parent.unwrap_or("");
        if parent.is_empty() {
            continue;
        }
        let Some(node) = node_by_id.get(id) else {
            continue;
        };
        let Some(cluster) = cluster_by_id.get(parent) else {
            panic!("missing cluster {parent}");
        };
        assert!(
            rect_contains(rect_from_cluster(cluster), rect_from_node(node), 0.01),
            "cluster {parent} should contain {id}"
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_layout_dense_namespaces_follow_declaration_order() {
    let layout = load_class_layout_fixture("stress_class_dense_namespaces_generics_001");

    let cluster_ids = layout
        .clusters
        .iter()
        .map(|cluster| cluster.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(cluster_ids, vec!["Core", "API"]);
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_layout_dotted_namespace_builds_hierarchical_clusters() {
    let (layout, _parsed) = layout_class_text(
        r#"classDiagram
namespace Company.Project.Module {
  class User
}
"#,
    );

    let cluster_ids = layout
        .clusters
        .iter()
        .map(|cluster| cluster.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        cluster_ids,
        vec!["Company", "Company.Project", "Company.Project.Module"]
    );

    let mut cluster_by_id = std::collections::HashMap::new();
    for c in &layout.clusters {
        cluster_by_id.insert(c.id.as_str(), c);
    }
    let user = layout
        .nodes
        .iter()
        .find(|node| node.id == "User")
        .expect("User node");
    let module = cluster_by_id
        .get("Company.Project.Module")
        .expect("module cluster");
    let project = cluster_by_id
        .get("Company.Project")
        .expect("project cluster");
    let company = cluster_by_id.get("Company").expect("company cluster");

    assert!(
        rect_contains(rect_from_cluster(module), rect_from_node(user), 0.01),
        "module cluster should contain User"
    );
    assert!(
        rect_contains(rect_from_cluster(project), rect_from_cluster(module), 0.01),
        "project cluster should contain module"
    );
    assert!(
        rect_contains(rect_from_cluster(company), rect_from_cluster(project), 0.01),
        "company cluster should contain project"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_layout_nested_namespace_cross_edge_stays_in_parent_compound() {
    let layout = load_class_layout_fixture("upstream_pkgtests_classdiagram_spec_003");

    let admin = layout
        .nodes
        .iter()
        .find(|node| node.id == "Admin")
        .expect("Admin node");
    let report = layout
        .nodes
        .iter()
        .find(|node| node.id == "Report")
        .expect("Report node");
    let module = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "Company.Project.Module")
        .expect("module cluster");

    assert!(
        report.y > admin.y + 100.0,
        "nested namespace cross-edge should stack Report below Admin"
    );
    assert!(
        (report.x - admin.x).abs() < 25.0,
        "nested namespace cross-edge should stay vertically aligned"
    );
    assert!(
        module.height > module.width,
        "module cluster should stay in the surrounding TB compound layout"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_layout_lr_namespace_cross_edge_extracts_parent_compound() {
    let layout = load_class_layout_fixture("upstream_namespaces_and_generics");

    let generic = layout
        .nodes
        .iter()
        .find(|node| node.id == "GenericClass")
        .expect("GenericClass node");
    let admin = layout
        .nodes
        .iter()
        .find(|node| node.id == "Admin")
        .expect("Admin node");
    let user = layout
        .nodes
        .iter()
        .find(|node| node.id == "User")
        .expect("User node");
    let module = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "Company.Project.Module")
        .expect("module cluster");

    assert!(
        user.x > admin.x + 350.0,
        "LR namespace cross-edge should place User to the right of Admin"
    );
    assert!(
        (user.y - admin.y).abs() < 25.0,
        "LR namespace cross-edge should keep User aligned with Admin"
    );
    assert!(
        generic.y + 100.0 < admin.y,
        "module's unrelated GenericClass should stay above Admin"
    );
    assert!(
        module.height > module.width,
        "module cluster should stay as a vertical stack inside the extracted parent"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_layout_nested_namespace_copy_order_keeps_leaf_cluster_vertical() {
    let layout = load_class_layout_fixture("upstream_pkgtests_classdiagram_spec_006");

    let admin = layout
        .nodes
        .iter()
        .find(|node| node.id == "Admin")
        .expect("Admin node");
    let user = layout
        .nodes
        .iter()
        .find(|node| node.id == "User")
        .expect("User node");
    let module = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "Company.Project.Module")
        .expect("module cluster");

    assert!(
        user.y > admin.y + 150.0,
        "child-before-parent extraction should keep User below Admin"
    );
    assert!(
        (user.x - admin.x).abs() < 25.0,
        "nested leaf namespace should not be laid out horizontally"
    );
    assert!(
        module.height > module.width * 2.0,
        "leaf namespace should be tall and narrow after the moved child extraction"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_layout_v3_namespace_node_order_matches_mermaid_copy_order() {
    let text = std::fs::read_to_string(
        workspace_root().join("fixtures/class/stress_class_nested_namespaces_cross_edges_008.mmd"),
    )
    .expect("fixture");
    let layout = layout_class_with_dagre(
        &format!("%%{{init: {{\"layout\": \"dagre\"}}}}%%\n{text}"),
        &RenderEnvironment::deterministic(),
    );

    let one_a = layout
        .nodes
        .iter()
        .find(|node| node.id == "OneA")
        .expect("OneA node");
    let two_b = layout
        .nodes
        .iter()
        .find(|node| node.id == "TwoB")
        .expect("TwoB node");
    let two_c = layout
        .nodes
        .iter()
        .find(|node| node.id == "TwoC")
        .expect("TwoC node");
    let one_two = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "One.Two")
        .expect("One.Two cluster");

    assert!(
        two_b.y + 100.0 < two_c.y && two_c.y + 100.0 < one_a.y,
        "Mermaid v3 copy order should stack TwoB, TwoC, then OneA; got TwoB={}, TwoC={}, OneA={}",
        two_b.y,
        two_c.y,
        one_a.y
    );
    assert!(
        one_two.y + one_two.height / 2.0 < one_a.y,
        "nested namespace cluster should stay above OneA after recursive extraction"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_layout_namespace_note_stays_inside_namespace_cluster() {
    let (layout, parsed) = layout_class_text(
        r#"classDiagram
namespace Company.Project {
  class User
  note "Module scoped note"
}
"#,
    );

    assert_eq!(
        class_model(&parsed)
            .notes()
            .next()
            .expect("namespace note")
            .parent,
        Some("Company.Project")
    );

    let note = layout
        .nodes
        .iter()
        .find(|node| node.id == "note0")
        .expect("note node");
    let cluster = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "Company.Project")
        .expect("namespace cluster");
    assert!(
        rect_contains(rect_from_cluster(cluster), rect_from_node(note), 0.01),
        "namespace cluster should contain its note"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_layout_notes_precede_lollipop_interfaces_in_pinned_source_order() {
    let text = std::fs::read_to_string(
        workspace_root()
            .join("fixtures/class/upstream_html_demos_classchart_class_diagram_demos_006.mmd"),
    )
    .expect("fixture");
    let layout = layout_class_with_dagre(
        &format!("%%{{init: {{\"layout\": \"dagre\"}}}}%%\n{text}"),
        &RenderEnvironment::deterministic(),
    );

    assert_eq!(
        layout
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>(),
        vec!["Dog", "Cat", "note0", "interface0", "interface1"]
    );
    assert_eq!(
        layout
            .edges
            .iter()
            .map(|edge| edge.id.as_str())
            .collect::<Vec<_>>(),
        vec!["edgeNote0", "0", "1"]
    );

    let node = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("node {id}"))
    };
    let note = node("note0");
    let first_interface = node("interface0");
    let second_interface = node("interface1");
    let dog = node("Dog");

    assert!((note.x - first_interface.x).abs() < 1e-6);
    assert!((note.x - second_interface.x).abs() < 1e-6);
    assert!(
        note.y < second_interface.y && second_interface.y < first_interface.y,
        "pinned note/interface order should be note0, interface1, interface0; note={}, interface1={}, interface0={}",
        note.y,
        second_interface.y,
        first_interface.y
    );
    assert!(
        (first_interface.y - dog.y).abs() < 1e-6,
        "interface0 and Dog should remain on the same horizontal route"
    );
}

#[cfg(all(feature = "diagram-class", feature = "layout-dagre"))]
#[test]
fn class_html_interface_uses_intrinsic_image_policy() {
    let label = concat!(
        "<img src='data:image/gif;base64,",
        "R0lGODlhAgABAIAAAAAAAP///yH5BAEAAAAALAAAAAACAAEAAAICBAoAOw=='>",
    );
    let source = format!(
        "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: true\n---\nclassDiagram\nA --() `{label}`\n"
    );
    let layout = layout_class_with_dagre(&source, &RenderEnvironment::deterministic());
    let interface = layout
        .nodes
        .iter()
        .find(|node| node.id == "interface0")
        .unwrap();

    // The interface displays the 2:1 image at 80px wide.
    assert_eq!((interface.width, interface.height), (80.0, 40.0));
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_layout_note_edge_ids_use_declaration_index_and_precede_relations() {
    let (layout, parsed) = layout_class_text(
        r#"classDiagram
class A
note "detached"
A --> B
note for B "attached"
"#,
    );

    assert_eq!(
        class_model(&parsed)
            .notes()
            .map(|note| note.id)
            .collect::<Vec<_>>(),
        vec!["note0", "note1"]
    );
    assert_eq!(
        layout
            .edges
            .iter()
            .map(|edge| edge.id.as_str())
            .collect::<Vec<_>>(),
        vec!["edgeNote1", "0"]
    );

    let note_edge = &layout.edges[0];
    assert_eq!(note_edge.from, "note1");
    assert_eq!(note_edge.to, "B");
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_layout_deep_namespaces_fall_back_without_stack_growth() {
    let depth = 24;
    let (layout, _parsed) = layout_class_text(&nested_class_namespace_text(depth));

    assert_eq!(layout.clusters.len(), depth);
    assert!(
        layout.nodes.iter().any(|node| node.id == "Leaf"),
        "expected deeply nested class member to remain in the layout"
    );

    for cluster in &layout.clusters {
        assert!(cluster.width.is_finite() && cluster.width > 0.0);
        assert!(cluster.height.is_finite() && cluster.height > 0.0);
        assert!(cluster.x.is_finite() && cluster.y.is_finite());
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_layout_hierarchical_namespaces_false_keeps_flat_dotted_cluster() {
    let (layout, parsed) = layout_class_text(
        r#"---
config:
  class:
    hierarchicalNamespaces: false
---
classDiagram
namespace Company.Project.Module {
  class User
}
"#,
    );

    assert_eq!(
        layout
            .clusters
            .iter()
            .map(|cluster| cluster.id.as_str())
            .collect::<Vec<_>>(),
        vec!["Company.Project.Module"]
    );
    assert_eq!(
        layout.clusters[0].title, "Company.Project.Module",
        "compact mode should use the full namespace id as the label"
    );
    assert_eq!(
        class_model(&parsed)
            .class("User")
            .expect("User class")
            .parent,
        Some("Company.Project.Module")
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_terminal_labels_exist_for_cardinalities_fixture() {
    let environment = RenderEnvironment::deterministic();
    let path = workspace_root()
        .join("fixtures")
        .join("class")
        .join("upstream_relation_types_and_cardinalities_spec.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_class_with_dagre(&text, &environment);

    let has_terminal = layout.edges.iter().any(|e| {
        e.start_label_left.is_some()
            || e.start_label_right.is_some()
            || e.end_label_left.is_some()
            || e.end_label_right.is_some()
    });
    assert!(has_terminal, "expected at least one terminal label");
}

fn point_inside(rect: (f64, f64, f64, f64), x: f64, y: f64, eps: f64) -> bool {
    let (min_x, min_y, max_x, max_y) = rect;
    x >= min_x - eps && x <= max_x + eps && y >= min_y - eps && y <= max_y + eps
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_terminal_labels_are_outside_endpoint_nodes_for_cardinalities_fixture() {
    let environment = RenderEnvironment::deterministic();
    let path = workspace_root()
        .join("fixtures")
        .join("class")
        .join("upstream_relation_types_and_cardinalities_spec.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_class_with_dagre(&text, &environment);

    let mut node_rect_by_id = std::collections::HashMap::new();
    for n in &layout.nodes {
        if n.is_cluster {
            continue;
        }
        node_rect_by_id.insert(n.id.as_str(), rect_from_node(n));
    }

    let eps = 0.01;
    let mut checked = 0usize;
    for e in &layout.edges {
        let Some(from_rect) = node_rect_by_id.get(e.from.as_str()) else {
            continue;
        };
        let Some(to_rect) = node_rect_by_id.get(e.to.as_str()) else {
            continue;
        };

        for lbl in [
            e.start_label_left.as_ref(),
            e.start_label_right.as_ref(),
            e.end_label_left.as_ref(),
            e.end_label_right.as_ref(),
        ] {
            let Some(lbl) = lbl else {
                continue;
            };
            checked += 1;
            assert!(
                !point_inside(*from_rect, lbl.x, lbl.y, eps),
                "terminal label center should not be inside start node for edge {}",
                e.id
            );
            assert!(
                !point_inside(*to_rect, lbl.x, lbl.y, eps),
                "terminal label center should not be inside end node for edge {}",
                e.id
            );
        }
    }
    assert!(checked > 0, "expected to check at least one terminal label");
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_svg_title_widths_scale_with_measured_content() {
    let environment = RenderEnvironment::deterministic();
    let text = r#"---
config:
  htmlLabels: false
---
classDiagram
A <|-- B
LongClassName <|-- B
"#;

    let layout = layout_class_with_dagre(text, &environment);

    let node_a = layout
        .nodes
        .iter()
        .find(|n| n.id == "A")
        .expect("class A node");
    let node_b = layout
        .nodes
        .iter()
        .find(|n| n.id == "B")
        .expect("class B node");
    let long = layout
        .nodes
        .iter()
        .find(|n| n.id == "LongClassName")
        .expect("long-title class node");

    assert!(node_a.width.is_finite() && node_a.width > 0.0);
    assert!(node_b.width.is_finite() && node_b.width > 0.0);
    assert!(long.width > node_a.width && long.width > node_b.width);
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_elk_lollipop_interfaces_remain_outside_nested_namespace_frames() {
    for relation in ["A --() ProvidedInterface", "ProvidedInterface ()-- A"] {
        let source = format!(
            "---\nconfig:\n  layout: elk\n---\nclassDiagram\nnamespace Outer {{\nnamespace Inner {{\nclass A\n}}\n}}\n{relation}\n"
        );
        let (layout, _) = layout_class_text(&source);
        let class = layout.nodes.iter().find(|node| node.id == "A").unwrap();
        let interface = layout
            .nodes
            .iter()
            .find(|node| node.id == "interface0")
            .unwrap();
        for cluster in &layout.clusters {
            let frame = rect_from_cluster(cluster);
            assert!(point_inside(frame, class.x, class.y, 0.01));
            assert!(!point_inside(frame, interface.x, interface.y, 0.01));
        }
        assert_eq!(layout.edges.len(), 1);
        assert!(layout.edges[0].points.len() >= 2);
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_cardinality_metrics_are_independent_of_class_member_font_size() {
    for layout in ["dagre", "elk"] {
        if layout == "elk" && !cfg!(feature = "layout-elk") {
            continue;
        }
        for html in [false, true] {
            let measured = [14, 30].map(|font_size| {
                let source = format!("---\nconfig:\n  layout: {layout}\n  htmlLabels: {html}\n  themeVariables:\n    fontSize: {font_size}px\n---\nclassDiagram\nA \"one\" --> \"manyLongCardinalityWords\" B\n");
                let (layout, _) = layout_class_text(&source);
                let edge = &layout.edges[0];
                let labels = [edge.start_label_right.as_ref().unwrap(), edge.end_label_left.as_ref().unwrap()];
                for label in labels {
                    let bounds = layout.bounds.as_ref().unwrap();
                    assert!(label.x - label.width / 2.0 >= bounds.min_x - 1e-6);
                    assert!(label.x + label.width / 2.0 <= bounds.max_x + 1e-6);
                    assert!(label.y - label.height / 2.0 >= bounds.min_y - 1e-6);
                    assert!(label.y + label.height / 2.0 <= bounds.max_y + 1e-6);
                }
                labels.map(|label| (label.width, label.height))
            });
            assert_eq!(
                measured[0], measured[1],
                "terminal CSS is fixed at 11px: {layout}/{html}"
            );
            assert!(measured[0][1].0 > measured[0][0].0);
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_elk_cardinalities_clear_namespace_frames_and_endpoint_boxes() {
    // The crossNamespacesDiagram terminalLabels.spec.ts case, also nested one level deeper.
    for nested in [false, true] {
        let groups = "namespace Shop {\nclass Order\n}\nnamespace Catalog {\nclass Product\n}\n";
        let body = if nested {
            format!("namespace Root {{\n{groups}}}\n")
        } else {
            groups.into()
        };
        let source = format!(
            "---\nconfig:\n  layout: elk\n  htmlLabels: true\n---\nclassDiagram\ndirection LR\n{body}Order \"*\" --> \"1..*\" Product\n"
        );
        let (layout, _) = layout_class_text(&source);
        let edge = &layout.edges[0];
        for label in [
            edge.start_label_right.as_ref().unwrap(),
            edge.end_label_left.as_ref().unwrap(),
        ] {
            let label_box = (
                label.x - label.width / 2.0,
                label.y - label.height / 2.0,
                label.x + label.width / 2.0,
                label.y + label.height / 2.0,
            );
            let padded = (
                label_box.0 - 2.0,
                label_box.1 - 2.0,
                label_box.2 + 2.0,
                label_box.3 + 2.0,
            );
            for node in &layout.nodes {
                let rect = rect_from_node(node);
                let overlaps = |b: (f64, f64, f64, f64)| {
                    b.0 < rect.2 && rect.0 < b.2 && b.1 < rect.3 && rect.1 < b.3
                };
                if node.is_cluster {
                    assert!(
                        rect_contains(rect, padded, 1e-6) || !overlaps(padded),
                        "{nested}: terminal {label:?} crosses frame {} {rect:?}",
                        node.id
                    );
                } else {
                    assert!(!overlaps(label_box), "terminal overlaps {}", node.id);
                }
            }
        }
        for (label, start) in [
            (edge.start_label_right.as_ref().unwrap(), true),
            (edge.end_label_left.as_ref().unwrap(), false),
        ] {
            let points = if start {
                &edge.points[..2]
            } else {
                &edge.points[edge.points.len() - 2..]
            };
            let side = (points[1].x - points[0].x) * (label.y - points[0].y)
                - (points[1].y - points[0].y) * (label.x - points[0].x);
            assert_eq!(side > 0.0, start, "terminal uses its source-defined side");
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn class_dagre_terminal_fallback_uses_centered_end_coordinates() {
    let source =
        "---\nconfig:\n  layout: dagre\n---\nclassDiagram\ndirection LR\nA \"1\" --> \"many\" B\n";
    let (layout, _) = layout_class_text(source);
    let edge = &layout.edges[0];
    let first = edge.points.first().unwrap();
    let last = edge.points.last().unwrap();
    assert!(
        edge.points
            .iter()
            .all(|point| (point.y - first.y).abs() < 1e-6)
    );
    let start = edge.start_label_right.as_ref().unwrap();
    let end = edge.end_label_left.as_ref().unwrap();
    // utils.calcTerminalLabelPosition samples 25 + 10px along the route, takes its
    // midpoint with the endpoint, and offsets 10 + 10/2px normal to the route.
    assert!((start.x - first.x - 17.5).abs() < 1e-6);
    assert!((start.y - first.y - 15.0).abs() < 1e-6);
    assert!(
        (end.x - last.x + 17.5).abs() < 1e-6,
        "end no longer has the legacy -5px shift"
    );
    assert!(
        (end.y - last.y + 15.0).abs() < 1e-6,
        "end no longer has the legacy -5px shift"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn class_non_layered_short_terminal_fallback_reports_the_source_error() {
    let source = "---\nconfig:\n  layout: elk.mrtree\n---\nclassDiagram\ndirection LR\nA \"1\" --> \"many\" B\n";
    let parsed = parse_class(source);
    let environment = RenderEnvironment::deterministic();
    let session = environment.begin_session().unwrap();
    let error = family::prepare(&parsed, &LayoutOptions::default(), session)
        .err()
        .expect("Mermaid rejects terminal samples longer than the non-layered route");
    assert!(
        error
            .to_string()
            .contains("Could not find a suitable point for the given distance")
    );
}
