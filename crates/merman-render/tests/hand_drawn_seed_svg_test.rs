#[allow(unused_imports)]
use crate::common;
use futures::executor::block_on;

use common::legacy_init_theme_compat_engine;
use merman_core::ParseOptions;
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use serde_json::{Value, json};

fn render_svg(diagram_id: &str, source: &str) -> String {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let engine = legacy_init_theme_compat_engine();
    let parsed = block_on(engine.parse_diagram_for_render_model(source, ParseOptions::default()))
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();

    let layout_options = LayoutOptions::headless_svg_defaults();
    let artifact = family::prepare(&parsed, &layout_options, session).expect("layout ok");

    artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some(diagram_id.to_string()),
                ..SvgRenderOptions::default()
            },
            &SvgDebugOptions::default(),
        )
        .expect("render svg")
        .svg()
        .to_owned()
}

fn source_with_init(init: Value, diagram: &str) -> String {
    format!("%%{{init: {init}}}%%\n{diagram}")
}

fn assert_seeded_svg_contract<F>(
    family: &str,
    diagram_id: &str,
    source_for_seed: F,
    expected_fragments: &[&str],
) where
    F: Fn(u64) -> String,
{
    let seed_7 = render_svg(diagram_id, &source_for_seed(7));
    let seed_7_again = render_svg(diagram_id, &source_for_seed(7));
    let seed_8 = render_svg(diagram_id, &source_for_seed(8));

    assert_eq!(
        seed_7, seed_7_again,
        "same handDrawnSeed should keep {family} rough SVG deterministic"
    );
    assert_ne!(
        seed_7, seed_8,
        "different handDrawnSeed should change visible {family} rough paths"
    );

    for expected in expected_fragments {
        assert!(
            seed_7.contains(expected),
            "{family} seed proof should include visible fragment {expected:?}: {seed_7}"
        );
    }
}

fn path_chunk_by_data_id<'a>(svg: &'a str, data_id: &str) -> &'a str {
    let semantic_attrs = format!(r#"data-et="edge" data-id="{data_id}""#);
    let semantic_start = svg.find(&semantic_attrs).expect("semantic edge id");
    let path_start = svg[..semantic_start].rfind("<path ").expect("path start");
    let path_end =
        svg[semantic_start..].find("/>").expect("path end") + semantic_start + "/>".len();
    &svg[path_start..path_end]
}

fn cluster_shape_chunk<'a>(svg: &'a str, data_id: &str) -> &'a str {
    let semantic_attrs = format!(r#"data-id="{data_id}" data-et="cluster""#);
    let semantic_start = svg.find(&semantic_attrs).expect("semantic cluster id");
    let start = svg[..semantic_start]
        .rfind(r#"<g class="cluster""#)
        .expect("cluster start");
    let shape_end = svg[semantic_start..]
        .find(r#"<g class="cluster-label""#)
        .expect("cluster label start")
        + semantic_start;
    &svg[start..shape_end]
}

fn node_shape_chunk<'a>(svg: &'a str, data_id: &str) -> &'a str {
    let semantic_attrs = format!(r#"data-id="{data_id}" data-et="node""#);
    let semantic_start = svg.find(&semantic_attrs).expect("semantic node id");
    let node_start = svg[..semantic_start].rfind("<g ").expect("node start");
    let label_start = svg[semantic_start..]
        .find(r#"<g class="label""#)
        .map(|idx| semantic_start + idx)
        .expect("node label start");
    &svg[node_start..label_start]
}

fn first_path_d(chunk: &str) -> &str {
    let marker = r#"<path d=""#;
    let d_start = chunk.find(marker).expect("first path") + marker.len();
    let d_end = chunk[d_start..].find('"').expect("first path d end") + d_start;
    &chunk[d_start..d_end]
}

fn path_element_count(chunk: &str) -> usize {
    chunk.matches(r#"<path d=""#).count()
}

fn first_svg_move_y(d: &str) -> f64 {
    let rest = d.strip_prefix('M').expect("path starts with move");
    rest.split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .nth(1)
        .expect("move y")
        .parse::<f64>()
        .expect("move y number")
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_hand_drawn_basic_rect_uses_rough_node_wrapper_and_hachure_paths() {
    let source_for_seed = |seed| {
        source_with_init(
            json!({
                "look": "handDrawn",
                "handDrawnSeed": seed,
                "themeVariables": {
                    "mainBkg": "#f8fafc",
                    "nodeBorder": "#ef4444"
                }
            }),
            r#"flowchart TD
  A[Start]
"#,
        )
    };

    let seed_7 = render_svg("flowchart-hand-rect", &source_for_seed(7));
    let seed_7_again = render_svg("flowchart-hand-rect", &source_for_seed(7));
    let seed_8 = render_svg("flowchart-hand-rect", &source_for_seed(8));

    assert_eq!(
        seed_7, seed_7_again,
        "same handDrawnSeed should keep basic Flowchart node rough paths deterministic"
    );
    assert_ne!(
        seed_7, seed_8,
        "different handDrawnSeed should change the visible basic Flowchart node rough paths"
    );
    let node = node_shape_chunk(&seed_7, "A");
    assert!(
        node.starts_with(r#"<g class="rough-node default""#),
        "hand-drawn basic node should use Mermaid's rough-node wrapper class: {node}"
    );
    assert!(
        !node.starts_with(r#"<g class="node default""#),
        "hand-drawn basic node should not keep the classic node wrapper class: {node}"
    );
    assert!(
        seed_7.contains(r#"<g class="basic label-container" style=""><path d=""#)
            && seed_7.contains(
                r##"stroke="#f8fafc" stroke-width="1.5" fill="none" stroke-dasharray="0 0"/><path d=""##
            )
            && seed_7.contains(
                r##"stroke="#ef4444" stroke-width="1.3" fill="none" stroke-dasharray="0 0"/>"##
            ),
        "hand-drawn basic node should render RoughJS hachure fill and outline paths: {seed_7}"
    );
    assert!(
        !seed_7.contains(r#"<rect class="basic label-container""#),
        "hand-drawn basic node should not fall back to a plain rect: {seed_7}"
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_hand_drawn_decision_hachure_keeps_diamond_silhouette() {
    let svg = render_svg(
        "flowchart-hand-decision",
        &source_with_init(
            json!({
                "look": "handDrawn",
                "handDrawnSeed": 7,
                "theme": "dark"
            }),
            r#"flowchart TB
  A{Decision}
"#,
        ),
    );

    let chunk = node_shape_chunk(&svg, "A");
    assert!(
        chunk.starts_with(r#"<g class="rough-node default""#),
        "hand-drawn decision should render through the rough-node wrapper: {chunk}"
    );

    let first_y = first_svg_move_y(first_path_d(chunk));
    assert!(
        first_y > -100.0 && first_y < -75.0,
        "hand-drawn decision hachure should start at the top vertex with Mermaid 12 fill settings; y={first_y}: {chunk}"
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_hand_drawn_high_risk_shapes_keep_hachure_starts_in_bounds() {
    let svg = render_svg(
        "flowchart-hand-risk-shapes",
        &source_with_init(
            json!({
                "look": "handDrawn",
                "handDrawnSeed": 7,
                "theme": "dark"
            }),
            r#"flowchart LR
  D@{ shape: diam, label: "diam" }
  H@{ shape: hex, label: "hex" }
  LR@{ shape: lean-r, label: "lean-r" }
  LL@{ shape: lean-l, label: "lean-l" }
  TB@{ shape: trap-b, label: "trap-b" }
  TT@{ shape: trap-t, label: "trap-t" }
  R@{ shape: rounded, label: "rounded" }
  S@{ shape: stadium, label: "stadium" }
  D --> H --> LR --> LL --> TB --> TT --> R --> S
"#,
        ),
    );

    for (node_id, min_y, max_y) in [
        ("D", -100.0, -75.0),
        ("H", -65.0, -20.0),
        ("LR", -65.0, -20.0),
        ("LL", -65.0, -20.0),
        ("TB", -65.0, -20.0),
        ("TT", -80.0, -30.0),
        ("R", -50.0, -5.0),
        ("S", -35.0, 10.0),
    ] {
        let chunk = node_shape_chunk(&svg, node_id);
        assert!(
            chunk.contains(r#"class="rough-node"#),
            "{node_id} should render through the rough-node wrapper: {chunk}"
        );
        assert_eq!(
            path_element_count(chunk),
            2,
            "{node_id} should render one hachure fill path and one rough outline path: {chunk}"
        );

        assert!(
            chunk.contains(r#"stroke-width="1.5" fill="none" stroke-dasharray="0 0""#),
            "{node_id} hachure fill must use Mermaid 12's 1.5px fillWeight: {chunk}"
        );

        let first_y = first_svg_move_y(first_path_d(chunk));
        assert!(
            first_y > min_y && first_y < max_y,
            "{node_id} hachure start should stay within the expected local shape band; y={first_y}: {chunk}"
        );
    }
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_hand_drawn_class_default_styles_reach_rough_nodes() {
    let svg = render_svg(
        "flowchart-hand-class",
        &source_with_init(
            json!({
                "look": "handDrawn",
                "themeVariables": {
                    "mainBkg": "#ececff",
                    "nodeBorder": "#9370db"
                }
            }),
            r#"graph TD
  A[myClass1] --> B[default]
  classDef default stroke-width:2px,fill:none,stroke:silver
  classDef myClass1 color:#0000ff
  class A myClass1
"#,
        ),
    );

    assert!(
        svg.contains(r#"class="rough-node default myClass1""#),
        "classDef default should keep hand-drawn rough-node wrappers and attached classes: {svg}"
    );
    assert!(
        svg.contains(r#"stroke="silver" stroke-width="2""#),
        "classDef default stroke should reach the hand-drawn rough path: {svg}"
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_hand_drawn_seed_controls_visible_rough_paths() {
    assert_seeded_svg_contract(
        "Flowchart",
        "flowchart-seed",
        |seed| {
            source_with_init(
                json!({
                    "look": "handDrawn",
                    "handDrawnSeed": seed,
                    "themeVariables": {
                        "mainBkg": "#f8fafc",
                        "nodeBorder": "#ef4444",
                        "lineColor": "#0f172a",
                        "strokeWidth": 3
                    }
                }),
                r#"flowchart TD
  A{{Hex}}
"#,
            )
        },
        &[
            r#"data-look="handDrawn" data-id="A" data-et="node""#,
            r#"<g transform="translate"#,
            r##"stroke="#f8fafc" stroke-width="1.5" fill="none" stroke-dasharray="0 0""##,
            r##"stroke="#ef4444" stroke-width="3" fill="none" stroke-dasharray="0 0""##,
        ],
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_preserves_javascript_seed_arithmetic_before_imul_coercion() {
    let source_for_seed = |seed: Value| {
        source_with_init(
            json!({
                "look": "handDrawn",
                "handDrawnSeed": seed
            }),
            "flowchart TD\n  A[Start]\n",
        )
    };

    let negative = render_svg("flowchart-js-seed", &source_for_seed(serde_json::json!(-1)));
    let uint32_equivalent = render_svg(
        "flowchart-js-seed",
        &source_for_seed(serde_json::json!(u32::MAX)),
    );
    assert_eq!(
        negative, uint32_equivalent,
        "this rectangle path does not create RoughJS' second-stroke clone, so -1 and u32::MAX share the same base Math.imul stream"
    );

    let fractional = render_svg(
        "flowchart-js-seed",
        &source_for_seed(serde_json::json!(1.75)),
    );
    let truncated = render_svg("flowchart-js-seed", &source_for_seed(serde_json::json!(1)));
    assert_eq!(fractional, truncated);

    let power_of_two = render_svg(
        "flowchart-js-seed",
        &source_for_seed(serde_json::json!(4_294_967_296_u64)),
    );
    let falsy_zero = render_svg("flowchart-js-seed", &source_for_seed(serde_json::json!(0)));
    assert_ne!(
        power_of_two, falsy_zero,
        "2^32 is truthy and yields one zero imul sample before fallback; zero is operation-owned"
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn flowchart_svg_hand_drawn_seed_controls_edge_and_cluster_rough_paths() {
    let source_for_seed = |seed| {
        source_with_init(
            json!({
                "look": "handDrawn",
                "handDrawnSeed": seed,
                "themeVariables": {
                    "clusterBkg": "#f8fafc",
                    "clusterBorder": "#ef4444",
                    "mainBkg": "#e0f2fe",
                    "nodeBorder": "#0369a1"
                }
            }),
            r#"flowchart LR
subgraph Group
  A[Start] --> B{Choose}
end
B --> C[Done]
linkStyle 0 stroke:#123456,stroke-width:2px
"#,
        )
    };

    let seed_7 = render_svg("flowchart-seed-surfaces", &source_for_seed(7));
    let seed_7_again = render_svg("flowchart-seed-surfaces", &source_for_seed(7));
    let seed_8 = render_svg("flowchart-seed-surfaces", &source_for_seed(8));

    assert_eq!(
        seed_7, seed_7_again,
        "same handDrawnSeed should keep Flowchart edge and cluster rough SVG deterministic"
    );

    let edge_7 = path_chunk_by_data_id(&seed_7, "L_A_B_0");
    let edge_8 = path_chunk_by_data_id(&seed_8, "L_A_B_0");
    assert_ne!(
        edge_7, edge_8,
        "different handDrawnSeed should change the visible rough edge path"
    );
    assert!(
        edge_7.contains("transition")
            && edge_7.contains(
                r#"marker-end="url(#flowchart-seed-surfaces-merman-flowchart-document_flowchart-v2-pointEnd_stroke__123456)""#
            )
            && edge_7.contains(r#"data-look="handDrawn""#),
        "hand-drawn edge should keep Mermaid transition class, marker, and data attributes: {edge_7}"
    );
    assert!(
        seed_7.contains(
            r#"id="flowchart-seed-surfaces-merman-flowchart-document_flowchart-v2-pointEnd_stroke__123456""#
        )
            && !seed_7.contains(
                r##"id="flowchart-seed-surfaces-merman-flowchart-document_flowchart-v2-pointEnd_stroke__123456" class="marker flowchart-v2" viewBox="0 0 10 10" refX="5" refY="5" markerUnits="userSpaceOnUse" markerWidth="8" markerHeight="8" orient="auto"><path d="M 0 0 L 10 5 L 0 10 z" class="arrowMarkerPath" style="stroke-width: 1; stroke-dasharray: 1, 0;" stroke="#123456" fill="#123456"/>"##
            ),
        "hand-drawn colored marker ids should follow Mermaid's raw stroke token without inline sanitized color attrs"
    );

    let cluster_7 = cluster_shape_chunk(&seed_7, "Group");
    let cluster_8 = cluster_shape_chunk(&seed_8, "Group");
    assert_ne!(
        cluster_7, cluster_8,
        "different handDrawnSeed should change the visible rough cluster path"
    );

    assert!(
        cluster_7.contains("<path ") && !cluster_7.contains("<rect "),
        "hand-drawn cluster should use a rough path group instead of a plain rect: {cluster_7}"
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn class_svg_hand_drawn_seed_controls_visible_rough_paths() {
    assert_seeded_svg_contract(
        "Class",
        "class-seed",
        |seed| {
            source_with_init(
                json!({
                    "look": "handDrawn",
                    "handDrawnSeed": seed,
                    "themeVariables": {
                        "mainBkg": "#f8fafc",
                        "nodeBorder": "#ef4444",
                        "lineColor": "#0f172a"
                    }
                }),
                r#"classDiagram
  A --> B
  class A {
    +start()
  }
"#,
            )
        },
        &[
            r#"class="rough-node default" id="class-seed-classId-A-0""#,
            r#"class="edge-thickness-normal edge-pattern-solid transition relation""#,
            r##"stroke="#000" stroke-width="1" fill="none""##,
            r##"stroke="#f8fafc" stroke-width="1.5""##,
            r##"stroke="#ef4444" stroke-width="1.3""##,
        ],
    );
}

#[cfg(all(feature = "layout-elk", feature = "rough-svg"))]
#[test]
fn er_svg_hand_drawn_seed_controls_visible_rough_paths() {
    assert_seeded_svg_contract(
        "ER",
        "er-seed",
        |seed| {
            source_with_init(
                json!({
                    "handDrawnSeed": seed,
                    "themeVariables": {
                        "mainBkg": "#eff6ff",
                        "nodeBorder": "#2563eb"
                    }
                }),
                r#"erDiagram
  CUSTOMER {
    string id
    string name
  }
  ORDER {
    string id
  }
  CUSTOMER ||--o{ ORDER : places
"#,
            )
        },
        &[
            r#"id="er-seed-entity-CUSTOMER-0" class="node default" data-look="neo""#,
            r#"class="outer-path""#,
            r##"fill="#eff6ff""##,
            r##"stroke="#2563eb""##,
            r#"class="row-rect-odd""#,
        ],
    );
}

#[cfg(all(feature = "layout-elk", feature = "rough-svg"))]
#[test]
fn requirement_svg_hand_drawn_seed_controls_visible_rough_paths() {
    assert_seeded_svg_contract(
        "Requirement",
        "requirement-seed",
        |seed| {
            source_with_init(
                json!({
                    "look": "classic",
                    "handDrawnSeed": seed,
                    "themeVariables": {
                        "mainBkg": "#f0fdf4",
                        "nodeBorder": "#16a34a",
                        "requirementBackground": "#f0fdf4",
                        "requirementBorderColor": "#16a34a"
                    }
                }),
                r#"requirementDiagram
  requirement req1 {
    id: 1
    text: Seeded requirement
    risk: high
    verifymethod: analysis
  }
"#,
            )
        },
        &[
            r#"id="requirement-seed-req1" data-look="classic""#,
            r#"class="basic label-container outer-path""#,
            r##"fill="#f0fdf4""##,
            r##"stroke="#16a34a" stroke-width="1.3""##,
            r#"class="divider""#,
        ],
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(all(
    feature = "layout-shoal",
    feature = "diagram-block",
    feature = "diagram-c4",
    feature = "diagram-class",
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-usecase",
))]
#[test]
fn shoal_repeated_shapes_have_distinct_reproducible_rough_paths() {
    let cases = [
        (
            "flowchart",
            "flowchart LR\nAA[Same]\nBB[Same]\n",
            "AA",
            "BB",
        ),
        (
            "state",
            "stateDiagram-v2\nstate \"Same\" as AA\nstate \"Same\" as BB\n",
            "AA",
            "BB",
        ),
        (
            "class",
            "classDiagram\nclass AA[\"Same\"]\nclass BB[\"Same\"]\n",
            "AA",
            "BB",
        ),
        (
            "c4",
            "C4Context\nSystem(AA, \"Same\")\nSystem(BB, \"Same\")\n",
            "AA",
            "BB",
        ),
        (
            "usecase",
            "usecase-beta\nAA(\"Same\")\nBB(\"Same\")\n",
            "AA",
            "BB",
        ),
        (
            "block",
            "block-beta\ncolumns 2\nAA[\"Same\"] BB[\"Same\"]\n",
            "AA",
            "BB",
        ),
    ];
    for (family, body, a, b) in cases {
        let source = |seed| {
            format!(
                "---\nconfig: {{layout: shoal, look: handDrawn, handDrawnSeed: {seed}, htmlLabels: false}}\n---\n{body}"
            )
        };
        let svg = render_svg(family, &source(73));
        assert_eq!(
            svg,
            render_svg(family, &source(73)),
            "{family} changed between renders"
        );
        let paths = |svg: &str, id: &str| {
            let document = roxmltree::Document::parse(svg).unwrap();
            let node = document
                .descendants()
                .find(|node| {
                    node.has_tag_name("g")
                        && (node.attribute("data-id") == Some(id)
                            || node.attribute("data-usecase-id") == Some(id)
                            || family == "class"
                                && node.attribute("id").is_some_and(|value| {
                                    value == format!("{family}-{id}")
                                        || value.starts_with(&format!("{family}-classId-{id}-"))
                                }))
                })
                .unwrap_or_else(|| panic!("{family} did not emit shape {id}: {svg}"));
            let paths: Vec<_> = node
                .descendants()
                .filter(|n| n.has_tag_name("path"))
                .filter_map(|n| n.attribute("d"))
                .filter(|d| d.contains('C'))
                .map(str::to_owned)
                .collect();
            assert!(
                !paths.is_empty(),
                "{family} did not emit rough geometry for {id}"
            );
            paths
        };
        assert_ne!(
            paths(&svg, a),
            paths(&svg, b),
            "{family} reused one local path"
        );
        assert_ne!(
            paths(&svg, a),
            paths(&render_svg(family, &source(74)), a),
            "{family} ignored the seed"
        );
    }
}

#[cfg(feature = "rough-svg")]
#[cfg(all(feature = "diagram-c4", feature = "layout-shoal"))]
#[test]
fn shoal_c4_equal_shafts_take_distinct_reproducible_rough_strokes() {
    use kurbo::{BezPath, PathEl};

    let source = r#"---
config: {layout: shoal, look: handDrawn, handDrawnSeed: 73}
---
C4Context
System(AA, "Same")
System(BB, "Same")
System(CC, "Same")
System(DD, "Same")
Rel(AA, BB, "")
Rel(CC, DD, "")
"#;
    let svg = render_svg("c4-rough-shafts", source);
    assert_eq!(svg, render_svg("c4-rough-shafts", source));
    let document = roxmltree::Document::parse(&svg).unwrap();
    let curves: Vec<_> = document
        .descendants()
        .filter(|node| node.attribute("data-et") == Some("edge"))
        .map(|node| {
            let path = BezPath::from_svg(node.attribute("d").unwrap()).unwrap();
            let mut curves = path.elements().windows(2).filter_map(|pair| {
                if let [PathEl::MoveTo(start), PathEl::CurveTo(a, b, end)] = pair {
                    Some((end.x - start.x, [a.y - start.y, b.y - start.y]))
                } else {
                    None
                }
            });
            assert_eq!(curves.clone().count(), 2);
            curves.next().unwrap()
        })
        .collect();
    let [(first_length, first), (second_length, second)] = curves.as_slice() else {
        panic!("expected two C4 relation shafts");
    };
    assert!((first_length - second_length).abs() < 0.01);
    assert!(first.iter().zip(second).any(|(a, b)| (a - b).abs() > 0.01));
}
