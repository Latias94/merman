#![cfg(feature = "layout-cytoscape")]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::Error;
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::model::ArchitectureDiagramLayout;
use merman_render::resources::{
    RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
};

#[cfg(windows)]
const DEEP_GROUP_LAYOUT_STACK_SIZE: usize = 512 * 1024;
#[cfg(not(windows))]
const DEEP_GROUP_LAYOUT_STACK_SIZE: usize = 128 * 1024;

fn layout_architecture(text: &str) -> ArchitectureDiagramLayout {
    let engine = MermaidEngine::new();
    layout_architecture_with_engine(&engine, text)
}

fn layout_architecture_with_engine(
    engine: &MermaidEngine,
    text: &str,
) -> ArchitectureDiagramLayout {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let parsed = engine
        .parse_diagram_for_render_model_sync(text, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("layout ok");
    let projection = artifact.layout_json().expect("serialize layout");
    serde_json::from_value(projection["layout"]["ArchitectureDiagram"].clone())
        .expect("architecture layout projection")
}

fn node_center(layout: &ArchitectureDiagramLayout, id: &str) -> (f64, f64) {
    let node = layout
        .nodes
        .iter()
        .find(|n| n.id == id)
        .unwrap_or_else(|| panic!("missing node {id}"));
    (node.x + node.width / 2.0, node.y + node.height / 2.0)
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_architecture_separates_marked_arrivals_on_one_junction_face() {
    let layout = layout_architecture(
        "---\nconfig:\n  layout: shoal\n---\narchitecture-beta\n\
         service first[First]\nservice second[Second]\njunction join\n\
         first:R -[Events]-> L:join\nsecond:R -[Retries]-> L:join\n",
    );
    let center = node_center(&layout, "join");
    let junction = layout.nodes.iter().find(|node| node.id == "join").unwrap();
    let mut contacts = Vec::new();
    for edge in &layout.edges {
        let contact = edge.points.last().unwrap();
        assert!(contact.x < center.0, "{edge:?}");
        assert!((contact.y - center.1).abs() <= junction.height / 2.0);
        contacts.push(contact.y);
    }
    assert_eq!(contacts.len(), 2);
    assert!((contacts[0] - contacts[1]).abs() >= 12.0, "{contacts:?}");
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_architecture_seats_group_service_ports_on_the_authored_rows_and_columns() {
    for (side, opposite, alignment) in [
        ('R', 'L', "column"),
        ('L', 'R', "column"),
        ('T', 'B', "row"),
        ('B', 'T', "row"),
    ] {
        let source = format!(
            "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\narchitecture-beta\n\
             group outer\ngroup inner in outer\n\
             service first(server)[First] in inner\n\
             service second(server)[Second] in inner\nservice external(server)[External]\n\
             align {alignment} first second\n\
             first{{group}}:{side} --> {opposite}:external\n\
             second{{group}}:{side} --> {opposite}:external\n"
        );
        let layout = layout_architecture(&source);
        let group = layout.nodes.iter().find(|node| node.id == "inner").unwrap();
        let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-7, "{side}: {a} vs {b}");
        for edge in &layout.edges {
            assert_eq!(edge.from_cluster.as_deref(), Some("inner"));
            assert_eq!(edge.to_cluster, None);
            let port = &edge.points[0];
            let (x, y) = node_center(&layout, &edge.from);
            match side {
                'R' | 'L' => {
                    close(port.y, y);
                    close(
                        port.x,
                        group.x + if side == 'R' { group.width } else { 0.0 },
                    );
                }
                _ => {
                    close(port.x, x);
                    close(
                        port.y,
                        group.y + if side == 'B' { group.height } else { 0.0 },
                    );
                }
            }
        }
    }
}

fn center_distance(layout: &ArchitectureDiagramLayout, a: &str, b: &str) -> f64 {
    let (ax, ay) = node_center(layout, a);
    let (bx, by) = node_center(layout, b);
    ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt()
}

fn position_signature(layout: &ArchitectureDiagramLayout) -> Vec<(String, i64, i64)> {
    let mut sig: Vec<(String, i64, i64)> = layout
        .nodes
        .iter()
        .map(|n| {
            (
                n.id.clone(),
                (n.x * 1000.0).round() as i64,
                (n.y * 1000.0).round() as i64,
            )
        })
        .collect();
    sig.sort();
    sig
}

fn fcose_compound_size(layout: &ArchitectureDiagramLayout, id: &str) -> (f64, f64) {
    let bounds = layout
        .fcose_compound_bounds
        .iter()
        .find(|b| b.id == id)
        .unwrap_or_else(|| panic!("missing fcose compound bounds for {id}"));
    (
        bounds.bounds.max_x - bounds.bounds.min_x,
        bounds.bounds.max_y - bounds.bounds.min_y,
    )
}

fn cytoscape_service_union_size(layout: &ArchitectureDiagramLayout, id: &str) -> (f64, f64) {
    let bounds = layout
        .cytoscape_service_bounds
        .iter()
        .find(|b| b.id == id)
        .unwrap_or_else(|| panic!("missing cytoscape service bounds for {id}"));
    assert!(
        bounds.label_bounds.is_some(),
        "expected {id} to preserve a label contribution phase"
    );
    (
        bounds.union_bounds.max_x - bounds.union_bounds.min_x,
        bounds.union_bounds.max_y - bounds.union_bounds.min_y,
    )
}

fn with_architecture_config(diagram: &str, config: &str) -> String {
    format!("%%{{init: {{\"architecture\": {config}}}}}%%\n{diagram}")
}

fn deep_group_chain_diagram(depth: usize) -> String {
    let mut lines = vec![
        r#"%%{init: {"architecture": {"numIter": 1, "randomize": false}}}%%"#.to_string(),
        "architecture-beta".to_string(),
    ];
    for i in 0..depth {
        let parent = if i > 0 {
            format!(" in g{}", i - 1)
        } else {
            Default::default()
        };
        lines.push(format!("  group g{i}(cloud)[G{i}]{parent}"));
    }
    lines.push(format!("  service leaf(server)[Leaf] in g{}", depth - 1));
    lines.join("\n")
}

fn chain_diagram() -> &'static str {
    r#"architecture-beta
  group app(cloud)[App]
  service a(server)[A] in app
  service b(server)[B] in app
  service c(server)[C] in app
  service d(server)[D] in app
  a:R -- L:b
  b:R -- L:c
  c:R -- L:d
"#
}

fn disconnected_diagram() -> &'static str {
    r#"architecture-beta
  service a(server)[A]
  service b(server)[B]
  service c(server)[C]
  service d(server)[D]
"#
}

#[test]
fn architecture_default_layout_options_execute_fcose_layout() {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let engine = MermaidEngine::new();
    let parsed = engine
        .parse_diagram_for_render_model_sync(chain_diagram(), ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();

    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("layout ok");
    let json = artifact.layout_json().expect("serialize layout");
    let layout: ArchitectureDiagramLayout =
        serde_json::from_value(json["layout"]["ArchitectureDiagram"].clone())
            .expect("architecture layout projection");

    assert!(
        layout
            .nodes
            .iter()
            .any(|node| node.x.abs() > f64::EPSILON || node.y.abs() > f64::EPSILON),
        "default options must execute FCoSE instead of leaving every node at the origin"
    );
    for (index, left) in layout.nodes.iter().enumerate() {
        for right in &layout.nodes[index + 1..] {
            let overlaps = left.x < right.x + right.width
                && right.x < left.x + left.width
                && left.y < right.y + right.height
                && right.y < left.y + left.height;
            assert!(
                !overlaps,
                "default FCoSE layout must separate {} and {}",
                left.id, right.id
            );
        }
    }
}

#[test]
fn architecture_single_node_budget_includes_compound_topology_setup() {
    let source = r#"%%{init: {"architecture": {"numIter": 5, "randomize": false}}}%%
architecture-beta
  service api(server)[API]
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let exact_session = RenderEnvironment::deterministic()
        .with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 55)
                .unwrap(),
        )
        .begin_session()
        .unwrap();

    family::prepare(&parsed, &LayoutOptions::default(), exact_session)
        .expect("the exact public FCoSE work budget should be accepted");

    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let below_session = RenderEnvironment::deterministic()
        .with_resource_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 54)
                .unwrap(),
        )
        .begin_session()
        .unwrap();
    let error = match family::prepare(&parsed, &LayoutOptions::default(), below_session) {
        Ok(_) => panic!("a below-exact FCoSE work budget must be rejected"),
        Err(error) => error,
    };
    let Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected a layout work resource error");
    };
    assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
    assert_eq!(limit.phase, ResourceLimitPhase::LayoutModel);
    assert_eq!(limit.limit, "max_layout_work_units");
    assert_eq!(limit.actual, 55);
    assert_eq!(limit.max, 54);
}

#[test]
fn architecture_conflicting_row_hints_fail_before_svg_projection() {
    let source = r#"architecture-beta
  service a(server)[A]
  service b(server)[B]
  align row a b
  align row b a
"#;
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let engine = MermaidEngine::new();
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let error = match family::prepare(&parsed, &LayoutOptions::default(), session) {
        Ok(_) => panic!("contradictory row constraints must fail at layout"),
        Err(error) => error,
    };

    assert!(
        error
            .to_string()
            .contains("horizontal constraints are infeasible"),
        "unexpected error: {error}"
    );
}

#[test]
fn architecture_parse_for_render_model_handles_deep_group_chain() {
    const DEPTH: usize = 64;
    let source = deep_group_chain_diagram(DEPTH);
    let engine = MermaidEngine::new();
    let handle = std::thread::Builder::new()
        .name("architecture-deep-group-parse".to_string())
        .stack_size(128 * 1024)
        .spawn(move || {
            engine
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .expect("parse ok")
                .expect("diagram detected")
                .into_presentation();
        })
        .expect("spawn architecture deep group parse test");
    handle
        .join()
        .expect("architecture deep group parse should finish without stack overflow");
}

#[test]
fn architecture_layout_handles_deep_group_chain() {
    const DEPTH: usize = 64;
    for depth in [1, DEPTH] {
        let source = deep_group_chain_diagram(depth);
        let engine = MermaidEngine::new();
        let handle = std::thread::Builder::new()
            .name("architecture-deep-group-layout".to_string())
            // Exercise both fixed preparation overhead and input-depth-dependent traversal.
            .stack_size(DEEP_GROUP_LAYOUT_STACK_SIZE)
            .spawn(move || layout_architecture_with_engine(&engine, &source))
            .expect("spawn architecture deep group layout test");
        let layout = handle
            .join()
            .expect("architecture deep group layout should finish without stack overflow");

        assert!(
            layout.nodes.iter().any(|node| node.id == "leaf"),
            "expected deepest service to remain in Architecture layout"
        );
        assert!(
            layout
                .fcose_compound_bounds
                .iter()
                .any(|bounds| bounds.id == format!("g{}", depth - 1)),
            "expected deepest group to preserve FCoSE compound bounds"
        );
    }
}

#[test]
fn architecture_default_fcose_layout_is_deterministic() {
    let first = layout_architecture(chain_diagram());
    let second = layout_architecture(chain_diagram());

    assert_eq!(position_signature(&first), position_signature(&second));
}

#[test]
fn architecture_layout_exposes_fcose_compound_bounds_by_group_id() {
    let layout = layout_architecture(chain_diagram());

    assert_eq!(layout.fcose_compound_bounds.len(), 1);
    let (width, height) = fcose_compound_size(&layout, "app");
    assert!(
        width > 80.0 && height > 80.0,
        "expected FCoSE compound bounds to include child graph padding, got {width:.3}x{height:.3}"
    );
}

#[test]
fn architecture_layout_exposes_cytoscape_service_child_bounds_by_service_id() {
    let layout = layout_architecture(
        r#"architecture-beta
  group app(cloud)[App]
  service gateway(server)[A very long gateway label for group sizing] in app
"#,
    );

    let service = layout
        .cytoscape_service_bounds
        .iter()
        .find(|b| b.id == "gateway")
        .expect("gateway service bounds");
    assert_eq!(service.in_group.as_deref(), Some("app"));
    let metrics = service
        .label_metrics
        .as_ref()
        .expect("gateway service label metrics");
    assert!(
        metrics.text_width > 80.0 && metrics.half_width > 40.0,
        "expected raw label metrics to be exposed for service contribution audit, got text_width={:.3} half_width={:.3}",
        metrics.text_width,
        metrics.half_width
    );
    assert_eq!(metrics.half_width, metrics.text_width / 2.0);
    let (width, height) = cytoscape_service_union_size(&layout, "gateway");
    assert!(
        width > 80.0 && height > 80.0,
        "expected label contribution to expand service child union, got {width:.3}x{height:.3}"
    );
}

#[test]
fn architecture_ideal_edge_length_multiplier_changes_same_group_spacing() {
    let diagram = r#"architecture-beta
  group app(cloud)[App]
  service a(server)[A] in app
  service b(server)[B] in app
  a:R -- L:b
"#;

    let default_layout = layout_architecture(diagram);
    let roomy_layout = layout_architecture(&with_architecture_config(
        diagram,
        r#"{"idealEdgeLengthMultiplier": 3}"#,
    ));

    let default_distance = center_distance(&default_layout, "a", "b");
    let roomy_distance = center_distance(&roomy_layout, "a", "b");
    assert!(
        roomy_distance > default_distance * 1.25,
        "expected higher idealEdgeLengthMultiplier to spread same-group nodes: default={default_distance:.3}, roomy={roomy_distance:.3}"
    );
}

#[test]
fn architecture_randomize_and_node_separation_change_layout() {
    let compact = layout_architecture(&with_architecture_config(
        disconnected_diagram(),
        r#"{"randomize": true, "nodeSeparation": 75}"#,
    ));
    let spread = layout_architecture(&with_architecture_config(
        disconnected_diagram(),
        r#"{"randomize": true, "nodeSeparation": 180}"#,
    ));

    assert_ne!(
        position_signature(&compact),
        position_signature(&spread),
        "expected nodeSeparation to affect randomized Architecture FCoSE layout"
    );
}

#[test]
fn architecture_num_iter_changes_layout_budget() {
    let early_stop = layout_architecture(&with_architecture_config(
        chain_diagram(),
        r#"{"numIter": 25}"#,
    ));
    let default_budget = layout_architecture(chain_diagram());

    assert_ne!(
        position_signature(&early_stop),
        position_signature(&default_budget),
        "expected numIter to affect Architecture FCoSE convergence budget"
    );
}

#[test]
fn architecture_edge_elasticity_changes_same_group_layout() {
    let loose = layout_architecture(&with_architecture_config(
        chain_diagram(),
        r#"{"edgeElasticity": 0.05, "numIter": 80}"#,
    ));
    let stiff = layout_architecture(&with_architecture_config(
        chain_diagram(),
        r#"{"edgeElasticity": 0.9, "numIter": 80}"#,
    ));

    assert_ne!(
        position_signature(&loose),
        position_signature(&stiff),
        "expected edgeElasticity to affect same-group Architecture FCoSE layout"
    );
}

#[test]
fn architecture_fcose_rerun_resets_repulsion_deduplication_scratch() {
    let layout = layout_architecture(include_str!(
        "../../../fixtures/architecture/stress_architecture_many_small_groups_025.mmd"
    ));
    let min_x = layout
        .nodes
        .iter()
        .map(|node| node.x)
        .fold(f64::INFINITY, f64::min);
    let max_x = layout
        .nodes
        .iter()
        .map(|node| node.x)
        .fold(f64::NEG_INFINITY, f64::max);

    // The bundled Mermaid 11.16 SVG places the outer services at
    // x=-277.2026220743501 and x=277.2026220743501. Reusing the first run's FR-grid
    // visit markers in the second run silently drops compound repulsion pairs and
    // contracts this span by about 135px.
    let span_millipixels = ((max_x - min_x) * 1000.0).round() as i64;
    assert_eq!(span_millipixels, 554_405);
}
