#![cfg(all(
    any(feature = "diagram-flowchart", feature = "diagram-agentflow"),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgPipeline, SvgRenderOptions};
use serde_json::{Value, json};

#[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
fn render(source: &str, theme: &str, look: &str) -> String {
    render_with_config(source, palette_config(theme, look, "dagre"), false)
}

fn palette_config(theme: &str, look: &str, layout: &str) -> Value {
    json!({
        "theme": theme,
        "look": look,
        "layout": layout,
        "themeVariables": {
            "THEME_COLOR_LIMIT": 1,
            "borderColorArray": ["#112233", "#223344", "#334455"],
            "bkgColorArray": ["#ddeeff", "#ccddee"]
        }
    })
}

fn render_with_config(source: &str, config: Value, resvg: bool) -> String {
    let engine = MermaidEngine::new()
        .with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(config));
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse flowchart")
        .expect("Flowchart model")
        .into_presentation();
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::default(),
        RenderEnvironment::deterministic().begin_session().unwrap(),
    )
    .expect("prepare Flowchart");
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("Flowchart SVG");
    if resvg {
        rendered
            .finalize_resvg(&SvgPipeline::resvg_safe())
            .expect("resvg-safe Flowchart SVG")
            .svg()
            .as_str()
            .to_owned()
    } else {
        rendered.svg().to_owned()
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
#[test]
fn flowchart_container_palette_follows_preorder_across_collapsed_and_reordered_roots() {
    let outer =
        "subgraph Outer\nsubgraph ChildA\nA[First]\nend\nsubgraph ChildB\nB[Second]\nend\nend\n";
    let sibling = "subgraph Sibling\nC[Third]\nend\n";
    for (source, expected) in [
        (
            format!("flowchart TB\n{outer}{sibling}ChildA@{{view: collapsed}}\n"),
            [
                ("Outer", "color-0"),
                ("ChildA", "color-1"),
                ("ChildB", "color-2"),
                ("Sibling", "color-0"),
            ],
        ),
        (
            format!("flowchart TB\n{sibling}{outer}ChildA@{{view: collapsed}}\n"),
            [
                ("Sibling", "color-0"),
                ("Outer", "color-1"),
                ("ChildA", "color-2"),
                ("ChildB", "color-0"),
            ],
        ),
    ] {
        let svg = render(&source, "redux-color", "classic");
        let document = roxmltree::Document::parse(&svg).expect("valid SVG");
        for (id, slot) in expected {
            let node = document
                .descendants()
                .find(|node| node.attribute("data-id") == Some(id))
                .unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(node.attribute("data-color-id"), Some(slot), "{id}");
        }
        for node in document.descendants().filter(|node| {
            node.attribute("data-et") == Some("node") && node.attribute("data-id") != Some("ChildA")
        }) {
            assert_eq!(
                node.attribute("data-color-id"),
                None,
                "ordinary steps are not palette participants"
            );
        }
        let css = document
            .descendants()
            .find(|node| node.has_tag_name("style"))
            .and_then(|node| node.text())
            .unwrap();
        assert!(
            css.contains(
                r##"[data-color-id="color-2"].cluster:not(.swimlane) rect{stroke:#334455;fill:#ddeeff;}"##
            )
        );
        assert!(!css.contains(r#"data-color-id="color-3""#));
        let root_end = css.find("#merman p{margin:0;}").unwrap();
        let palette_start = css
            .find(r#"#merman [data-look="classic"][data-color-id="color-0"]"#)
            .unwrap();
        let label_start = css.find("#merman .label{font-family:").unwrap();
        assert!(
            root_end < palette_start && palette_start < label_start,
            "container palette belongs at the family stylesheet boundary"
        );
        assert!(
            css.contains(
                r##"[data-color-id="color-0"].cluster:not(.swimlane) rect{stroke:#112233;fill:#ddeeff;}"##
            )
        );
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
#[test]
fn flowchart_palette_styles_cover_collapsed_rough_shapes_without_overriding_author_styles() {
    let source = "flowchart TB\nsubgraph Outer\nA[Worker]\nend\nOuter@{view: collapsed}\nclassDef own fill:#abcdef,stroke:#fedcba\nclass Outer own\n";
    let svg = render(source, "redux-color", "handDrawn");
    let document = roxmltree::Document::parse(&svg).expect("valid SVG");
    let container = document
        .descendants()
        .find(|node| node.attribute("data-id") == Some("Outer"))
        .unwrap();
    assert_eq!(container.attribute("data-color-id"), Some("color-0"));
    assert!(
        container
            .attribute("class")
            .unwrap()
            .split_whitespace()
            .any(|class| class == "rough-node")
    );
    let css = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .unwrap();
    for suffix in [
        ".collapsed-group",
        ".collapsed-group path",
        ".collapsed-indicator",
        ".collapsed-separator",
    ] {
        assert!(css.contains(&format!(
            r#"[data-look="handDrawn"][data-color-id="color-0"].rough-node {suffix}"#
        )));
    }
    let shape = container
        .descendants()
        .find(|node| {
            node.has_tag_name("path")
                && node
                    .attribute("style")
                    .is_some_and(|style| style.contains("#abcdef"))
        })
        .expect("explicit container styles survive the palette");
    assert!(shape.attribute("style").unwrap().contains("#fedcba"));

    let plain = render(source, "default", "classic");
    assert!(
        !plain.contains("data-color-id"),
        "custom palette arrays alone do not opt a plain theme into categorical colors"
    );
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
#[test]
fn dagre_rough_default_keeps_the_upstream_cluster_shell_wrappers() {
    let source = include_str!(
        "../../../fixtures/flowchart/upstream_cypress_flowchart_handdrawn_spec_fhd11_should_render_styled_subgraphs_011.mmd"
    );
    let svg = render(source, "default", "handDrawn");
    let document = roxmltree::Document::parse(&svg).unwrap();
    for id in ["foo", "bar"] {
        let cluster = document
            .descendants()
            .find(|node| node.attribute("data-id") == Some(id))
            .unwrap();
        assert_eq!(cluster.attribute("data-color-id"), None);
        let shell = cluster.first_element_child().unwrap();
        assert!(shell.has_tag_name("g"));
        assert_eq!(shell.attribute("class"), None);
        assert_eq!(
            shell
                .children()
                .filter(|node| node.has_tag_name("path"))
                .count(),
            2
        );
    }
}

#[cfg(feature = "diagram-agentflow")]
#[test]
fn agentflow_hand_drawn_palette_without_background_keeps_shell_transparent() {
    let source = "agentflow-beta TB\nflow Outer\nA --> B\nend\nflow Authored\nC --> D\nend\nstyle Authored fill:#abcdef\n";
    for layout in [
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
        #[cfg(feature = "layout-shoal")]
        "shoal",
    ] {
        let mut config = palette_config("redux-color", "handDrawn", layout);
        config["htmlLabels"] = json!(false);
        config["handDrawnSeed"] = json!(17);
        config["themeVariables"]["bkgColorArray"] = json!([]);

        for resvg in [false, true] {
            let case = format!("Agentflow/{layout}/empty background/resvg={resvg}");
            let svg = render_with_config(source, config.clone(), resvg);
            let document = roxmltree::Document::parse(&svg)
                .unwrap_or_else(|error| panic!("{case}: invalid SVG: {error}"));
            let shell = |id| {
                let cluster = document
                    .descendants()
                    .find(|node| {
                        node.attribute("data-et") == Some("cluster")
                            && node.attribute("data-id") == Some(id)
                    })
                    .unwrap_or_else(|| panic!("{case}: missing cluster {id}"));
                assert_eq!(
                    cluster.attribute("data-color-id"),
                    Some("color-1"),
                    "{case}: palette slot for {id}"
                );
                cluster
                    .first_element_child()
                    .unwrap_or_else(|| panic!("{case}: missing {id} shell"))
            };
            let outer = shell("Outer");
            let outline = shell_part(outer, "merman-rough-container-outline", &case);
            assert_eq!(
                outline.attribute("fill"),
                Some("none"),
                "{case}: outline fill"
            );
            let backing = outer
                .children()
                .find(|node| node.attribute("class") == Some("merman-rough-backing"));
            if layout == "shoal" {
                assert!(
                    backing
                        .and_then(|rect| rect.attribute("style"))
                        .is_some_and(|style| style.contains("fill:none;")),
                    "{case}: existing Shoal backing is transparent"
                );
            } else {
                assert!(
                    backing.is_none(),
                    "{case}: border-only palette needs no backing"
                );
            }
            let authored = shell_part(shell("Authored"), "merman-rough-backing", &case);
            assert!(
                authored
                    .attribute("style")
                    .is_some_and(|style| style.contains("fill:#abcdef")),
                "{case}: authored fill still has a backing"
            );
        }
    }
}

#[test]
fn hand_drawn_container_palette_targets_shell_roles() {
    const BACKING: &str = "merman-rough-backing";
    const HACHURE: &str = "merman-rough-container-hachure";
    const OUTLINE: &str = "merman-rough-container-outline";

    let cases = [
        #[cfg(feature = "diagram-flowchart")]
        (
            false,
            "flowchart TB\nsubgraph Outer\nA --> B\nend\nsubgraph Authored\nC --> D\nend\n",
            "color-0",
            "#112233",
            "#ddeeff",
        ),
        #[cfg(feature = "diagram-agentflow")]
        (
            true,
            "agentflow-beta TB\nflow Outer\nA --> B\nend\nflow Authored\nC --> D\nend\n",
            "color-1",
            "#223344",
            "#ccddee",
        ),
    ];
    for (agentflow, source, slot, border, background) in cases {
        let source = format!("{source}style Authored fill:#abcdef,stroke:#fedcba\n");
        for layout in [
            #[cfg(feature = "layout-dagre")]
            "dagre",
            #[cfg(feature = "layout-elk")]
            "elk",
            #[cfg(feature = "layout-shoal")]
            "shoal",
        ] {
            for theme in ["redux-color", "redux-dark-color"] {
                let mut config = palette_config(theme, "handDrawn", layout);
                config["htmlLabels"] = json!(false);
                config["handDrawnSeed"] = json!(17);
                config["themeVariables"]["clusterBkg"] = json!("#a0b0c0");
                for resvg in [false, true] {
                    let family = if agentflow { "Agentflow" } else { "Flowchart" };
                    let pipeline = if resvg { "ResvgSafe" } else { "Parity" };
                    let case = format!("{family}/{layout}/{theme}/{pipeline}");
                    let svg = render_with_config(&source, config.clone(), resvg);
                    let document = roxmltree::Document::parse(&svg)
                        .unwrap_or_else(|error| panic!("{case}: invalid SVG: {error}"));
                    let cluster = |id| {
                        document
                            .descendants()
                            .find(|node| {
                                node.attribute("data-id") == Some(id)
                                    && node.attribute("data-et") == Some("cluster")
                            })
                            .unwrap_or_else(|| panic!("{case}: missing cluster {id}"))
                    };
                    let outer = cluster("Outer");
                    let shell = outer
                        .first_element_child()
                        .unwrap_or_else(|| panic!("{case}: missing Outer shell"));
                    let authored = cluster("Authored")
                        .first_element_child()
                        .unwrap_or_else(|| panic!("{case}: missing Authored shell"));
                    assert_eq!(outer.attribute("data-color-id"), Some(slot), "{case}: slot");
                    assert_eq!(
                        shell.attribute("class"),
                        Some("merman-rough-cluster"),
                        "{case}: shell role for {slot}"
                    );

                    let id = document.root_element().attribute("id").unwrap();
                    let scope =
                        format!(r#"#{id} [data-look="handDrawn"][data-color-id="{slot}"].cluster"#);
                    let legacy_scope = match (agentflow, resvg) {
                        (true, _) => "",
                        (false, true) => r#"[data-et="cluster"]"#,
                        (false, false) => ":not(.swimlane)",
                    };
                    let css = document
                        .descendants()
                        .find(|node| node.has_tag_name("style"))
                        .and_then(|node| node.text())
                        .unwrap();
                    let rule = |suffix: &str| {
                        let selector = format!("{scope}{suffix}");
                        css.split('}')
                            .filter_map(|rule| rule.rsplit_once('{'))
                            .find_map(|(selectors, declarations)| {
                                selectors
                                    .split(',')
                                    .any(|candidate| candidate.trim() == selector)
                                    .then_some(declarations.trim_end_matches(';'))
                            })
                    };
                    assert_eq!(
                        rule(&format!("{legacy_scope} path")),
                        None,
                        "{case}: broad palette path selector"
                    );
                    assert_eq!(
                        rule(&format!("{legacy_scope} rect")),
                        Some(format!("stroke:{border};fill:{background}").as_str()),
                        "{case}: cluster rectangle palette"
                    );
                    assert_eq!(
                        rule(" > g.merman-rough-cluster > path.merman-rough-container-outline"),
                        Some(format!("stroke:{border}").as_str()),
                        "{case}: outline palette"
                    );
                    let outline = shell_part(shell, OUTLINE, &case);
                    assert_eq!(
                        outline.attribute("fill"),
                        Some("none"),
                        "{case}: outline fill"
                    );
                    assert!(
                        shell_part(authored, OUTLINE, &case)
                            .attribute("style")
                            .is_some_and(|style| style.contains("stroke:#fedcba")),
                        "{case}: authored outline"
                    );

                    if layout == "shoal" || agentflow {
                        let backing = shell_part(shell, BACKING, &case);
                        assert!(backing.has_tag_name("rect"), "{case}: backing element");
                        let paint = backing.attribute("style").unwrap_or_default();
                        assert!(paint.contains("stroke:none"), "{case}: backing stroke");
                        if !agentflow {
                            assert!(paint.contains("fill:#a0b0c0"), "{case}: Shoal backing fill");
                        }
                        assert!(
                            shell_part(authored, BACKING, &case)
                                .attribute("style")
                                .is_some_and(|style| style.contains("fill:#abcdef")),
                            "{case}: authored backing fill"
                        );
                        assert!(
                            !shell
                                .children()
                                .any(|node| node.attribute("class") == Some(HACHURE)),
                            "{case}: solid backing has no hachure"
                        );
                    } else {
                        assert_eq!(
                            rule(" > g.merman-rough-cluster > path.merman-rough-container-hachure"),
                            Some(format!("stroke:{background}").as_str()),
                            "{case}: hachure palette"
                        );
                        let hatch = shell_part(shell, HACHURE, &case);
                        assert_eq!(
                            hatch.attribute("fill"),
                            Some("none"),
                            "{case}: hachure fill"
                        );
                        assert!(
                            shell_part(authored, HACHURE, &case)
                                .attribute("style")
                                .is_some_and(|style| style.contains("stroke:#abcdef")),
                            "{case}: authored hachure"
                        );
                    }
                }
            }
        }
    }
}

fn shell_part<'a, 'input>(
    shell: roxmltree::Node<'a, 'input>,
    role: &str,
    case: &str,
) -> roxmltree::Node<'a, 'input> {
    shell
        .children()
        .find(|node| node.attribute("class") == Some(role))
        .unwrap_or_else(|| panic!("{case}: missing shell role {role}"))
}
