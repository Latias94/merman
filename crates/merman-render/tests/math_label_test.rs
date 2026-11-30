#![cfg(all(
    feature = "math",
    feature = "layout-dagre",
    any(feature = "diagram-class", feature = "diagram-usecase")
))]

use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family::{self, RenderedFamilySvg};
use merman_render::svg::SvgPipeline;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use serde_json::json;

const FORMULAS: &str = r"$$\frac{1}{2}$$$$\textcolor{black}{\sum_{k=1}^{n} k}$$";
const FONT_SIZE: f64 = 20.0;
const FOREGROUND: &str = "#ddeeff";

fn render(source: &str, layout: &str) -> RenderedFamilySvg {
    let parsed = MermaidEngine::new()
        .with_site_config(SourcePresentationConfig::from_value(json!({
            "layout": layout,
            "theme": "dark",
            "htmlLabels": true,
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
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .with_compiled_math_renderer()
        .begin_session()
        .unwrap();
    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap()
}

fn containing_label<'a, 'input>(node: roxmltree::Node<'a, 'input>) -> roxmltree::Node<'a, 'input> {
    node.ancestors()
        .find(|ancestor| ancestor.has_tag_name("foreignObject"))
        .unwrap()
}

fn assert_math_label(source: &str, layout: &str, ink: &str) {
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

#[cfg(feature = "diagram-class")]
#[test]
fn class_relationship_math_matches_the_dark_label_font_and_foreground() {
    let source = format!("classDiagram\nclass A\nclass B\nA --> B : {FORMULAS}\n");
    assert_math_label(&source, "dagre", "rgba(221,238,255,1)");
    #[cfg(feature = "layout-elk")]
    assert_math_label(&source, "elk", "rgba(221,238,255,1)");
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_relationship_math_is_projected_for_native_export() {
    let source = format!("classDiagram\nclass A\nclass B\nA --> B : {FORMULAS}\n");
    for layout in graph_layouts() {
        assert_native_math(&source, layout);
    }
}

fn graph_layouts() -> &'static [&'static str] {
    &[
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

#[cfg(feature = "diagram-usecase")]
#[test]
fn usecase_relationship_math_matches_the_dark_label_font_and_foreground() {
    let source = format!("usecase-beta\nA -- \"{FORMULAS}\" --> B\n");
    assert_math_label(&source, "dagre", "rgba(221,238,255,1)");
    #[cfg(feature = "layout-elk")]
    assert_math_label(&source, "elk", "rgba(221,238,255,1)");
}

#[cfg(feature = "diagram-usecase")]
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
        "dagre",
    );
    let native = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    let document = roxmltree::Document::parse(native.svg().as_str()).unwrap();
    let formulas = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("use")
                && node.attribute("class") == Some("merman-prepared-math-native")
        })
        .collect::<Vec<_>>();
    assert_eq!(formulas.len(), 2);
    assert_ne!(formulas[0].attribute("href"), formulas[1].attribute("href"));
    assert!(
        !document
            .descendants()
            .any(|node| node.has_tag_name("foreignObject"))
    );
}

#[cfg(feature = "diagram-class")]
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
            let formulas = document.descendants().filter(|node| {
                node.has_tag_name("use")
                    && node.attribute("class") == Some("merman-prepared-math-native")
            });
            assert_eq!(formulas.count(), 1, "{layout} {role}");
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

fn assert_native_math(source: &str, layout: &str) {
    let rendered = render(source, layout);
    let svg = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    let document = roxmltree::Document::parse(svg.svg().as_str()).unwrap();
    let mut native = document.descendants().filter(|node| {
        node.has_tag_name("use") && node.attribute("class") == Some("merman-prepared-math-native")
    });
    let target_id = native
        .next()
        .unwrap_or_else(|| panic!("missing native math occurrence for {layout}"))
        .attribute("href")
        .unwrap()
        .strip_prefix('#')
        .unwrap();
    assert!(native.next().is_none(), "{layout}");
    let definition = document
        .descendants()
        .find(|node| node.attribute("id") == Some(target_id))
        .unwrap();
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
