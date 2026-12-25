#![cfg(feature = "diagram-er")]

use merman_core::{MermaidEngine, ParseOptions};
use merman_model::families::er::{ErDiagramModel, ErSubgraph};
use merman_model::presentation::{
    AuthoredPresentationMetadata, PresentationContext, PresentationDiagram, RenderSemanticModel,
};
use merman_model::resources::InputResourcePolicy;
use merman_model::{MermaidConfig, OperationControl, OperationPhase};
use merman_render::LayoutOptions;
use merman_render::environment::{RenderEnvironment, RenderSession};
use merman_render::family;
use merman_render::model::ErDiagramLayout;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn layout_er(text: &str) -> ErDiagramLayout {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    layout_er_in_session(text, session)
}

fn layout_er_in_session(text: &str, session: RenderSession) -> ErDiagramLayout {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("ER layout");
    let projection = artifact.layout_json().expect("serialize ER layout");
    serde_json::from_value(projection["layout"]["ErDiagram"].clone()).expect("ER layout projection")
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal"))]
#[test]
fn er_bare_group_members_keep_the_first_claim_before_cycle_breaking() {
    use kurbo::Rect;

    for backend in [
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-shoal")]
        "shoal",
    ] {
        let source = format!(
            "---\nconfig: {{layout: {backend}, htmlLabels: false}}\n---\n\
             erDiagram\nsubgraph A\n  B\nend\nsubgraph B\n  C\nend\nsubgraph C\n  B\nend\n"
        );
        let layout = layout_er(&source);
        assert_eq!(layout.clusters.len(), 3, "{backend}");
        let frames = layout
            .clusters
            .iter()
            .map(|group| {
                (
                    group.id.as_str(),
                    Rect::from_center_size((group.x, group.y), (group.width, group.height)),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let parent = |id: &str| {
            let child = frames[id];
            frames
                .iter()
                .filter(|&(&candidate, frame)| {
                    candidate != id
                        && frame.area() > child.area()
                        && frame.inflate(1e-6, 1e-6).contains_rect(child)
                })
                .min_by(|(_, first), (_, second)| first.area().total_cmp(&second.area()))
                .map(|(&parent, _)| parent)
        };
        assert_eq!(parent("A"), None, "{backend}: {frames:?}");
        assert_eq!(parent("B"), Some("A"), "{backend}: {frames:?}");
        assert_eq!(parent("C"), Some("B"), "{backend}: {frames:?}");
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn er_dagre_html_group_title_reserves_height_and_width_before_layout() {
    use kurbo::Rect;

    for direction in ["TB", "BT", "LR", "RL"] {
        let source = format!(
            "---\nconfig: {{layout: dagre, htmlLabels: true}}\n---\n\
             erDiagram\ndirection {direction}\n\
             subgraph Outer\n\
             subgraph Orders [\"Wide group title\"]\nCUSTOMER\nend\n\
             subgraph Peer\nSUPPLIER\nend\n\
             end\nWAREHOUSE ||--|| CUSTOMER : stocks\n"
        );
        let normal = layout_er(&source);
        let styled = layout_er(&format!("{source}style Orders font-size:200px\n"));
        let group = |id| styled.clusters.iter().find(|group| group.id == id).unwrap();
        let rect = |center, size| Rect::from_center_size(center, size);
        let group_rect = |id| {
            let group = group(id);
            rect((group.x, group.y), (group.width, group.height))
        };
        let orders = group("Orders");
        let orders_rect = group_rect("Orders");
        let peer_rect = group_rect("Peer");
        let title = &orders.title_label;
        let title_rect = rect((title.x, title.y), (title.width, title.height));
        let customer = styled
            .nodes
            .iter()
            .find(|node| node.id.starts_with("entity-CUSTOMER-"))
            .unwrap();
        let normal_customer = normal
            .nodes
            .iter()
            .find(|node| node.id == customer.id)
            .unwrap();
        let customer_rect = rect((customer.x, customer.y), (customer.width, customer.height));

        assert!(
            title.height >= 200.0 && title.width > customer.width,
            "{direction}"
        );
        assert!(
            orders.width >= title.width + 2.0 * orders.padding - 1e-6,
            "{direction}"
        );
        assert!(title_rect.y1 <= customer_rect.y0 + 1e-6, "{direction}");
        assert!(
            orders_rect.inflate(1e-6, 1e-6).contains_rect(customer_rect),
            "{direction}"
        );
        assert!(
            group_rect("Outer")
                .inflate(1e-6, 1e-6)
                .contains_rect(orders_rect),
            "{direction}"
        );
        assert!(
            orders_rect.intersect(peer_rect).area() <= 1e-6,
            "{direction}"
        );
        assert_eq!(
            (customer.width, customer.height),
            (normal_customer.width, normal_customer.height)
        );
        assert_eq!(styled.nodes.len(), normal.nodes.len());
        let contact = styled.edges[0].points.last().unwrap();
        let contact_point = (contact.x, contact.y);
        assert!(
            customer_rect.inflate(1e-6, 1e-6).contains(contact_point)
                && !customer_rect.inflate(-1e-6, -1e-6).contains(contact_point),
            "{direction}: {contact:?} is not on {customer_rect:?}"
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_distinguishes_repeated_subgraphs_from_a_declared_entity() {
    use std::collections::HashSet;

    let source = r#"---
config: {layout: shoal, htmlLabels: false}
---
erDiagram
  Orders ["Order entity"] {
    int id PK
  }
  Caller ||--|| Orders : "points to entity"
  subgraph Outer ["Outer frame"]
    subgraph Orders ["First orders"]
      A
    end
    Caller ||--|| Orders : "points to first group"
  end
  subgraph Orders ["Second orders"]
    B
  end
  Caller ||--|| Orders : "points to second group"
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let snapshot = artifact.layout_json().unwrap();
    let layout: ErDiagramLayout =
        serde_json::from_value(snapshot["layout"]["ErDiagram"].clone()).unwrap();
    let node = |name: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id.starts_with(&format!("entity-{name}-")))
            .unwrap()
    };
    let order_entity = node("Orders");
    let group = |title| {
        layout
            .clusters
            .iter()
            .find(|group| group.title == title)
            .unwrap()
    };
    let (first, outer, second) = (
        group("First orders"),
        group("Outer frame"),
        group("Second orders"),
    );
    assert_ne!(first.id, second.id);
    assert_eq!(
        layout
            .edges
            .iter()
            .map(|edge| edge.to.as_str())
            .collect::<Vec<_>>(),
        [
            order_entity.id.as_str(),
            first.id.as_str(),
            second.id.as_str()
        ]
    );
    assert!((first.x - outer.x).abs() + first.width * 0.5 <= outer.width * 0.5 + 1e-6);
    assert!((first.y - outer.y).abs() + first.height * 0.5 <= outer.height * 0.5 + 1e-6);
    assert!((node("A").x - first.x).abs() + node("A").width * 0.5 <= first.width * 0.5 + 1e-6);
    assert!((node("B").x - second.x).abs() + node("B").width * 0.5 <= second.width * 0.5 + 1e-6);
    assert_eq!(
        snapshot["semantic"]["subgraphs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|group| group["id"] == "Orders")
            .count(),
        2
    );
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let mut ids = HashSet::new();
    assert!(
        doc.descendants()
            .filter_map(|node| node.attribute("id"))
            .all(|id| ids.insert(id))
    );
    for label in ["Order entity", "First orders", "Second orders"] {
        let found = doc
            .descendants()
            .filter(|node| node.has_tag_name("text"))
            .any(|node| {
                node.descendants()
                    .filter_map(|part| part.text().filter(|_| part.is_text()))
                    .collect::<String>()
                    == label
            });
        assert!(found, "missing ER label {label:?} in {}", svg.svg());
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_uses_declarations_for_group_membership_even_with_cross_group_relationships() {
    for return_edge in ["", "  B ||--o{ Outer : returns\n"] {
        let source = format!(
            r#"---
config: {{layout: shoal, htmlLabels: false}}
---
erDiagram
subgraph Outer
  A ||--o{{ G : uses
  A ||--o{{ Detail : describes
end
subgraph G
  B
  subgraph Detail
    C
  end
{return_edge}end
"#
        );
        let layout = layout_er(&source);
        let group = |id| layout.clusters.iter().find(|group| group.id == id).unwrap();
        let (outer, g, detail) = (group("Outer"), group("G"), group("Detail"));
        assert!(
            (outer.x - g.x).abs() + 1e-6 >= (outer.width + g.width) / 2.0
                || (outer.y - g.y).abs() + 1e-6 >= (outer.height + g.height) / 2.0,
            "relationship endpoints must remain sibling scopes"
        );
        assert!((detail.x - g.x).abs() + detail.width / 2.0 <= g.width / 2.0 + 1e-6);
        assert!((detail.y - g.y).abs() + detail.height / 2.0 <= g.height / 2.0 + 1e-6);
        assert_eq!(
            layout.nodes.iter().filter(|node| !node.is_cluster).count(),
            3
        );
        let mut targets = vec!["G", "Detail"];
        if !return_edge.is_empty() {
            targets.push("Outer");
        }
        assert_eq!(
            layout
                .edges
                .iter()
                .map(|edge| edge.to_cluster.as_deref().unwrap())
                .collect::<Vec<_>>(),
            targets
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_contains_nested_empty_subgraph_titles_in_the_viewport() {
    let source = "---\nconfig: {layout: shoal, htmlLabels: false}\n---\nerDiagram\nsubgraph Outer [\"Empty outer scope\"]\n  subgraph Inner [\"A long empty nested subgraph title\"]\n  end\nend\n";
    let layout = layout_er(source);
    assert_eq!(layout.clusters.len(), 2);
    let bounds = layout.bounds.unwrap();
    assert!(bounds.max_x - bounds.min_x > 200.0);
    for group in &layout.clusters {
        let title = &group.title_label;
        assert!(title.width > 0.0 && title.height > 0.0);
        assert!(title.x - title.width / 2.0 >= bounds.min_x - 1e-6);
        assert!(title.x + title.width / 2.0 <= bounds.max_x + 1e-6);
        assert!(title.y - title.height / 2.0 >= bounds.min_y - 1e-6);
        assert!(title.y + title.height / 2.0 <= bounds.max_y + 1e-6);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_gives_cardinality_markers_room_on_a_crowded_face() {
    for direction in ["LR", "RL", "TB", "BT"] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n---\nerDiagram\n  direction {direction}\n  A }}|--|{{ B : first\n  A }}|--|{{ B : second\n  A }}|--|{{ B : third\n  A }}|--|{{ B : fourth\n  A }}|--|{{ B : fifth\n"
        );
        let layout = layout_er(&source);
        let horizontal = matches!(direction, "LR" | "RL");
        for node in &layout.nodes {
            let length = if horizontal { node.height } else { node.width };
            let mut ports = layout
                .edges
                .iter()
                .map(|edge| {
                    let point = if edge.from == node.id {
                        edge.points.first().unwrap()
                    } else {
                        edge.points.last().unwrap()
                    };
                    if horizontal { point.y } else { point.x }
                })
                .collect::<Vec<_>>();
            ports.sort_by(f64::total_cmp);
            assert_eq!(ports.len(), 5);
            assert!(
                ports.windows(2).all(|pair| pair[1] - pair[0] >= 18.0),
                "{direction} {}: {ports:?}",
                node.id
            );
            assert!(length >= 5.0 * 18.0, "{direction} {}: {length}", node.id);
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_uses_the_largest_face_and_checks_reversed_assignments() {
    for direction in ["LR", "RL", "TB", "BT"] {
        let layout = |body: &str| {
            layout_er(&format!(
                "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n---\nerDiagram\ndirection {direction}\n{body}"
            ))
        };
        let horizontal = matches!(direction, "LR" | "RL");
        let face_length = |node: &merman_render::model::LayoutNode| {
            if horizontal { node.height } else { node.width }
        };
        let chain = layout(
            "A }|--|{ B : ab1\nA }|--|{ B : ab2\nA }|--|{ B : ab3\nB }|--|{ C : bc1\nB }|--|{ C : bc2\nB }|--|{ C : bc3\n",
        );
        let [a, b, c] = chain.nodes.as_slice() else {
            panic!("three chain entities")
        };
        assert!(
            face_length(b) <= face_length(a).max(face_length(c)) + 0.01,
            "{direction}: opposite faces share the same reserve"
        );

        let cycle = layout(
            "A }|--|{ B : ab1\nA }|--|{ B : ab2\nA }|--|{ B : ab3\nB }|--|{ A : ba1\nB }|--|{ A : ba2\n",
        );
        for node in &cycle.nodes {
            let mut faces = [Vec::new(), Vec::new()];
            for edge in &cycle.edges {
                let point = if edge.from == node.id {
                    edge.points.first()
                } else {
                    edge.points.last()
                }
                .unwrap();
                let (cross, rank, center) = if horizontal {
                    (point.y, point.x, node.x)
                } else {
                    (point.x, point.y, node.y)
                };
                faces[usize::from(rank > center)].push(cross);
            }
            assert!(
                faces.iter().any(|face| face.len() > 3),
                "{direction}: backedges must exercise the shared face"
            );
            for face in &mut faces {
                face.sort_by(f64::total_cmp);
                assert!(
                    face.windows(2).all(|pair| pair[1] - pair[0] >= 18.0),
                    "{direction} {}: {face:?}",
                    node.id
                );
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_reserves_the_physical_axis_of_a_nested_direction() {
    let layout = layout_er(concat!(
        "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n---\nerDiagram\n",
        "direction LR\nsubgraph Inner [Inner]\ndirection BT\n",
        "A }|--|{ B : first\nA }|--|{ B : second\nA }|--|{ B : third\n",
        "A }|--|{ B : fourth\nA }|--|{ B : fifth\nend\n",
    ));
    assert_eq!(layout.clusters[0].effective_dir, "BT");
    for node in layout.nodes.iter().filter(|node| !node.is_cluster) {
        assert!(
            node.width >= 5.0 * 18.0 && node.height < node.width,
            "{node:?}"
        );
        let mut contacts = Vec::new();
        for edge in &layout.edges {
            let point = if edge.from == node.id {
                edge.points.first()
            } else {
                edge.points.last()
            }
            .unwrap();
            assert!(((point.y - node.y).abs() - node.height / 2.0).abs() < 1e-6);
            contacts.push(point.x);
        }
        contacts.sort_by(f64::total_cmp);
        assert!(contacts.windows(2).all(|pair| pair[1] - pair[0] >= 18.0));
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_keeps_rough_crowsfeet_clear_and_ordered_on_assigned_faces() {
    use merman_render::theme::NativeTheme;
    use merman_render_graph::er::er_canonical_marker;
    use merman_theme_contract::v2::ThemeCompiler;

    let body = r#"erDiagram
direction LR
A ||--o{ B : owns
A }|--|{ B : audits
A ||..o| B : mirrors
A ||--o{ A : parent_of
B }o..|{ C : feeds
B ||--|| C : locks
C ||--o{ D : routes
C }|--o| E : tags
D ||..o{ E : notifies
D }|--|{ A : loops_back
E ||--o| E : self_ref
A }o--|{ E : spans
"#;
    for (look, edge_style) in [("handDrawn", "orthogonal"), ("classic", "sketch")] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  look: {look}\n  htmlLabels: false\n---\n{body}"
        );
        let theme = serde_json::json!({
            "schema_version": 2,
            "extends": "blueprint",
            "form": { "edge_style": edge_style }
        });
        let compiled = ThemeCompiler::new()
            .compile_json(theme.to_string().as_bytes(), None)
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(compiled))
            .unwrap();
        let layout = layout_er_in_session(&source, session);
        let e = &layout.edges;
        let [owns, audits, mirrors, notifies, spans] = [0, 1, 2, 8, 11].map(|index| &e[index]);
        let target = |edge: &merman_render::model::LayoutEdge| {
            let point = edge.points.last().unwrap();
            (point.x, point.y)
        };
        let (x0, y0) = target(owns);
        let (x1, y1) = target(audits);
        let crown_width = er_canonical_marker("ONE_OR_MORE", false, false).width;
        assert_eq!(x0, x1, "the markers use the same actual face");
        assert!(
            y1 - y0 >= crown_width + 4.0 - 1e-6,
            "{look}: {y0} versus {y1}"
        );

        if edge_style == "orthogonal" {
            assert_er_routes_keep_vertical_order(mirrors, spans);
            let label = notifies.label.as_ref().unwrap();
            let [first, .., last] = notifies.points.as_slice() else {
                panic!("notifies route")
            };
            assert!((label.y - first.y).abs() < 1e-6 && (label.y - last.y).abs() < 1e-6);
            let start_gap = label.x
                - label.width / 2.0
                - first.x
                - er_canonical_marker("ONLY_ONE", true, false).depth;
            let end_gap = last.x
                - label.x
                - label.width / 2.0
                - er_canonical_marker("ZERO_OR_MORE", false, false).depth;
            assert!(
                start_gap >= 12.0 - 1e-6 && end_gap >= 12.0 - 1e-6,
                "{start_gap}, {end_gap}"
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
fn assert_er_routes_keep_vertical_order(
    upper: &merman_render::model::LayoutEdge,
    lower: &merman_render::model::LayoutEdge,
) {
    use merman_render::model::LayoutPoint;

    let y_at = |segment: &[LayoutPoint], x: f64, choose: fn(f64, f64) -> f64| {
        let (a, b) = (&segment[0], &segment[1]);
        if a.x == b.x {
            choose(a.y, b.y)
        } else {
            a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x)
        }
    };
    let x_range = |segment: &[LayoutPoint]| {
        let [a, b] = [segment[0].x, segment[1].x];
        (a.min(b), a.max(b))
    };
    for a in upper.points.windows(2) {
        let (a0, a1) = x_range(a);
        for b in lower.points.windows(2) {
            let (b0, b1) = x_range(b);
            let (lo, hi) = (a0.max(b0), a1.min(b1));
            if lo <= hi {
                for x in [lo, hi] {
                    assert!(
                        y_at(b, x, f64::min) - y_at(a, x, f64::max) >= 6.0,
                        "routes at x={x}: {a:?}, {b:?}"
                    );
                }
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_keeps_a_vertical_caption_clear_of_the_start_marker() {
    use merman_render_graph::er::er_canonical_marker;

    let layout = layout_er(
        r#"---
config:
  layout: shoal
  theme: forest
  htmlLabels: false
---
erDiagram
direction TB
ORDER {
  uuid id PK
  uuid customer FK
  decimal total
  varchar status
}
ORDER ||--|{ LINE_ITEM : contains
SKU ||--o{ LINE_ITEM : referenced_by
"#,
    );
    let contains = &layout.edges[0];
    let start = &contains.points[0];
    let label = contains.label.as_ref().unwrap();
    let start_gap =
        label.y - label.height / 2.0 - start.y - er_canonical_marker("ONLY_ONE", true, false).depth;
    assert!((label.x - start.x).abs() < 1e-6, "{contains:?}");
    assert!(start_gap >= 12.0 - 1e-6, "{start_gap}: {contains:?}");
}

#[cfg(feature = "layout-shoal")]
#[test]
fn er_shoal_aligns_parallel_ports_shafts_and_caption_rows() {
    let layout = layout_er(
        r#"---
config:
  layout: shoal
  theme: neo-dark
  htmlLabels: true
---
erDiagram
direction RL
X ||--o{ Y : rel_one
X }|--|{ Y : rel_two
X ||..o| Y : rel_three
X }o--|| Y : rel_four
X ||..|{ Y : rel_five
X ||--o{ X : self_x
Y }o..o{ Y : self_y
"#,
    );
    for edge in &layout.edges[..5] {
        let port = &edge.points[0];
        let label = edge.label.as_ref().unwrap();
        assert!((label.y - port.y).abs() < 1e-6, "{edge:?}");
        assert!(
            edge.points
                .iter()
                .all(|point| (point.y - port.y).abs() < 1e-6),
            "{edge:?}"
        );
        assert!(
            edge.points
                .windows(2)
                .all(|points| points[0].x > points[1].x),
            "{edge:?}"
        );
    }
}

#[cfg(not(feature = "layout-shoal"))]
#[test]
fn er_shoal_reports_the_missing_build_capability() {
    let source = "---\nconfig:\n  layout: shoal\n---\nerDiagram\nA ||--o{ B : relates\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let plan = family::plan_render(&parsed, &session).unwrap();
    assert_eq!(
        plan.required_capabilities(),
        &[merman_render::RenderCapability::LayoutShoal]
    );
    assert!(!plan.is_ready());
    assert!(matches!(
        family::prepare(&parsed, &LayoutOptions::default(), session),
        Err(merman_render::Error::MissingCapability {
            capability: merman_render::RenderCapability::LayoutShoal,
            ..
        })
    ));
}

fn er_presentation_from_model(model: ErDiagramModel) -> PresentationDiagram {
    let config = MermaidConfig::from_value(serde_json::json!({"layout": "dagre"}));
    PresentationDiagram::try_new(
        AuthoredPresentationMetadata {
            diagram_type: "erDiagram".to_string(),
            config: config.clone(),
            effective_config: config,
            title: None,
        },
        RenderSemanticModel::Er(model),
        PresentationContext::None,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .expect("construct ER presentation")
    .expect("admit ER presentation data")
}

fn er_cyclic_compound_model() -> ErDiagramModel {
    ErDiagramModel {
        direction: "TB".to_string(),
        subgraphs: [("A", "B"), ("B", "A")]
            .into_iter()
            .map(|(id, child)| ErSubgraph {
                id: id.to_string(),
                title: "Repeated label".to_string(),
                nodes: vec![child.to_string()],
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn er_direct_model_parent_admission_preserves_operation_terminals() {
    use merman_render::environment::{
        HostMeasurementResult, HostTextMeasurementRequest, HostTextMeasurer, MeasurementProfileId,
        TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfileIdentity,
    };
    use std::sync::Arc;

    struct CancellingHost;
    impl HostTextMeasurer for CancellingHost {
        fn measure(&self, _request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(None)
        }

        fn measure_with_control(
            &self,
            _request: HostTextMeasurementRequest<'_>,
            control: &OperationControl,
        ) -> HostMeasurementResult {
            control.cancel();
            Ok(None)
        }
    }

    let presentation = er_presentation_from_model(er_cyclic_compound_model());
    let control = OperationControl::new();
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.er-parent-cancellation").unwrap(),
        "v1",
    )
    .unwrap();
    let session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::host_display(
            identity,
            Arc::new(CancellingHost),
            TextMeasurementPhase::ALL,
        ))
        .begin_session_with_control(control.clone())
        .unwrap();
    assert!(
        matches!(
            family::prepare(&presentation, &LayoutOptions::default(), session),
            Err(merman_render::Error::Cancelled(_)),
        ),
        "cancellation during group label measurement must precede the cycle error"
    );

    for cancel_first in [true, false] {
        let control = OperationControl::new();
        let policy = merman_render::RenderResourcePolicy::interactive()
            .with_limit(merman_render::ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session_with_control(control.clone())
            .unwrap();
        if cancel_first {
            control.cancel();
        }
        let error = family::prepare(&presentation, &LayoutOptions::default(), session)
            .err()
            .expect("operation terminal must precede ER structural rejection");
        if cancel_first {
            assert!(matches!(error, merman_render::Error::Cancelled(_)));
        } else {
            let merman_render::Error::ResourceLimitExceeded(limit) = error else {
                panic!("expected adapter resource rejection, got {error:?}");
            };
            assert_eq!(limit.limit, "max_layout_work_units");
            assert!(limit.actual > limit.max);
        }
        let terminal = control
            .terminal_checkpoint_at(OperationPhase::Layout)
            .unwrap_err();
        control.cancel();
        assert_eq!(
            control
                .terminal_checkpoint_at(OperationPhase::Layout)
                .unwrap_err(),
            terminal,
            "later cancellation must preserve the first operation terminal",
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn er_numeric_zero_spacing_uses_defaults_but_string_zero_remains_explicit() {
    let source = "erDiagram\nA ||--|| B : ab\nA ||--|| C : ac\n";
    let defaults = layout_er(&format!("---\nconfig:\n  layout: dagre\n---\n{source}"));
    let numeric_zero = layout_er(&format!(
        "---\nconfig:\n  layout: dagre\n  er:\n    nodeSpacing: 0\n    rankSpacing: 0\n---\n{source}"
    ));
    let string_zero = layout_er(&format!(
        "---\nconfig:\n  layout: dagre\n  er:\n    nodeSpacing: \"0\"\n    rankSpacing: \"0\"\n---\n{source}"
    ));
    let positions = |layout: &ErDiagramLayout| {
        layout
            .nodes
            .iter()
            .map(|node| (node.id.clone(), node.x, node.y))
            .collect::<Vec<_>>()
    };
    assert_eq!(positions(&numeric_zero), positions(&defaults));
    assert_ne!(positions(&string_zero), positions(&defaults));
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_layout_produces_positions_and_routes() {
    let path = workspace_root()
        .join("fixtures")
        .join("er")
        .join("basic.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_er(&text);

    assert!(layout.nodes.len() >= 3);
    assert!(layout.edges.len() >= 2);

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
fn er_layout_emits_markers_and_dashes_from_rel_spec() {
    let path = workspace_root()
        .join("fixtures")
        .join("er")
        .join("upstream_relationship_aliases.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_er(&text);

    let mut has_marker = false;
    let mut has_dashed = false;
    for e in &layout.edges {
        if e.start_marker.is_some() || e.end_marker.is_some() {
            has_marker = true;
        }
        if e.stroke_dasharray.as_deref() == Some("8,8") {
            has_dashed = true;
        }
    }

    assert!(has_marker, "expected at least one edge to have ER markers");
    assert!(
        has_dashed,
        "expected at least one NON_IDENTIFYING relationship to be dashed"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_layout_materializes_compound_subgraphs() {
    let text = concat!(
        "erDiagram\n",
        "subgraph Orders [Order Domain]\n",
        "  CUSTOMER ||--o{ ORDER : places\n",
        "end\n",
        "WAREHOUSE ||--o{ Orders : ships\n",
    );

    let layout = layout_er(text);
    println!("{layout:#?}");
    assert_eq!(layout.clusters.len(), 1);
    let cluster = &layout.clusters[0];
    assert_eq!(cluster.id, "Orders");
    assert!(cluster.width.is_finite() && cluster.width > 0.0);
    assert!(cluster.height.is_finite() && cluster.height > 0.0);
    assert!(
        layout
            .nodes
            .iter()
            .any(|node| node.id == "Orders" && node.is_cluster)
    );
    assert!(layout.edges.iter().any(|edge| edge.to == "Orders"));
}

#[test]
fn er_forward_relationships_follow_the_subgraphs_that_shadow_entities() {
    for (backend, available) in [
        ("dagre", merman_render::layout_dagre_available()),
        ("elk", merman_render::layout_elk_available()),
        ("grid", merman_render::layout_grid_available()),
        ("layered", merman_render::layout_layered_available()),
        ("shoal", merman_render::layout_shoal_available()),
        ("swimlane", true),
    ] {
        if !available {
            continue;
        }
        let source = format!(
            "---\nconfig:\n  layout: {backend}\n  htmlLabels: false\n---\n\
             erDiagram\nCUSTOMER ||--o{{ Orders : forwards\nBilling ||..o{{ WAREHOUSE : bills\n\
             subgraph Orders [Order Domain]\n  ORDER\nend\n\
             subgraph Billing [Billing Domain]\n  subgraph Payments [Payments]\n    PAYMENT\n  end\nend\n\
             PAYMENT ||..o{{ Orders : tracks\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap_or_else(|error| panic!("{backend}: {error}"));
        let projection = artifact.layout_json().unwrap();
        let layout: ErDiagramLayout =
            serde_json::from_value(projection["layout"]["ErDiagram"].clone()).unwrap();
        assert_eq!(layout.edges.len(), 3, "{backend}");
        for (index, (from, to)) in [
            ("entity-CUSTOMER-0", "Orders"),
            ("Billing", "entity-WAREHOUSE-3"),
            ("entity-PAYMENT-5", "Orders"),
        ]
        .into_iter()
        .enumerate()
        {
            let edge = layout
                .edges
                .iter()
                .find(|edge| edge.id == format!("er-rel-{index}"))
                .unwrap();
            assert_eq!(
                (edge.from.as_str(), edge.to.as_str()),
                (from, to),
                "{backend}"
            );
            assert!(
                edge.points.len() >= 2 && edge.label.is_some(),
                "{backend}: {edge:?}"
            );
            assert!(
                edge.start_marker.is_some() && edge.end_marker.is_some(),
                "{backend}: {edge:?}"
            );
        }

        let rendered = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        assert!(
            document.descendants().any(|node| node.has_tag_name("path")
                && node.attribute("data-id") == Some("id_entity-CUSTOMER-0_entity-Orders-1_0")),
            "{backend}"
        );
        assert!(
            document
                .descendants()
                .any(|node| node.text() == Some("forwards")),
            "{backend}"
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_layout_config_selects_source_ported_elk_geometry() {
    let elk_source = r#"---
config:
  layout: elk
---
erDiagram
  CUSTOMER ||--o{ ORDER : places
  ORDER ||--|{ LINE-ITEM : contains
  CUSTOMER }|..|{ DELIVERY-ADDRESS : uses
"#;
    let dagre_source = r#"---
config:
  layout: dagre
---
erDiagram
  CUSTOMER ||--o{ ORDER : places
  ORDER ||--|{ LINE-ITEM : contains
  CUSTOMER }|..|{ DELIVERY-ADDRESS : uses
"#;

    let elk = layout_er(elk_source);
    let dagre = layout_er(dagre_source);

    let elk_positions = elk
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.x, node.y))
        .collect::<Vec<_>>();
    let dagre_positions = dagre
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.x, node.y))
        .collect::<Vec<_>>();
    assert_ne!(elk_positions, dagre_positions);
    assert!(elk.edges.iter().all(|edge| {
        edge.points.windows(2).all(|segment| {
            (segment[0].x - segment[1].x).abs() < 1e-9 || (segment[0].y - segment[1].y).abs() < 1e-9
        })
    }));
}

#[cfg(feature = "layout-elk")]
#[test]
fn er_elk_layout_materializes_compound_subgraphs_and_svg_groups() {
    let text = concat!(
        "---\nconfig:\n  layout: elk\n---\n",
        "erDiagram\n",
        "subgraph Orders [Order Domain]\n",
        "  CUSTOMER ||--o{ ORDER : places\n",
        "end\n",
        "WAREHOUSE ||--o{ Orders : ships\n",
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("ER layout");
    let projection = artifact.layout_json().expect("serialize ER layout");
    let layout: ErDiagramLayout =
        serde_json::from_value(projection["layout"]["ErDiagram"].clone()).expect("layout");
    assert_eq!(layout.clusters.len(), 1);
    assert!(
        layout
            .nodes
            .iter()
            .any(|node| node.id == "Orders" && node.is_cluster)
    );
    assert!(layout.edges.iter().any(|edge| edge.to == "Orders"));

    let svg = artifact
        .render_svg(
            &merman_render::svg::SvgRenderOptions {
                diagram_id: Some("er-elk-subgraph".to_string()),
                ..Default::default()
            },
            &merman_render::svg::SvgDebugOptions::default(),
        )
        .expect("render ER SVG")
        .svg()
        .to_owned();
    assert!(svg.contains(r#"class="clusters""#), "{svg}");
    assert!(svg.contains("er-elk-subgraph-Orders"), "{svg}");
    assert!(svg.contains("Order Domain"), "{svg}");
}
