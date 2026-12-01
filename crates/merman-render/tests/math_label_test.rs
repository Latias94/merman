#![cfg(all(
    feature = "math",
    any(
        feature = "diagram-mindmap",
        all(
            feature = "layout-dagre",
            any(feature = "diagram-class", feature = "diagram-usecase")
        ),
        all(feature = "layout-elk", feature = "diagram-class"),
        all(
            feature = "layout-shoal",
            any(
                feature = "diagram-agentflow",
                feature = "diagram-class",
                feature = "diagram-flowchart"
            )
        )
    )
))]

use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::PresentationDiagram;
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family::{self, FamilyRenderArtifact, RenderedFamilySvg};
use merman_render::svg::SvgPipeline;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use serde_json::json;

#[cfg(any(
    all(
        feature = "layout-dagre",
        any(feature = "diagram-class", feature = "diagram-usecase")
    ),
    all(feature = "diagram-agentflow", feature = "layout-shoal")
))]
const FORMULAS: &str = r"$$\frac{1}{2}$$$$\textcolor{black}{\sum_{k=1}^{n} k}$$";
const FONT_SIZE: f64 = 20.0;
const FOREGROUND: &str = "#ddeeff";

fn parse(source: &str, layout: &str, html_labels: bool) -> PresentationDiagram {
    MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(json!({
            "layout": layout,
            "theme": "dark",
            "htmlLabels": html_labels,
            "themeVariables": {
                "classText": FOREGROUND,
                "primaryTextColor": FOREGROUND,
                "titleColor": FOREGROUND,
                "fontSize": format!("{FONT_SIZE}px"),
            },
        })))
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation()
}

fn render(source: &str, layout: &str) -> RenderedFamilySvg {
    let parsed = parse(source, layout, true);
    let session = RenderEnvironment::deterministic()
        .with_compiled_math_renderer()
        .begin_session()
        .unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
    render_svg(artifact)
}

fn render_svg(artifact: FamilyRenderArtifact<'_>) -> RenderedFamilySvg {
    artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap()
}

#[cfg(all(
    feature = "layout-dagre",
    any(feature = "diagram-class", feature = "diagram-usecase")
))]
fn assert_math_label(source: &str, layout: &str, ink: &str) {
    fn containing_label<'a, 'input>(
        node: roxmltree::Node<'a, 'input>,
    ) -> roxmltree::Node<'a, 'input> {
        node.ancestors()
            .find(|ancestor| ancestor.has_tag_name("foreignObject"))
            .unwrap()
    }

    let rendered = render(source, layout);
    let svg = rendered.svg();
    let document = roxmltree::Document::parse(svg).unwrap();
    let formulas: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("svg") && node.parent_element().is_some())
        .collect();
    assert_eq!(formulas.len(), 2, "{layout} {source}");
    let foreign = containing_label(formulas[0]);
    assert_eq!(foreign, containing_label(formulas[1]));
    let dimension = |node: roxmltree::Node<'_, '_>, name, unit| {
        node.attribute(name)
            .unwrap()
            .strip_suffix(unit)
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    let width = formulas
        .iter()
        .map(|&formula| dimension(formula, "width", "em") * FONT_SIZE)
        .sum::<f64>();
    let height = formulas
        .iter()
        .map(|&formula| dimension(formula, "height", "em") * FONT_SIZE)
        .fold(0.0, f64::max);
    let actual_width = dimension(foreign, "width", "");
    let actual_height = dimension(foreign, "height", "");
    assert!(
        (actual_width - width).abs() < 0.02,
        "{layout} width {actual_width} vs {width}"
    );
    assert!(
        (actual_height - height).abs() < 0.02,
        "{layout} height {actual_height} vs {height}"
    );

    assert!(
        svg.contains(&format!(".edgeLabel{{color:{FOREGROUND}")),
        "{layout}"
    );
    for (formula, expected) in formulas.into_iter().zip([ink, "rgba(0,0,0,1)"]) {
        let mut painted = 0;
        for element in formula.descendants().filter(|node| node.is_element()) {
            for property in ["fill", "stroke"] {
                if let Some(paint) = element.attribute(property).filter(|value| *value != "none") {
                    assert_eq!(paint, expected, "{layout} {property}");
                    assert!(
                        element
                            .attribute("style")
                            .unwrap()
                            .contains(&format!("{property}:{expected}!important"))
                    );
                    painted += 1;
                }
            }
        }
        assert!(painted > 0, "{layout} formula missing ink");
    }
}

#[cfg(all(feature = "diagram-class", feature = "layout-dagre"))]
#[test]
fn class_relationship_math_matches_the_dark_label_font_and_foreground() {
    let source = format!("classDiagram\nclass A\nclass B\nA --> B : {FORMULAS}\n");
    assert_math_label(&source, "dagre", "rgba(221,238,255,1)");
    #[cfg(feature = "layout-elk")]
    assert_math_label(&source, "elk", "rgba(221,238,255,1)");
}

#[cfg(all(feature = "diagram-class", feature = "layout-dagre"))]
#[test]
fn class_relationship_math_is_projected_for_native_export() {
    let source = format!("classDiagram\nclass A\nclass B\nA --> B : {FORMULAS}\n");
    for layout in graph_layouts() {
        assert_native_math(&source, layout);
    }
}

#[cfg(any(
    all(
        feature = "diagram-class",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal"
        )
    ),
    all(feature = "diagram-usecase", feature = "layout-dagre")
))]
fn graph_layouts() -> &'static [&'static str] {
    &[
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
    ]
}

#[cfg(all(feature = "diagram-usecase", feature = "layout-dagre"))]
#[test]
fn usecase_relationship_math_matches_the_dark_label_font_and_foreground() {
    let source = format!("usecase-beta\nA -- \"{FORMULAS}\" --> B\n");
    assert_math_label(&source, "dagre", "rgba(221,238,255,1)");
    #[cfg(feature = "layout-elk")]
    assert_math_label(&source, "elk", "rgba(221,238,255,1)");
}

#[cfg(all(feature = "diagram-usecase", feature = "layout-dagre"))]
#[test]
fn usecase_foreign_object_math_has_a_native_projection_with_both_formulas() {
    let source = format!("usecase-beta\nA -- \"{FORMULAS}\" --> B\n");
    for layout in graph_layouts() {
        assert_native_math(&source, layout);
    }
}

#[cfg(all(feature = "diagram-agentflow", feature = "layout-shoal"))]
#[test]
fn agentflow_math_is_projected_for_native_export() {
    let source =
        format!("agentflow LR\nA[\"{FORMULAS}\"] --> B[Next]\nstyle A color:{FOREGROUND}\n");
    assert_native_math(&source, "shoal");
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_cluster_math_uses_the_authored_surface_ink() {
    for (authored_ink, expected) in [
        ("", "rgba(15,23,42,1)"),
        (",color:#a02020", "rgba(160,32,32,1)"),
    ] {
        let source = format!(
            "flowchart TD\nsubgraph G[\"$$x^2$$\"]\n  A --> B\nend\nstyle G fill:#f1f5f9{authored_ink}\n"
        );
        let check = |svg: &str| {
            let document = roxmltree::Document::parse(svg).unwrap();
            assert!(
                document.descendants().any(|node| {
                    node.has_tag_name("path") && node.attribute("fill") == Some(expected)
                }),
                "missing {expected}"
            );
        };
        let rendered = render(&source, "shoal");
        check(rendered.svg());
        let native = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
        check(native.svg().as_str());
    }
}

#[cfg(feature = "diagram-mindmap")]
#[test]
fn mindmap_keeps_pure_and_mixed_math_in_native_exports() {
    let rendered = render(
        "mindmap\n  root((The $$x^2$$ formula))\n    child[$$y^2$$]\n",
        "tidy-tree",
    );
    let native = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    let document = roxmltree::Document::parse(native.svg().as_str()).unwrap();
    let target_for_node = |is_root| {
        let node = document
            .descendants()
            .find(|node| {
                node.attribute("class").is_some_and(|classes| {
                    let mut classes = classes.split_ascii_whitespace();
                    classes.clone().any(|class| class == "mindmap-node")
                        && classes.any(|class| class == "section-root") == is_root
                })
            })
            .expect("mindmap node");
        native_math::target(node)
    };
    let parts = |target: roxmltree::Node<'_, '_>| {
        target
            .descendants()
            .filter_map(|node| {
                if node.has_tag_name("svg") {
                    assert!(node.descendants().any(|node| node.has_tag_name("path")));
                    Some(None)
                } else if node.has_tag_name("tspan") {
                    node.text().map(|text| Some(text.trim().to_owned()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let root = target_for_node(true);
    let child = target_for_node(false);
    assert_ne!(root, child);
    assert_eq!(
        parts(root),
        [Some("The".into()), None, Some("formula".into())]
    );
    assert_eq!(parts(child), [None]);
    assert!(
        !document
            .descendants()
            .any(|node| node.has_tag_name("foreignObject"))
    );
}

#[cfg(all(
    feature = "diagram-class",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]
#[test]
fn class_math_roles_share_the_native_export_contract() {
    let cases = [
        ("title", "class Calc[\"Total $$x^2$$\"]"),
        ("annotation", "class Calc {\n  <<`$$x^2$$`>>\n}"),
        ("member", "class Calc {\n  +$$x^2$$ value\n}"),
        ("method", "class Calc {\n  +sum($$x^2$$)\n}"),
        ("note", "class Calc\nnote for Calc \"Total $$x^2$$\""),
        (
            "namespace",
            "namespace Tools[\"Total $$x^2$$\"] {\n  class Calc\n}",
        ),
        ("interface", "Calc --() `$$x^2$$`"),
        ("start cardinality", "Calc \"$$x^2$$\" --> Result"),
        ("end cardinality", "Calc --> \"$$x^2$$\" Result"),
    ];
    for layout in graph_layouts() {
        for (role, body) in cases {
            let rendered = render(&format!("classDiagram\n{body}\n"), layout);
            let native = rendered
                .finalize_resvg(&SvgPipeline::resvg_safe())
                .unwrap_or_else(|error| panic!("{layout} {role}: {error}"));
            let document = roxmltree::Document::parse(native.svg().as_str()).unwrap();
            assert_eq!(
                native_math::targets(document.root()).count(),
                1,
                "{layout} {role}"
            );
        }
    }
}

#[cfg(all(
    feature = "diagram-class",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]
mod class {
    use super::*;
    use merman_render::environment::RenderSession;
    use merman_render::theme::{NativeTheme, ThemeCompiler};
    use merman_theme_contract::v2::{Appearance, BuiltinPreset};

    const TERMINALS: &str = "classDiagram\nA \"$$x$$\" --> \"$$x^2$$\" B\n";
    const NATIVE_LAYOUTS: &[&str] = &[
        #[cfg(feature = "layout-shoal")]
        "shoal",
        #[cfg(feature = "layout-dagre")]
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
    ];

    fn native_session(layout: &str) -> (RenderSession, String) {
        let environment = RenderEnvironment::deterministic().with_compiled_math_renderer();
        if layout == "shoal" {
            return (
                environment.begin_session().unwrap(),
                "rgba(221,238,255,1)".into(),
            );
        }
        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Monograph, Some(Appearance::Dark))
            .unwrap();
        let [r, g, b, _] = theme.family("class").roles.text_primary.channels();
        let session = environment
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap();
        (session, format!("rgba({r},{g},{b},1)"))
    }

    fn terminals<'a, 'input>(
        document: &'a roxmltree::Document<'input>,
    ) -> impl Iterator<Item = roxmltree::Node<'a, 'input>> {
        document
            .descendants()
            .filter(|node| node.attribute("class") == Some("edgeTerminals"))
    }

    #[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
    #[test]
    fn mermaid_class_cardinalities_keep_the_selected_label_mode() {
        use merman_render::environment::{
            MeasurementProfileId, TextMeasurementPolicy, TextMeasurementProfile,
            TextMeasurementProfileIdentity,
        };
        use merman_render::model::ClassDiagramLayout;
        use merman_render::text::DeterministicTextMeasurer;
        use std::sync::Arc;

        let profile = TextMeasurementProfile::new(
            TextMeasurementProfileIdentity::new(
                MeasurementProfileId::new("class-math-cardinalities").unwrap(),
                "test",
            )
            .unwrap(),
            Arc::new(DeterministicTextMeasurer {
                char_width_factor: 0.5,
                line_height_factor: 1.0,
            }),
        );
        let environment = RenderEnvironment::deterministic()
            .with_compiled_math_renderer()
            .with_text_measurement_policy(TextMeasurementPolicy::uniform(profile));
        for layout in [
            #[cfg(feature = "layout-dagre")]
            "dagre",
            #[cfg(feature = "layout-elk")]
            "elk",
        ] {
            for html_labels in [false, true] {
                let parsed = parse(TERMINALS, layout, html_labels);
                let artifact = family::prepare(
                    &parsed,
                    &LayoutOptions::headless_svg_defaults(),
                    environment.begin_session().unwrap(),
                )
                .unwrap();
                let geometry: ClassDiagramLayout = serde_json::from_value(
                    artifact.layout_geometry_json().unwrap()["layout"]["ClassDiagramV2"].clone(),
                )
                .unwrap();
                let edge = &geometry.edges[0];
                let measured = [
                    edge.start_label_right.as_ref().unwrap(),
                    edge.end_label_left.as_ref().unwrap(),
                ];
                let rendered = render_svg(artifact);
                let document = roxmltree::Document::parse(rendered.svg()).unwrap();
                let groups = terminals(&document).collect::<Vec<_>>();
                assert_eq!(groups.len(), 2, "{layout}, HTML labels {html_labels}");
                for ((group, label), literal) in
                    groups.into_iter().zip(measured).zip(["$$x$$", "$$x^2$$"])
                {
                    let foreign = group
                        .descendants()
                        .find(|node| node.has_tag_name("foreignObject"));
                    if html_labels {
                        let foreign = foreign.expect("HTML terminal wrapper");
                        assert!(foreign.descendants().any(|node| node.has_tag_name("svg")));
                        let width_floor = literal.encode_utf16().count() as f64 * 9.0;
                        assert!(label.width < width_floor);
                        assert!(
                            foreign
                                .attribute("style")
                                .unwrap()
                                .starts_with(&format!("width: {width_floor}px;"))
                        );
                        for (attribute, measured) in
                            [("width", label.width), ("height", label.height)]
                        {
                            let emitted = foreign
                                .attribute(attribute)
                                .unwrap()
                                .parse::<f64>()
                                .unwrap();
                            assert!((emitted - measured).abs() < 1e-6, "{layout} {attribute}");
                        }
                    } else {
                        assert!(foreign.is_none(), "{layout}");
                        let text = group
                            .descendants()
                            .find(|node| node.has_tag_name("text"))
                            .unwrap();
                        let emitted: String = text
                            .descendants()
                            .filter(|node| node.is_text())
                            .filter_map(|node| node.text())
                            .collect();
                        assert_eq!(emitted, literal);
                        assert_eq!(label.width, literal.len() as f64 * 5.5);
                        assert_eq!(label.height, 11.0);
                    }
                }
            }
        }
    }

    #[test]
    fn native_class_cardinalities_project_both_formulas_with_svg_labels_selected() {
        for &layout in NATIVE_LAYOUTS {
            let parsed = parse(TERMINALS, layout, false);
            let (session, _) = native_session(layout);
            let artifact =
                family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
            let native = render_svg(artifact)
                .finalize_resvg(&SvgPipeline::resvg_safe())
                .unwrap();
            let document = roxmltree::Document::parse(native.svg().as_str()).unwrap();
            let [start, end] = terminals(&document)
                .map(native_math::target)
                .collect::<Vec<_>>()[..]
            else {
                panic!("{layout}: expected both terminal formulas");
            };
            assert_ne!(start, end, "{layout}");
            for target in [start, end] {
                assert!(target.descendants().any(|node| node.has_tag_name("path")));
            }
        }
    }

    #[test]
    fn class_math_uses_the_cascaded_foreground() {
        const BLACK: &str = "rgba(0,0,0,1)";
        const RED: &str = "rgba(160,32,32,1)";
        for &layout in NATIVE_LAYOUTS {
            for (style, explicit_ink) in [
                ("color:#a02020", Some(RED)),
                ("color:INITIAL", Some(BLACK)),
                ("color:inherit", None),
                ("color:unset", None),
                ("color:revert", None),
                ("color:revert-layer", None),
                ("color:currentColor", None),
                ("color:#a02020,all:unset !important", None),
                ("all:initial !important,color:#a02020", Some(BLACK)),
                ("color:#a02020 !important,all:initial", Some(RED)),
            ] {
                let source = format!("classDiagram\nclass Calc[\"$$x^2$$\"]\nstyle Calc {style}\n");
                let parsed = parse(&source, layout, false);
                let (session, inherited) = native_session(layout);
                let expected = explicit_ink.unwrap_or(&inherited);
                let artifact =
                    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
                        .unwrap();
                let native = render_svg(artifact)
                    .finalize_resvg(&SvgPipeline::resvg_safe())
                    .unwrap_or_else(|error| panic!("{layout} {style}: {error}"));
                let document = roxmltree::Document::parse(native.svg().as_str()).unwrap();
                let formula = native_math::target(document.root());
                assert!(
                    formula.descendants().any(|node| {
                        node.has_tag_name("path") && node.attribute("fill") == Some(expected)
                    }),
                    "{layout} {style}: missing {expected}"
                );
            }
        }
    }
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
#[test]
fn shoal_formula_uses_the_same_ink_as_the_node_surface_labels() {
    use merman_render::theme::{NativeTheme, ThemeCompiler};
    use merman_theme_contract::v2::{Appearance, BuiltinPreset};

    for (preset, styles, expected) in [
        (BuiltinPreset::Monograph, "", None),
        (BuiltinPreset::Cyberpunk, "", None),
        (
            BuiltinPreset::Monograph,
            "style A fill:#ffffff\n",
            Some([15, 23, 42, 255]),
        ),
        (
            BuiltinPreset::Monograph,
            "style A color:#a02020\n",
            Some([160, 32, 32, 255]),
        ),
    ] {
        let source = format!("flowchart TD\nA{{\"$$x^2$$\"}} --> B[Next]\n{styles}");
        let parsed = MermaidEngine::new()
            .with_site_config(SourcePresentationConfig::from_value(json!({
                "layout": "shoal", "htmlLabels": true
            })))
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let theme = ThemeCompiler::new()
            .compile_preset(preset, Some(Appearance::Dark))
            .unwrap();
        let roles = &theme.family("flowchart").roles;
        assert!(
            roles
                .text_on_emphasis
                .contrast(roles.surface_emphasis.first_color())
                >= 4.5
        );
        let [r, g, b, _] = expected.unwrap_or_else(|| roles.text_on_emphasis.channels());
        let ink = format!("rgba({r},{g},{b},1)");
        let session = RenderEnvironment::deterministic()
            .with_compiled_math_renderer()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap();
        let rendered = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
            .unwrap()
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let check = |svg: &str| {
            let document = roxmltree::Document::parse(svg).unwrap();
            let formula = document
                .descendants()
                .find(|node| node.has_tag_name("svg") && node.parent_element().is_some())
                .expect("nested math SVG");
            assert!(
                formula.descendants().any(|node| {
                    node.has_tag_name("path")
                        && ["fill", "stroke"]
                            .iter()
                            .any(|attribute| node.attribute(*attribute) == Some(ink.as_str()))
                }),
                "{preset:?} {styles}: expected {ink}"
            );
        };
        check(rendered.svg());
        let native = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
        check(native.svg().as_str());
    }
}

#[cfg(any(
    feature = "diagram-class",
    feature = "diagram-mindmap",
    all(feature = "diagram-usecase", feature = "layout-dagre"),
    all(feature = "diagram-agentflow", feature = "layout-shoal")
))]
mod native_math {
    use roxmltree::Node;

    pub(super) fn targets<'a, 'input>(
        subtree: Node<'a, 'input>,
    ) -> impl Iterator<Item = Node<'a, 'input>> {
        subtree
            .descendants()
            .filter(|node| {
                node.has_tag_name("use")
                    && node.attribute("class") == Some("merman-prepared-math-native")
            })
            .map(|occurrence| {
                let id = occurrence
                    .attribute("href")
                    .unwrap()
                    .strip_prefix('#')
                    .unwrap();
                occurrence
                    .document()
                    .descendants()
                    .find(|node| node.attribute("id") == Some(id))
                    .expect("referenced native math definition")
            })
    }

    pub(super) fn target<'a, 'input>(subtree: Node<'a, 'input>) -> Node<'a, 'input> {
        let mut targets = targets(subtree);
        let target = targets.next().expect("native math target");
        assert!(targets.next().is_none(), "expected one native math target");
        target
    }
}

#[cfg(any(
    all(
        feature = "layout-dagre",
        any(feature = "diagram-class", feature = "diagram-usecase")
    ),
    all(feature = "diagram-agentflow", feature = "layout-shoal")
))]
fn assert_native_math(source: &str, layout: &str) {
    let rendered = render(source, layout);
    let svg = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    let document = roxmltree::Document::parse(svg.svg().as_str()).unwrap();
    let definition = native_math::target(document.root());
    let formulas: Vec<_> = definition
        .descendants()
        .filter(|node| node.has_tag_name("svg"))
        .collect();
    assert_eq!(formulas.len(), 2, "{layout}");
    for (formula, expected) in formulas
        .into_iter()
        .zip(["rgba(221,238,255,1)", "rgba(0,0,0,1)"])
    {
        assert!(formula.descendants().any(|node| node.has_tag_name("path")));
        assert!(
            formula.descendants().any(|node| {
                ["fill", "stroke"]
                    .into_iter()
                    .any(|attribute| node.attribute(attribute) == Some(expected))
            }),
            "missing formula paint {expected} for {layout}"
        );
    }
    assert!(
        !document
            .descendants()
            .any(|node| node.has_tag_name("foreignObject")),
        "{layout}"
    );
    assert!(!svg.svg().as_str().contains("NaN"), "{layout}");
}
