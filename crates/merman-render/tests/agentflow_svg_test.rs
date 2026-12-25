use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::NativeTheme;
use merman_theme_contract::v2::ThemeCompiler;
use serde_json::json;

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_stable_and_beta_headers_render_identically() {
    let source = "agentflow LR; agentflow[Plan] --> B[Ship]";
    let beta = source.replacen("agentflow", "agentflow-beta", 1);
    for backend in ["dagre", "elk"] {
        let config = json!({ "layout": backend });
        let stable = render_agentflow_config_probe(source, config.clone(), false);
        assert_eq!(stable, render_agentflow_config_probe(&beta, config, false));
        assert!(stable.1.contains("Plan") && stable.1.contains("Ship"));
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_eager_hierarchy_markers_match_upstream_definitions() {
    let fixtures = [
        (
            include_str!("../../../fixtures/agentflow/basic.mmd"),
            include_str!("../../../fixtures/upstream-svgs/agentflow/basic.svg"),
        ),
        (
            include_str!("../../../fixtures/agentflow/container-and-shapes.mmd"),
            include_str!("../../../fixtures/upstream-svgs/agentflow/container-and-shapes.svg"),
        ),
    ];
    for backend in ["elk", "dagre"] {
        for (source, upstream) in fixtures {
            let (_, svg) = render_agentflow_config_probe(source, json!({"layout": backend}), false);
            let actual = roxmltree::Document::parse(&svg).unwrap();
            let expected = roxmltree::Document::parse(upstream).unwrap();
            let mut ids = std::collections::BTreeSet::new();
            for id in actual.descendants().filter_map(|node| node.attribute("id")) {
                assert!(ids.insert(id), "{backend}: duplicate SVG id {id}");
            }
            let markers = actual
                .descendants()
                .filter(|node| node.has_tag_name("marker"))
                .collect::<Vec<_>>();
            assert_eq!(markers.len(), 14, "{backend}: eager marker registry");
            let scope = markers[0]
                .attribute("id")
                .unwrap()
                .strip_suffix("-pointEnd")
                .unwrap();
            for suffix in ["hierarchyEnd", "hierarchyStart"] {
                let marker_id = format!("{scope}-{suffix}");
                let marker = markers
                    .iter()
                    .find(|node| node.attribute("id") == Some(marker_id.as_str()))
                    .expect("hierarchy marker shares the document marker namespace");
                let reference = expected
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("marker")
                            && node.attribute("id").is_some_and(|id| id.ends_with(suffix))
                    })
                    .unwrap();
                for attribute in reference.attributes().filter(|attr| attr.name() != "id") {
                    assert_eq!(marker.attribute(attribute.name()), Some(attribute.value()));
                }
                let path = marker.children().find(|node| node.is_element()).unwrap();
                let reference_path = reference.children().find(|node| node.is_element()).unwrap();
                assert!(path.has_tag_name("path"));
                for attribute in reference_path.attributes() {
                    assert_eq!(path.attribute(attribute.name()), Some(attribute.value()));
                }
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_domain_model_projects_through_shared_svg_layout() {
    let input = r#"agentflow-beta LR
flow planner[Planner]
  prompt[Prompt]@{ shape: input, contract: "question" }
  tool[Search]@{ shape: tool }
  prompt --> tool
end
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .expect("parse agentflow")
        .expect("agentflow render model")
        .into_presentation();
    assert_eq!(parsed.metadata().diagram_type, "agentflow");
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    assert_eq!(artifact.family_kind().as_str(), "agentflow");
    let layout = artifact.layout_json().unwrap();
    assert_eq!(layout["semantic"]["type"], "agentflow");
    assert_eq!(layout["semantic"]["vertices"][0]["vertexKind"], "input");
    assert_eq!(layout["semantic"]["edges"][0]["edgeSemantic"], "sequence");
    let rendered = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("agentflow-test".to_string()),
                ..Default::default()
            },
            &SvgDebugOptions::default(),
        )
        .unwrap();
    assert!(
        rendered
            .svg()
            .contains(r#"aria-roledescription="agentflow""#)
    );
    assert!(rendered.svg().contains("prompt"));
    assert!(rendered.svg().contains("tool"));
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_connectors_and_collapsed_flows_keep_visible_routes() {
    for backend in ["elk", "dagre"] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                json!({"layout": backend}),
            ),
        );
        let parsed = engine.parse_diagram_for_render_model_sync(
            "agentflow-beta LR\nflow worker[Worker]\n甲[Input]@{shape: input}\n乙[Task]\n甲 --> 乙\n甲 --> 甲\nend\nworker@{view: collapsed}\nconnector api[API]\n甲 --> api",
            ParseOptions::strict(),
        ).unwrap().unwrap().into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let projection = artifact.layout_json().unwrap();
        let nodes = projection["layout"]["AgentflowDiagram"]["nodes"]
            .as_array()
            .unwrap();
        assert!(
            nodes.iter().any(|node| node["id"] == "worker"),
            "{backend}: missing collapsed flow"
        );
        assert!(
            nodes.iter().any(|node| node["id"] == "api"),
            "{backend}: missing connector"
        );
        assert!(
            !nodes
                .iter()
                .any(|node| node["id"] == "甲" || node["id"] == "乙"),
            "{backend}: hidden descendants escaped collapse"
        );
        let edges = projection["layout"]["AgentflowDiagram"]["edges"]
            .as_array()
            .unwrap();
        if backend == "elk" && cfg!(feature = "layout-elk") {
            assert!(
                edges
                    .iter()
                    .any(|edge| edge["from"] == "worker" && edge["to"] == "worker"),
                "{backend}: authored self-loop must survive collapse: {edges:?}"
            );
        } else {
            // Mermaid 12.2 Dagre merges self-loops only for its fixed diagram-type allowlist.
            // Agentflow retains all three helper segments after collapsed-node projection.
            for (id, from, to) in [
                ("worker-cyclic-special-1", "worker", "worker---worker---1"),
                (
                    "worker-cyclic-special-mid",
                    "worker---worker---1",
                    "worker---worker---2",
                ),
                ("worker-cyclic-special-2", "worker---worker---2", "worker"),
            ] {
                assert!(
                    edges
                        .iter()
                        .any(|edge| edge["id"] == id && edge["from"] == from && edge["to"] == to),
                    "{backend}: missing Dagre helper segment {id}: {edges:?}"
                );
            }
        }
        assert!(
            edges
                .iter()
                .any(|edge| edge["from"] == "worker" && edge["to"] == "api"),
            "{backend}: cross-boundary edge must be redirected: {edges:?}"
        );
        let svg = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        assert!(svg.svg().contains("af-kind-connector"));
        assert!(svg.svg().contains(r#"data-color-id="color-7""#));
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_nested_collapse_keeps_pinned_dagre_segments_and_label_dom_order() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct EdgeSignature {
        id: String,
        start_marker: bool,
        end_marker: bool,
        commands: String,
    }
    fn signature(svg: &str, canonical_ids: bool) -> (Vec<EdgeSignature>, Vec<String>) {
        let document = roxmltree::Document::parse(svg).unwrap();
        let paths = document
            .descendants()
            .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
            .map(|node| EdgeSignature {
                id: node.attribute("data-id").unwrap().to_owned(),
                start_marker: node.attribute("marker-start").is_some(),
                end_marker: node.attribute("marker-end").is_some(),
                commands: node
                    .attribute("d")
                    .unwrap()
                    .chars()
                    .filter(|ch| ch.is_ascii_alphabetic())
                    .collect(),
            })
            .collect();
        let label_group = document
            .descendants()
            .find(|node| node.has_tag_name("g") && node.attribute("class") == Some("edgeLabels"))
            .unwrap();
        let labels = label_group
            .children()
            .filter(roxmltree::Node::is_element)
            .map(|node| {
                if node.attribute("class") == Some("edgeLabel") {
                    node.children()
                        .find(|node| node.attribute("data-id").is_some())
                        .unwrap()
                        .attribute("data-id")
                        .unwrap()
                        .to_owned()
                } else {
                    let background = node.children().find(roxmltree::Node::is_element).unwrap();
                    assert!(background.has_tag_name("rect"));
                    assert_eq!(background.attribute("class"), Some("background"));
                    "background".to_owned()
                }
            })
            .collect();
        let mut helper_dom_ids = std::collections::HashSet::new();
        for helper_id in ["inner---inner---1", "inner---inner---2"] {
            let mut matches = document.descendants().filter(|node| {
                if canonical_ids {
                    node.attribute("data-id") == Some(helper_id)
                        && node.attribute("data-et") == Some("edge-label")
                } else {
                    node.attribute("id") == Some(helper_id)
                }
            });
            let helper = matches.next().expect("self-loop helper occurrence");
            assert!(
                matches.next().is_none(),
                "duplicate self-loop helper occurrence"
            );
            let dom_id = helper.attribute("id").unwrap();
            assert!(helper_dom_ids.insert(dom_id));
            if canonical_ids {
                let prefix = format!(
                    "{}-merman-flowchart-document-synthetic-label-",
                    document.root_element().attribute("id").unwrap(),
                );
                let ordinal = dom_id
                    .strip_prefix(&prefix)
                    .expect("helper DOM identity belongs to its canonical document owner");
                assert!(!ordinal.is_empty() && ordinal.bytes().all(|byte| byte.is_ascii_digit()));
            }
            assert_eq!(helper.attribute("class"), Some("label edgeLabel"));
            let rect = helper.children().find(roxmltree::Node::is_element).unwrap();
            assert!(rect.has_tag_name("rect"));
            assert_eq!(rect.attribute("width"), Some("0.1"));
            assert_eq!(rect.attribute("height"), Some("0.1"));
        }
        if canonical_ids {
            let ids = document
                .descendants()
                .filter_map(|node| node.attribute("id"))
                .collect::<Vec<_>>();
            assert_eq!(
                ids.len(),
                ids.iter()
                    .copied()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                "duplicate document DOM IDs"
            );
        }
        (paths, labels)
    }
    let input = include_str!("../../../fixtures/agentflow/local_nested_collapse_routes.mmd");
    let upstream =
        include_str!("../../../fixtures/upstream-svgs/agentflow/local_nested_collapse_routes.svg");
    let (layout, svg) = render_agentflow_config_probe(input, json!({}), false);
    let (paths, labels) = signature(&svg, true);
    assert_eq!((paths.clone(), labels.clone()), signature(upstream, false));
    assert_eq!(
        paths
            .iter()
            .map(|path| path.id.as_str())
            .collect::<Vec<_>>(),
        [
            "inner-cyclic-special-1",
            "inner-cyclic-special-mid",
            "inner-cyclic-special-2",
            "enter",
            "exit",
        ]
    );
    assert!(paths.iter().all(|path| !path.start_marker));
    assert_eq!(
        paths.iter().map(|path| path.end_marker).collect::<Vec<_>>(),
        [false, false, true, true, true]
    );
    assert_eq!(
        labels.len(),
        10,
        "each unmerged empty edge inserts one wrapper and background"
    );
    let graph = &layout["AgentflowDiagram"];
    assert_eq!(graph["edges"].as_array().unwrap().len(), 5);
    let nodes = graph["nodes"].as_array().unwrap();
    assert!(!nodes.iter().any(|node| node["id"] == "task"));
    assert!(
        nodes
            .iter()
            .any(|node| node["id"] == "inner" && node["is_cluster"] == false)
    );
    assert!(
        nodes
            .iter()
            .any(|node| node["id"] == "outer" && node["is_cluster"] == true)
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_parallel_dagre_loops_replace_metadata_without_moving_the_first_slots() {
    let source = "agentflow-beta LR\nA[Task]\nB[Next]\nA first@-->|first loop| A\nA ordinary@--> B\nA second@--x|second loop| A\n";
    let (layout, svg) = render_agentflow_config_probe(
        source,
        json!({"layout": "dagre", "htmlLabels": false}),
        false,
    );
    let edges = layout["AgentflowDiagram"]["edges"].as_array().unwrap();
    let expected = [
        "A-cyclic-special-1",
        "A-cyclic-special-mid",
        "A-cyclic-special-2",
        "ordinary",
    ];
    assert_eq!(
        edges
            .iter()
            .map(|edge| edge["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(edges[0]["from"], "A");
    assert_eq!(edges[0]["to"], "A---A---1");
    assert_eq!(edges[1]["from"], "A---A---1");
    assert_eq!(edges[1]["to"], "A---A---2");
    assert_eq!(edges[2]["from"], "A---A---2");
    assert_eq!(edges[2]["to"], "A");
    assert!(edges[1]["label"]["width"].as_f64().unwrap() > 0.0);
    let document = roxmltree::Document::parse(&svg).unwrap();
    let paths: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
        .collect();
    assert_eq!(
        paths
            .iter()
            .map(|path| path.attribute("data-id").unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(
        paths[..3]
            .iter()
            .all(|path| path.attribute("marker-start").is_none())
    );
    assert!(
        paths[..2]
            .iter()
            .all(|path| path.attribute("marker-end").is_none())
    );
    assert!(
        paths[2]
            .attribute("marker-end")
            .unwrap()
            .contains("crossEnd")
    );
    assert!(
        paths[3]
            .attribute("marker-end")
            .unwrap()
            .contains("pointEnd")
    );
    let labels = document
        .descendants()
        .find(|node| node.attribute("class") == Some("edgeLabels"))
        .unwrap();
    assert_eq!(
        labels
            .descendants()
            .filter_map(|node| node.attribute("data-id"))
            .collect::<Vec<_>>(),
        expected
    );
    let middle = labels
        .descendants()
        .find(|node| node.attribute("data-id") == Some("A-cyclic-special-mid"))
        .unwrap();
    let visible: String = middle
        .descendants()
        .filter(roxmltree::Node::is_text)
        .filter_map(|node| node.text())
        .collect();
    assert_eq!(
        visible, "second loop",
        "last loop metadata owns the existing helper slots"
    );
    for id in ["A-cyclic-special-1", "A-cyclic-special-2"] {
        let helper_label = labels
            .descendants()
            .find(|node| node.attribute("data-id") == Some(id))
            .unwrap();
        let visible: String = helper_label
            .descendants()
            .filter(roxmltree::Node::is_text)
            .filter_map(|node| node.text())
            .collect();
        assert!(
            visible.is_empty(),
            "only the middle self-loop segment owns its label"
        );
    }
    assert!(!svg.contains("first loop"));
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_cyclic_container_references_preserve_visible_nodes() {
    for backend in ["elk", "dagre"] {
        for collapsed in [false, true] {
            let engine = MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(
                    json!({"layout": backend}),
                ),
            );
            let view = if collapsed {
                "@{ view: collapsed }"
            } else {
                ""
            };
            let source = format!(
                "agentflow-beta\nflow A{view}\n a --> B\nend\nflow B{view}\n b --> A\nend\n"
            );
            let parsed = engine
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
            let projection = artifact.layout_json().unwrap();
            let nodes = projection["layout"]["AgentflowDiagram"]["nodes"]
                .as_array()
                .unwrap();
            assert!(!nodes.is_empty(), "{backend}, collapsed={collapsed}");
            if collapsed {
                assert_eq!(nodes.len(), 1, "{backend}");
                assert_eq!(nodes[0]["id"], "A", "{backend}");
            } else {
                assert_eq!(
                    projection["semantic"]["diagnostics"][0]["id"],
                    "CONTAINMENT_VIOLATION"
                );
            }
            let svg = artifact
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            assert!(
                svg.svg().contains(r#"data-color-id="color-7""#),
                "{backend}"
            );
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_authored_styles_links_and_animation_reach_the_svg() {
    let input = r#"agentflow-beta LR
classDef hot fill:#f1e2d3,stroke:#123abc
flow worker[Worker]
 a[Task]:::hot e@--> b[Done]
end
style b fill:#abc123
linkStyle default stroke:#314159
linkStyle 0 stroke:#271828,stroke-width:3px
e@{ animate: true, animation: fast }
click a href "https://example.com" "Open task" _blank
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    assert!(
        artifact.layout_json().unwrap()["semantic"]
            .get("presentation")
            .is_none()
    );
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    assert!(document.descendants().any(|node| {
        node.attribute("class")
            .is_some_and(|classes| classes.split_whitespace().any(|class| class == "hot"))
    }));
    assert!(document.descendants().any(|node| {
        node.tag_name().name() == "a"
            && node.attributes().any(|attribute| {
                attribute.name() == "href" && attribute.value() == "https://example.com/"
            })
    }));
    assert!(document.descendants().any(|node| {
        node.attribute("style")
            .is_some_and(|style| style.contains("#abc123"))
    }));
    let edge = document
        .descendants()
        .find(|node| node.attribute("data-id") == Some("e"))
        .expect("explicit edge id");
    assert!(
        edge.attribute("style")
            .unwrap_or_default()
            .contains("#271828")
    );
    assert!(
        edge.attribute("class")
            .unwrap_or_default()
            .contains("edge-animation-fast")
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_svg_uses_parser_assigned_dom_ordinals() {
    for (source, expected) in [
        (
            "agentflow-beta\nA\nA\nB --> C --> D\n",
            &[("A", 0), ("B", 2), ("C", 3), ("D", 4)][..],
        ),
        (
            "agentflow-beta\nA[Old]@{shape: task}\nstyle A fill:red\nconnector A[API]\nconnector A[Again]\nA@{instruction: call}\nB\n",
            &[("A", 3), ("B", 5)][..],
        ),
    ] {
        for backend in ["elk", "dagre"] {
            let engine = MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(
                    json!({"layout": backend}),
                ),
            );
            let parsed = engine
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
            let rendered = artifact
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            let document = roxmltree::Document::parse(rendered.svg()).unwrap();
            for (id, ordinal) in expected {
                let node = document
                    .descendants()
                    .find(|node| {
                        node.attribute("data-id") == Some(*id)
                            && node.attribute("data-et") == Some("node")
                    })
                    .unwrap_or_else(|| panic!("{backend}: missing {id}"));
                assert!(
                    node.attribute("id")
                        .is_some_and(|value| value.ends_with(&format!("-node-{ordinal}"))),
                    "{backend}: {id} must retain parser ordinal {ordinal}: {node:?}"
                );
            }
        }
    }
}

#[cfg(feature = "rough-svg")]
#[test]
fn agentflow_hand_drawn_containers_keep_flow_group_paint() {
    for backend in ["elk", "dagre"] {
        let engine = MermaidEngine::new().with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(
            json!({"layout": backend, "look": "handDrawn", "themeVariables": {"flowContainerStroke": "#123456"}}),
        ));
        let parsed = engine
            .parse_diagram_for_render_model_sync(
                "agentflow-beta\nflow F[Flow]\n A --> B\nend\n",
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let container = document
            .descendants()
            .find(|node| {
                node.attribute("class").is_some_and(|class| {
                    class
                        .split_whitespace()
                        .any(|class| class == "flow-cluster")
                })
            })
            .unwrap();
        let shape = container.children().find(|node| node.is_element()).unwrap();
        let paths: Vec<_> = shape
            .children()
            .filter(|node| node.has_tag_name("path"))
            .collect();
        assert_eq!(
            paths.len(),
            1,
            "{backend}: transparent container must only paint its border"
        );
        let border = paths[0];
        assert_eq!(border.attribute("fill"), Some("none"));
        assert_eq!(border.attribute("stroke"), Some("#123456"));
        assert_eq!(border.attribute("stroke-width"), Some("0.75"));
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_agentflow_collapsed_flow_paints_a_seeded_closed_outline() {
    use kurbo::{BezPath, ParamCurve, PathEl};

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S82_agentflow_multi_collapsed_html_handdrawn_dark.mmd"
    );
    let render = |seed| {
        render_agentflow_with_theme(
            source,
            agentflow_native_theme(),
            json!({"handDrawnSeed": seed}),
            RenderEnvironment::deterministic(),
        )
    };
    let outline = |svg: &str| {
        let document = roxmltree::Document::parse(svg).unwrap();
        let collapsed = agentflow_element(&document, "SubFix", "node");
        let outline = collapsed
            .descendants()
            .find(|node| node.attribute("class") == Some("merman-rough-outline"))
            .unwrap();
        assert_eq!(outline.attribute("fill"), Some("none"));
        assert!(
            collapsed
                .descendants()
                .any(|node| { node.attribute("class") == Some("collapsed-separator") })
        );
        let path = BezPath::from_svg(outline.attribute("d").unwrap()).unwrap();
        assert!(matches!(path.elements().last(), Some(PathEl::ClosePath)));
        assert_eq!(
            path.elements()
                .iter()
                .filter(|element| matches!(element, PathEl::MoveTo(_)))
                .count(),
            1
        );
        // Only compare the long straight edges, so the rounded corners cannot satisfy this.
        assert!(path.segments().any(|segment| {
            let axis = segment.end() - segment.start();
            axis.x.abs() > 30.0
                && axis.y == 0.0
                && axis.cross(segment.eval(0.5) - segment.start()).abs() > axis.hypot() * 0.1
        }));
        path
    };
    assert_ne!(outline(&render(73)), outline(&render(109)));
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_label_types_reach_html_and_svg_markdown_rendering() {
    let source = r#"agentflow-beta
A["`**bold**`"]
B["**plain**"]
C@{label: "`**literal**`", labelType: text}
"#;
    for html in [false, true] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                json!({"layout":"dagre", "htmlLabels":html}),
            ),
        );
        let parsed = engine
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let text_content = |node: roxmltree::Node<'_, '_>| {
            node.descendants()
                .filter(|node| node.is_text())
                .filter_map(|node| node.text())
                .collect::<String>()
        };
        let nodes: Vec<_> = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("g")
                    && node.attribute("class").is_some_and(|classes| {
                        classes.split_whitespace().any(|class| class == "node")
                    })
            })
            .collect();
        assert_eq!(nodes.len(), 3);
        for expected in ["bold", "**plain**", "`**literal**`"] {
            let node = nodes
                .iter()
                .copied()
                .find(|node| text_content(*node) == expected)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {expected:?}, htmlLabels={html}: {}",
                        rendered.svg()
                    )
                });
            let bold = node.descendants().any(|node| {
                if html {
                    node.has_tag_name("strong")
                } else {
                    node.has_tag_name("tspan") && node.attribute("font-weight") == Some("bold")
                }
            });
            assert_eq!(bold, expected == "bold", "{expected}, htmlLabels={html}");
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_measurement_config_wins_over_flowchart_defaults_and_overrides() {
    for backend in ["elk", "dagre"] {
        for html_labels in [false, true] {
            for flowchart in [json!({}), json!({"minNodeWidth": 10})] {
                let engine = MermaidEngine::new().with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(json!({
                        "layout": backend,
                        "htmlLabels": html_labels,
                        "agentflow": { "minNodeWidth": 300 },
                        "flowchart": flowchart
                    })),
                );
                let parsed = engine
                    .parse_diagram_for_render_model_sync(
                        "agentflow-beta\nA[Hi]\n",
                        ParseOptions::strict(),
                    )
                    .unwrap()
                    .unwrap()
                    .into_presentation();
                let session = RenderEnvironment::deterministic().begin_session().unwrap();
                let artifact =
                    family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
                let projection = artifact.layout_json().unwrap();
                let width = projection["layout"]["AgentflowDiagram"]["nodes"][0]["width"]
                    .as_f64()
                    .unwrap();
                assert!(width >= 300.0, "{backend}, html={html_labels}: {width}");
                artifact
                    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                    .unwrap();
            }
        }

        let mut dimensions = Vec::new();
        for wrapping_width in [40, 200] {
            let engine = MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(json!({
                    "layout": backend,
                    "htmlLabels": false,
                    "agentflow": { "minNodeWidth": 0, "wrappingWidth": wrapping_width },
                    "flowchart": { "minNodeWidth": 0, "wrappingWidth": 200 }
                })),
            );
            let parsed = engine
                .parse_diagram_for_render_model_sync(
                    "agentflow-beta\nA[one two three four five six seven eight nine ten]\n",
                    ParseOptions::strict(),
                )
                .unwrap()
                .unwrap()
                .into_presentation();
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
            let projection = artifact.layout_json().unwrap();
            let node = &projection["layout"]["AgentflowDiagram"]["nodes"][0];
            dimensions.push((
                node["width"].as_f64().unwrap(),
                node["height"].as_f64().unwrap(),
            ));
        }
        assert!(
            dimensions[0].0 < dimensions[1].0,
            "{backend}: {dimensions:?}"
        );
        assert!(
            dimensions[0].1 > dimensions[1].1,
            "{backend}: {dimensions:?}"
        );
    }
}
fn render_agentflow_config_probe(
    source: &str,
    config: serde_json::Value,
    frontmatter: bool,
) -> (serde_json::Value, String) {
    let (engine, source) = if frontmatter {
        (
            MermaidEngine::new(),
            format!("---\nconfig: {config}\n---\n{source}"),
        )
    } else {
        (
            MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(config),
            ),
            source.to_owned(),
        )
    };
    let parsed = engine
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let layout = artifact.layout_json().unwrap()["layout"].clone();
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap()
        .svg()
        .to_owned();
    (layout, svg)
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_viewport_and_spacing_ignore_unrelated_flowchart_settings() {
    for backend in ["dagre", "elk"] {
        for frontmatter in [false, true] {
            let source = "agentflow-beta\nA-->B\nA-->C";
            let base =
                render_agentflow_config_probe(source, json!({"layout": backend}), frontmatter);
            let polluted = render_agentflow_config_probe(
                source,
                json!({
                    "layout": backend,
                    "flowchart": {
                        "nodeSpacing": 200, "rankSpacing": 200,
                        "diagramPadding": 60, "useMaxWidth": false, "titleTopMargin": 100
                    }
                }),
                frontmatter,
            );
            assert_eq!(base, polluted, "{backend}, frontmatter={frontmatter}");
            let family = render_agentflow_config_probe(
                source,
                json!({
                    "layout": backend,
                    "agentflow": {"diagramPadding": 60, "useMaxWidth": false}
                }),
                frontmatter,
            );
            assert_eq!(base.0, family.0, "viewport options cannot move nodes");
            let base_doc = roxmltree::Document::parse(&base.1).unwrap();
            let family_doc = roxmltree::Document::parse(&family.1).unwrap();
            let bounds = |node: roxmltree::Node<'_, '_>| -> Vec<f64> {
                node.attribute("viewBox")
                    .unwrap()
                    .split_whitespace()
                    .map(|value| value.parse().unwrap())
                    .collect()
            };
            let before = bounds(base_doc.root_element());
            let after = bounds(family_doc.root_element());
            assert_eq!(
                after,
                vec![
                    before[0] - 52.0,
                    before[1] - 52.0,
                    before[2] + 104.0,
                    before[3] + 104.0
                ]
            );
            assert_eq!(base_doc.root_element().attribute("width"), Some("100%"));
            assert_ne!(family_doc.root_element().attribute("width"), Some("100%"));
            assert!(family_doc.root_element().attribute("height").is_some());
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_dagre_spacing_obeys_family_values_and_root_precedence() {
    let source = "agentflow-beta\nA-->B\nA-->C";
    let config = |family, root| {
        json!({
            "layout": "dagre", "nodeSpacing": root, "rankSpacing": root,
            "agentflow": {"nodeSpacing": family, "rankSpacing": family}
        })
    };
    let base = render_agentflow_config_probe(source, config(50, 0), false);
    let zero = render_agentflow_config_probe(source, config(0, 0), false);
    assert_eq!(base, zero);
    let wide = render_agentflow_config_probe(source, config(200, 0), false);
    assert_ne!(base.0, wide.0);
    let root = render_agentflow_config_probe(source, config(200, 50), false);
    assert_eq!(base, root);
}

#[cfg(feature = "layout-elk")]
#[test]
fn agentflow_elk_spacing_ignores_root_family_and_flowchart_overrides() {
    let source = "agentflow-beta\nflow Workers\nA-->B\nA-->C\nend\nC-->D";
    for frontmatter in [false, true] {
        let base = render_agentflow_config_probe(source, json!({"layout": "elk"}), frontmatter);
        for overrides in [
            json!({"agentflow": {"nodeSpacing": 200, "rankSpacing": 210}}),
            json!({"flowchart": {"nodeSpacing": 300, "rankSpacing": 310}}),
            json!({"nodeSpacing": 90, "rankSpacing": 110}),
            json!({
                "nodeSpacing": 90, "rankSpacing": 110,
                "agentflow": {"nodeSpacing": 200, "rankSpacing": 210},
                "flowchart": {"nodeSpacing": 300, "rankSpacing": 310}
            }),
        ] {
            let mut config = overrides.clone();
            config["layout"] = json!("elk");
            let actual = render_agentflow_config_probe(source, config, frontmatter);
            assert_eq!(base, actual, "frontmatter={frontmatter}, {overrides}");
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_title_uses_family_margin_and_matching_css_class() {
    for backend in ["dagre", "elk"] {
        for (margin, expected) in [(json!(100), "-100"), (json!(0), "0"), (json!(null), "-25")] {
            let (_, svg) = render_agentflow_config_probe(
                "---\ntitle: Heading\n---\nagentflow-beta\nA",
                json!({
                    "layout": backend,
                    "agentflow": {"titleTopMargin": margin},
                    "flowchart": {"titleTopMargin": 200}
                }),
                false,
            );
            let document = roxmltree::Document::parse(&svg).unwrap();
            let title = document
                .descendants()
                .find(|node| node.attribute("class") == Some("agentflowTitleText"))
                .unwrap();
            assert_eq!(title.attribute("y"), Some(expected), "{backend}, {margin}");
            assert!(svg.contains(".agentflowTitleText{text-anchor:middle;font-size:18px;"));
            assert!(!svg.contains("flowchartTitleText"));
        }
    }
}

fn agentflow_element<'a, 'input>(
    document: &'a roxmltree::Document<'input>,
    id: &str,
    kind: &str,
) -> roxmltree::Node<'a, 'input> {
    document
        .descendants()
        .find(|node| {
            node.attribute("data-id") == Some(id) && node.attribute("data-et") == Some(kind)
        })
        .unwrap_or_else(|| panic!("missing Agentflow {kind} {id}"))
}

#[derive(Default)]
struct AgentflowFontHost {
    requests: std::sync::Mutex<Vec<(String, merman_render::text::TextStyle)>>,
}

impl merman_render::environment::HostTextMeasurer for AgentflowFontHost {
    fn measure(
        &self,
        request: merman_render::environment::HostTextMeasurementRequest<'_>,
    ) -> merman_render::environment::HostMeasurementResult {
        self.requests
            .lock()
            .unwrap()
            .push((request.text.to_owned(), request.style.clone()));
        Ok(None)
    }
}

fn agentflow_font_environment(host: std::sync::Arc<AgentflowFontHost>) -> RenderEnvironment {
    use merman_render::environment::{
        MeasurementProfileId, TextMeasurementPhase, TextMeasurementPolicy,
        TextMeasurementProfileIdentity,
    };
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.agentflow-fonts").unwrap(),
        "1",
    )
    .unwrap();
    RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(identity, host, TextMeasurementPhase::ALL),
    )
}

fn agentflow_native_theme() -> NativeTheme {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2,
                "appearances": {"light": {
                    "seed": {"canvas": "#FFFFFF", "ink": "#141414", "accent": "#224466"},
                    "data": {"fill": ["#A1B2C3", "#B1C2D3", "#C1D2E3", "#DDDDDD", "#E6EFEE"]}
                }},
                "typography": {"sans": ["AgentFont", "sans-serif"], "base_size_px": 21}
            }"##,
            None,
        )
        .unwrap();
    NativeTheme::new(theme)
}

fn render_agentflow_with_theme(
    source: &str,
    theme: NativeTheme,
    config: serde_json::Value,
    environment: RenderEnvironment,
) -> String {
    let parsed = MermaidEngine::new()
        .with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(config))
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let session = environment.begin_session_with_native_theme(theme).unwrap();
    family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap()
    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
    .unwrap()
    .svg()
    .to_owned()
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_collapsed_label_reuses_its_prepared_owner_and_source_font() {
    let theme = agentflow_native_theme();
    let source = concat!(
        "agentflow-beta\nflow Worker[Worker]@{view: collapsed}\nA\nend\n",
        "style Worker font-family:WorkerFont,font-size:23px\n"
    );
    for backend in ["dagre", "elk"] {
        for html in [false, true] {
            let host = std::sync::Arc::new(AgentflowFontHost::default());
            let svg = render_agentflow_with_theme(
                source,
                theme.clone(),
                json!({"layout": backend, "htmlLabels": html}),
                agentflow_font_environment(host.clone()),
            );
            let document = roxmltree::Document::parse(&svg).unwrap();
            let worker = agentflow_element(&document, "Worker", "node");
            assert!(
                worker
                    .descendants()
                    .any(|node| node.attribute("style").is_some_and(|style| {
                        style.contains("font-family:WorkerFont") && style.contains("font-size:23px")
                    })),
                "{backend}, html={html}: {svg}"
            );
            assert_eq!(
                document
                    .descendants()
                    .filter(|node| node.attribute("data-et") == Some("node"))
                    .count(),
                1
            );
            let requests = host.requests.lock().unwrap();
            assert!(
                requests.iter().any(|(text, style)| {
                    text.contains("Worker")
                        && style.font_family.as_deref() == Some("WorkerFont")
                        && style.font_size == 23.0
                }),
                "{backend}, html={html}: {requests:?}"
            );
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_label_local_fonts_preserve_class_inline_and_edge_winners() {
    let theme = agentflow_native_theme();
    let source = r#"agentflow-beta LR
classDef hot font-family:ClassFont,font-size:33px
A[Alpha]:::hot -- result --> B[Beta]
C[Plain]
style B font-family:InlineFont,font-size:35px
linkStyle 0 font-family:LinkFont,font-size:37px
"#;
    for backend in ["dagre", "elk"] {
        for html in [false, true] {
            let host = std::sync::Arc::new(AgentflowFontHost::default());
            let svg = render_agentflow_with_theme(
                source,
                theme.clone(),
                json!({"layout": backend, "htmlLabels": html}),
                agentflow_font_environment(host.clone()),
            );
            let requests = host.requests.lock().unwrap();
            for (text, font, size) in [
                ("Alpha", "ClassFont", 33.0),
                ("Beta", "InlineFont", 35.0),
                ("result", "LinkFont", 37.0),
                ("Plain", "\"AgentFont\", sans-serif", 21.0),
            ] {
                assert!(
                    requests.iter().any(|(measured, style)| {
                        measured.contains(text)
                            && style.font_family.as_deref() == Some(font)
                            && style.font_size == size
                    }),
                    "{backend}, html={html}: missing {font} at {size}px: {requests:?}"
                );
                assert!(svg.contains(font));
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_xhtml_code_uses_the_native_code_stack_and_size() {
    let theme = agentflow_native_theme();
    for backend in ["dagre", "elk"] {
        let host = std::sync::Arc::new(AgentflowFontHost::default());
        let svg = render_agentflow_with_theme(
            "agentflow-beta LR\nA[\"<code>Alpha</code>\"] -- \"<code>result</code>\" --> B\n",
            theme.clone(),
            json!({"layout": backend, "htmlLabels": true}),
            agentflow_font_environment(host.clone()),
        );
        let document = roxmltree::Document::parse(&svg).unwrap();
        let requests = host.requests.lock().unwrap();
        for text in ["Alpha", "result"] {
            assert!(
                document.descendants().any(|node| {
                    node.has_tag_name("code")
                        && node.text() == Some(text)
                        && node.attribute("style").is_some_and(|style| {
                            style.contains(r#"font-family:"Consolas", monospace"#)
                        })
                }),
                "{backend}: {svg}"
            );
            assert!(
                requests.iter().any(|(measured, style)| {
                    measured.contains(text)
                        && style.font_family.as_deref() == Some(r#""Consolas", monospace"#)
                        && style.font_size == 21.0
                }),
                "{backend}: {requests:?}"
            );
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn agentflow_native_palette_follows_kind_and_preserves_source_fill() {
    let theme = agentflow_native_theme();
    let source = concat!(
        "agentflow-beta\nA[Task]\nB[Search]@{shape: tool}\nconnector C[API]\n",
        "D[Other tool]@{shape: tool}\nstyle B fill:#315273\n"
    );
    for backend in ["dagre", "elk"] {
        for look in ["classic", "neo"] {
            let svg = render_agentflow_with_theme(
                source,
                theme.clone(),
                json!({"layout": backend, "look": look, "htmlLabels": false}),
                RenderEnvironment::deterministic(),
            );
            let document = roxmltree::Document::parse(&svg).unwrap();
            for (id, color) in [
                ("A", "#B1C2D3"),
                ("B", "#315273"),
                ("C", "#E6EFEE"),
                ("D", "#A1B2C3"),
            ] {
                assert!(
                    agentflow_element(&document, id, "node")
                        .descendants()
                        .any(|node| {
                            node.attribute("style")
                                .is_some_and(|style| style.contains(&format!("fill:{color}")))
                        }),
                    "{backend}, {look}, {id}: {svg}"
                );
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_agentflow_adapts_html_and_svg_label_ink_to_authored_fills() {
    let source = r#"agentflow-beta TB
P1[Plan]@{ shape: input }
Input[Other Input]@{ shape: input }
Run[Execute Tools]@{ shape: tool }
Tool[Other Tool]@{ shape: tool }
OK[OK?]@{ shape: decision }
Check[Pass?]@{ shape: decision }
Pinned[Custom Ink]@{ shape: tool }
P1 --> Run --> OK --> Check --> Pinned --> Input --> Tool
style P1 fill:#0f172a,stroke:#38bdf8
style OK fill:#fef08a,stroke:#ca8a04
classDef bright fill:#fef08a
classDef dark fill:#1e1b4b,stroke:#818cf8
classDef custom fill:#1e1b4b,color:#64748b
class P1 bright
class Run dark
class Pinned custom
"#;
    let theme = agentflow_native_theme();
    for backend in [
        "shoal",
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
    ] {
        for html in [true, false] {
            let svg = render_agentflow_with_theme(
                source,
                theme.clone(),
                json!({"layout": backend, "look": "neo", "htmlLabels": html}),
                RenderEnvironment::deterministic(),
            );
            let document = roxmltree::Document::parse(&svg).unwrap();
            let label_style = |id| {
                agentflow_element(&document, id, "node")
                    .descendants()
                    .find(|element| element.has_tag_name(if html { "span" } else { "text" }))
                    .unwrap_or_else(|| panic!("{backend}, html={html}: missing label for {id}"))
                    .attribute("style")
                    .unwrap_or_default()
            };
            let property = if html { "color" } else { "fill" };
            for (id, control, fill) in [("P1", "Input", "#0f172a"), ("Run", "Tool", "#1e1b4b")] {
                assert!(
                    agentflow_element(&document, id, "node")
                        .descendants()
                        .filter(|element| element.has_tag_name("polygon"))
                        .any(|element| element
                            .attribute("style")
                            .unwrap_or_default()
                            .contains(&format!("fill:{fill} !important")))
                );
                if backend == "shoal" {
                    assert!(label_style(id).contains(&format!("{property}:#FFFFFF !important")));
                } else {
                    assert_eq!(
                        label_style(id),
                        label_style(control),
                        "{backend}, html={html}: {id}"
                    );
                }
            }
            assert_eq!(
                label_style("OK"),
                label_style("Check"),
                "{backend}, html={html}"
            );
            if backend == "shoal" {
                assert!(label_style("Pinned").contains(&format!("{property}:#64748b !important")));
            }
        }
    }
}
