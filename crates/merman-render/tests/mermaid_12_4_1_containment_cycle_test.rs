#![cfg(all(
    feature = "diagram-state",
    feature = "diagram-flowchart",
    feature = "diagram-er",
    feature = "diagram-class",
    feature = "layout-dagre"
))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};
use merman_render::environment::RenderEnvironment;
use merman_render::model::{ClassDiagramLayout, FlowchartLayout};
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::{LayoutOptions, family};
use std::collections::HashSet;

fn parse_presentation(source: &str) -> PresentationDiagram {
    MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::default())
        .expect("diagram should parse cleanly")
        .expect("diagram type should be detected")
        .into_presentation()
}

fn render_svg(source: &str) -> String {
    let parsed = parse_presentation(source);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session)
        .unwrap_or_else(|err| panic!("layout failed for source:\n{source}\nerror: {err}"));
    let rendered = prepared
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap_or_else(|err| panic!("svg render failed for source:\n{source}\nerror: {err}"));
    assert!(rendered.svg().contains("<svg"), "expected valid SVG root");
    rendered.svg().to_owned()
}

fn supported_layouts(include_swimlane: bool) -> Vec<&'static str> {
    let mut layouts = vec!["dagre"];
    #[cfg(feature = "layout-elk")]
    layouts.push("elk");
    #[cfg(feature = "layout-grid")]
    layouts.push("grid");
    #[cfg(feature = "layout-layered")]
    layouts.push("layered");
    #[cfg(feature = "layout-shoal")]
    layouts.push("shoal");
    if include_swimlane {
        layouts.push("swimlane");
    }
    layouts
}

fn with_layout(layout: &str, body: &str) -> String {
    format!("---\nconfig: {{ layout: {layout} }}\n---\n{body}")
}

#[test]
fn state_containment_cycles_omit_cycle_closing_parents_and_render() {
    let self_nested = "stateDiagram-v2\n  state Test {\n    [*] --> Thing\n    Test\n  }\n";
    let parsed = parse_presentation(self_nested);
    let RenderSemanticModel::State(model) = parsed.model() else {
        panic!("expected State semantic model");
    };
    let test_node = model
        .nodes
        .iter()
        .find(|n| n.id == "Test")
        .expect("Test state");
    let thing_node = model
        .nodes
        .iter()
        .find(|n| n.id == "Thing")
        .expect("Thing state");
    assert_eq!(test_node.parent_id, None);
    assert_eq!(thing_node.parent_id.as_deref(), Some("Test"));

    let descendant_nested = "stateDiagram-v2\n  state A {\n    state B {\n      A\n    }\n  }\n";
    let parsed = parse_presentation(descendant_nested);
    let RenderSemanticModel::State(model) = parsed.model() else {
        panic!("expected State semantic model");
    };
    let a = model.nodes.iter().find(|n| n.id == "A").expect("A state");
    let b = model.nodes.iter().find(|n| n.id == "B").expect("B state");
    assert_eq!(a.parent_id, None);
    assert_eq!(b.parent_id.as_deref(), Some("A"));

    let upstream_e2e = "\
stateDiagram-v2
  state Test {
    [*] --> Thing
    Test
  }
  state A {
    state B {
      A
    }
  }
";
    for layout in supported_layouts(false) {
        let _svg = render_svg(&with_layout(layout, upstream_e2e));
    }
}

#[test]
fn flowchart_containment_cycles_and_collapsed_views_match_mermaid_12_4_1() {
    let upstream_e2e = "\
flowchart TD
  subgraph A
    subgraph B
      A
    end
  end
  subgraph C
    D
  end
  subgraph D
    C
  end
";
    for layout in supported_layouts(false) {
        let _svg = render_svg(&with_layout(layout, upstream_e2e));
    }

    // Both mutually nested subgraphs collapsed: D (closed last) stays visible as collapsedGroup;
    // C, x, y are hidden.
    let both_collapsed = "\
flowchart TD
  subgraph C
    D
    x
  end
  subgraph D
    C
    y
  end
  C@{ view: collapsed }
  D@{ view: collapsed }
  x --> y
";
    let parsed = parse_presentation(both_collapsed);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let layout: FlowchartLayout = serde_json::from_value(
        prepared.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
    )
    .unwrap();
    let node_ids: HashSet<&str> = layout.nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(
        node_ids.contains("D"),
        "expected collapsed D to remain visible"
    );
    assert!(
        !node_ids.contains("C"),
        "expected nested collapsed C to be hidden"
    );
    assert!(!node_ids.contains("x"));
    assert!(!node_ids.contains("y"));

    // Collapsed descendant referencing expanded ancestor must not hide ancestor A or a1.
    let collapsed_descendant = "\
flowchart TD
  subgraph A
    a1
    subgraph B
      A
      b1
    end
  end
  B@{ view: collapsed }
";
    let parsed = parse_presentation(collapsed_descendant);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let layout: FlowchartLayout = serde_json::from_value(
        prepared.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
    )
    .unwrap();
    let node_ids: HashSet<&str> = layout.nodes.iter().map(|n| n.id.as_str()).collect();
    let cluster_ids: HashSet<&str> = layout.clusters.iter().map(|c| c.id.as_str()).collect();
    assert!(
        cluster_ids.contains("A"),
        "expanded ancestor A must stay a cluster"
    );
    assert!(
        node_ids.contains("a1"),
        "sibling a1 inside A must stay visible"
    );
    assert!(
        node_ids.contains("B"),
        "collapsed B must stay visible as a node"
    );
    assert!(
        !node_ids.contains("b1"),
        "collapsed B member b1 must be hidden"
    );

    // Collapsed sibling referencing mutually nested expanded sibling must not hide D or y.
    let collapsed_sibling = "\
flowchart TD
  subgraph C
    D
    x
  end
  subgraph D
    C
    y
  end
  C@{ view: collapsed }
";
    let parsed = parse_presentation(collapsed_sibling);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let layout: FlowchartLayout = serde_json::from_value(
        prepared.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
    )
    .unwrap();
    let node_ids: HashSet<&str> = layout.nodes.iter().map(|n| n.id.as_str()).collect();
    let cluster_ids: HashSet<&str> = layout.clusters.iter().map(|c| c.id.as_str()).collect();
    assert!(
        cluster_ids.contains("D"),
        "expanded sibling D must stay a cluster"
    );
    assert!(
        node_ids.contains("C"),
        "collapsed C must stay visible inside D"
    );
    assert!(node_ids.contains("y"), "member y of D must stay visible");
    assert!(
        !node_ids.contains("x"),
        "collapsed C member x must be hidden"
    );
}

#[test]
fn er_containment_cycles_render_across_all_backends() {
    let self_parent = "\
erDiagram
  subgraph A
    A
    B ||--o{ C : has
  end
";
    let upstream_e2e = "\
erDiagram
  subgraph A
    subgraph B
      A
    end
  end
  subgraph C
    D
    E ||--o{ F : has
  end
  subgraph D
    C
  end
";
    for source in [self_parent, upstream_e2e] {
        for layout in supported_layouts(true) {
            let _svg = render_svg(&with_layout(layout, source));
        }
    }

    for backend in [
        "dagre",
        #[cfg(feature = "layout-shoal")]
        "shoal",
    ] {
        use kurbo::Rect;
        use merman_render::model::ErDiagramLayout;
        use std::collections::BTreeMap;

        let parsed = parse_presentation(&with_layout(backend, upstream_e2e));
        let RenderSemanticModel::Er(model) = parsed.model() else {
            panic!("expected ER semantic model");
        };
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout: ErDiagramLayout = serde_json::from_value(
            prepared.layout_geometry_json().unwrap()["layout"]["ErDiagram"].clone(),
        )
        .unwrap();
        let frame = |x, y, width, height| Rect::from_center_size((x, y), (width, height));
        let group_frames = layout
            .clusters
            .iter()
            .map(|group| {
                (
                    group.id.as_str(),
                    frame(group.x, group.y, group.width, group.height),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let parent = |id: &str, child: Rect| {
            group_frames
                .iter()
                .filter(|&(&candidate, frame)| {
                    candidate != id
                        && frame.area() > child.area()
                        && frame.inflate(1e-6, 1e-6).contains_rect(child)
                })
                .min_by(|(_, first), (_, second)| first.area().total_cmp(&second.area()))
                .map(|(&parent, _)| parent)
        };
        let groups = group_frames
            .iter()
            .map(|(&id, &frame)| (id, parent(id, frame)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            groups,
            BTreeMap::from([("A", None), ("B", Some("A")), ("C", Some("D")), ("D", None)]),
            "{backend}"
        );
        let entities = layout
            .nodes
            .iter()
            .filter(|node| !node.is_cluster)
            .map(|node| {
                let id = node.id.as_str();
                (
                    id,
                    parent(id, frame(node.x, node.y, node.width, node.height)),
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            entities,
            BTreeMap::from([
                (model.entities["E"].id.as_str(), Some("C")),
                (model.entities["F"].id.as_str(), Some("C")),
            ]),
            "{backend}"
        );
        assert_eq!(
            layout.nodes.iter().filter(|node| !node.is_cluster).count(),
            2
        );
    }

    // Matches upstream `erDb-containment-cycle.spec.ts` case 1: self-referencing entity inside
    // its same-named subgraph must not hang or report a containment cycle.
    let self_edge = "\
erDiagram
  subgraph A
    A ||--o{ B : has
  end
";
    for layout in supported_layouts(true) {
        let parsed = parse_presentation(&with_layout(layout, self_edge));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        if let Err(err) = family::prepare(&parsed, &LayoutOptions::default(), session) {
            let msg = err.to_string();
            assert!(
                !msg.contains("cycle"),
                "ER layout `{layout}` must not fail with a containment cycle: {msg}"
            );
        }
    }
}

#[test]
fn class_namespace_disambiguation_matches_mermaid_12_4_1_across_backends() {
    let upstream_e2e = "\
classDiagram
  namespace A {
    class A
    class B
  }
  namespace C {
    namespace D {
      class C
    }
  }
  A --> B
";
    for layout in supported_layouts(false) {
        let parsed = parse_presentation(&with_layout(layout, upstream_e2e));
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let prepared = family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap_or_else(|err| panic!("class layout `{layout}` failed: {err}"));
        let geom: ClassDiagramLayout = serde_json::from_value(
            prepared.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
        )
        .unwrap();
        let cluster_a = geom
            .clusters
            .iter()
            .find(|c| c.id == "A-namespace")
            .unwrap_or_else(|| panic!("expected A-namespace cluster in `{layout}`"));
        assert_eq!(cluster_a.title, "A");
        let cluster_c = geom
            .clusters
            .iter()
            .find(|c| c.id == "C-namespace")
            .unwrap_or_else(|| panic!("expected C-namespace cluster in `{layout}`"));
        assert_eq!(cluster_c.title, "C");
        let svg = prepared
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        assert!(svg.svg().contains("<svg"));
    }

    // Taken `{id}-namespace` falls back to `{id}-namespace-1`.
    let fallback_numbered = "\
classDiagram
  class A-namespace
  namespace A {
    class A
  }
";
    let parsed = parse_presentation(fallback_numbered);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let geom: ClassDiagramLayout = serde_json::from_value(
        prepared.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
    )
    .unwrap();
    let cluster = geom
        .clusters
        .iter()
        .find(|c| c.id == "A-namespace-1")
        .expect("expected A-namespace-1 fallback cluster");
    assert_eq!(cluster.title, "A");

    // Namespace colliding with a lollipop interface ID disambiguates to `interface0-namespace`.
    let interface_collision = "\
classDiagram
  namespace interface0 {
    class A
  }
  Foo ()-- A
";
    let parsed = parse_presentation(interface_collision);
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let prepared = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let geom: ClassDiagramLayout = serde_json::from_value(
        prepared.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
    )
    .unwrap();
    let cluster = geom
        .clusters
        .iter()
        .find(|c| c.id == "interface0-namespace")
        .expect("expected interface0-namespace cluster");
    assert_eq!(cluster.title, "interface0");
}

#[test]
fn flowchart_visible_collapsed_subgraph_participates_in_cycle_detection() {
    use merman_model::families::flowchart::{FlowSubgraph, FlowchartRenderContext};
    use merman_model::presentation::{
        AuthoredPresentationMetadata, PresentationContext, PresentationDiagram,
    };
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};

    // Direct model with storage order [A, B, C] where A=[B, a1], B=[C, b1], C=[B, c1] and C is
    // collapsed. Upstream `FlowDB.getData()` walks in reverse order without skipping visible
    // collapsed C: C claims B, so B->C is rejected as a cycle, then A overrides B's parent to A.
    // C must remain a root leaf node outside B.
    let parsed_base = parse_presentation("flowchart TD\n  a1\n  b1\n  c1\n");
    let RenderSemanticModel::Flowchart(base_model) = parsed_base.model() else {
        panic!("expected Flowchart model");
    };
    let mut model = base_model.clone();
    model.subgraphs = vec![
        FlowSubgraph {
            id: "A".to_string(),
            title: "A".to_string(),
            nodes: vec!["B".to_string(), "a1".to_string()],
            dir: None,
            has_explicit_dir: false,
            label_type: Some("text".to_string()),
            classes: Vec::new(),
            styles: Vec::new(),
            metadata: None,
        },
        FlowSubgraph {
            id: "B".to_string(),
            title: "B".to_string(),
            nodes: vec!["C".to_string(), "b1".to_string()],
            dir: None,
            has_explicit_dir: false,
            label_type: Some("text".to_string()),
            classes: Vec::new(),
            styles: Vec::new(),
            metadata: None,
        },
        FlowSubgraph {
            id: "C".to_string(),
            title: "C".to_string(),
            nodes: vec!["B".to_string(), "c1".to_string()],
            dir: None,
            has_explicit_dir: false,
            label_type: Some("text".to_string()),
            classes: Vec::new(),
            styles: Vec::new(),
            metadata: Some(serde_json::json!({ "view": "collapsed" })),
        },
    ];
    let flow_ctx = FlowchartRenderContext::new(
        Default::default(),
        Default::default(),
        ["C".to_string()].into_iter().collect(),
        &model.subgraphs,
    );

    for layout in supported_layouts(false) {
        let config = MermaidConfig::from_value(serde_json::json!({ "layout": layout }));
        let diagram = PresentationDiagram::try_new(
            AuthoredPresentationMetadata {
                diagram_type: "flowchart".into(),
                config: config.clone(),
                effective_config: config,
                title: None,
            },
            RenderSemanticModel::Flowchart(model.clone()),
            PresentationContext::Flowchart(flow_ctx.clone()),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let prepared = family::prepare(&diagram, &LayoutOptions::default(), session)
            .unwrap_or_else(|err| panic!("layout `{layout}` failed: {err}"));
        let geom: FlowchartLayout = serde_json::from_value(
            prepared.layout_geometry_json().unwrap()["layout"]["FlowchartV2"].clone(),
        )
        .unwrap();
        let node_c = geom
            .nodes
            .iter()
            .find(|n| n.id == "C")
            .unwrap_or_else(|| panic!("expected visible collapsed node C in `{layout}`"));
        let cluster_b = geom
            .clusters
            .iter()
            .find(|c| c.id == "B")
            .unwrap_or_else(|| panic!("expected cluster B in `{layout}`"));
        assert!(
            !geom.nodes.iter().any(|n| n.id == "c1"),
            "hidden member c1 of collapsed C must be omitted in `{layout}`"
        );
        // C must not lie inside cluster B's frame (it is a root node, not a child of B).
        let b_left = cluster_b.x - cluster_b.width / 2.0;
        let b_right = cluster_b.x + cluster_b.width / 2.0;
        let b_top = cluster_b.y - cluster_b.height / 2.0;
        let b_bottom = cluster_b.y + cluster_b.height / 2.0;
        let c_inside_b =
            node_c.x > b_left && node_c.x < b_right && node_c.y > b_top && node_c.y < b_bottom;
        assert!(
            !c_inside_b,
            "collapsed root C must not be placed inside cluster B in `{layout}`"
        );
    }
}

#[test]
fn deep_containment_chain_observes_layout_work_budget_during_cycle_check() {
    use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};

    let depth = 40;
    let mut source = String::from("flowchart TD\n");
    // Adversarial subgraphs trying to claim earlier outer ancestors from the deepest node
    // (`G39`) after the chain `G0 -> G1 -> ... -> G39` is built in reverse storage order.
    for i in 0..20 {
        source.push_str(&format!("  subgraph G39\n    G{i}\n  end\n"));
    }
    for i in (0..depth).rev() {
        source.push_str(&format!("  subgraph G{i}\n"));
        if i + 1 < depth {
            source.push_str(&format!("    G{}\n", i + 1));
        } else {
            source.push_str("    Leaf\n");
        }
        source.push_str("  end\n");
    }

    let parsed = parse_presentation(&source);
    let tight_policy = RenderResourcePolicy::trusted_native()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 250)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(tight_policy)
        .begin_session()
        .unwrap();
    let err = family::prepare(&parsed, &LayoutOptions::default(), session)
        .err()
        .expect("tight layout work budget must interrupt adversarial ancestor walks");
    assert!(
        matches!(err, merman_render::Error::ResourceLimitExceeded(_)),
        "expected ResourceLimitExceeded, got {err:?}"
    );
}
