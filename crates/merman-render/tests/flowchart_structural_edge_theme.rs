#![cfg(feature = "diagram-flowchart")]

use merman_core::presentation::SourcePresentationConfig;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::{LayoutOptions, family};
use serde_json::json;

#[cfg(feature = "layout-dagre")]
#[test]
fn structural_edge_rules_drop_external_paints_and_preserve_safe_declarations() {
    let source = "flowchart LR\nA --> B\n\
        classDef root stroke:url(https://example.com/paint),stroke-width:3px\n\
        classDef edgePaths stroke:var(--edge-color),stroke-width:5px\n";
    for html in [false, true] {
        let parsed = MermaidEngine::new()
            .with_site_config(SourcePresentationConfig::from_value(json!({
                "layout":"dagre", "look":"classic", "htmlLabels":html,
            })))
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let rendered = family::prepare(
            &parsed,
            &LayoutOptions::headless_svg_defaults(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let css = document
            .descendants()
            .find(|node| node.has_tag_name("style"))
            .and_then(|node| node.text())
            .unwrap();
        let suffix = if html { ">*" } else { " path" };
        let root = format!(".root{suffix}{{stroke-width:3px!important;}}");
        let edge_paths = format!(
            ".edgePaths{suffix}{{stroke:var(--edge-color)!important;stroke-width:5px!important;}}"
        );
        assert!(!rendered.svg().contains("https://example.com/paint"));
        assert!(css.find(&root).unwrap() < css.find(&edge_paths).unwrap());
        let edge = document
            .descendants()
            .find(|node| node.attribute("data-edge") == Some("true"))
            .unwrap();
        assert_eq!(
            edge.parent_element().unwrap().attribute("class"),
            Some("edgePaths")
        );
        assert!(edge.attribute("marker-end").is_some());
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn studio_shoal_reserves_structural_edge_width_for_parallel_markers() {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for html in [false, true] {
        let render = |styles| {
            let source = format!(
                "---\nconfig: {{layout: shoal, look: classic, htmlLabels: {html}}}\n---\n\
                 flowchart LR\nA[Start] e0@<--> B[End]\nA e1@<--> B\nA e2@<--> B\n{styles}\n"
            );
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let session = RenderEnvironment::deterministic()
                .begin_session_with_native_theme(NativeTheme::new(studio.clone()))
                .unwrap();
            let artifact =
                family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
            let layout = artifact.layout_geometry_json().unwrap();
            let rendered = artifact
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
            let edge = doc
                .descendants()
                .find(|node| node.attribute("data-id") == Some("e0"))
                .unwrap();
            let marker = edge
                .attribute("marker-end")
                .unwrap()
                .strip_prefix("url(#")
                .and_then(|value| value.strip_suffix(')'))
                .unwrap();
            let marker_width = doc
                .descendants()
                .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(marker))
                .unwrap()
                .attribute("markerWidth")
                .unwrap()
                .parse::<f64>()
                .unwrap();
            (layout["layout"]["FlowchartV2"].clone(), marker_width)
        };
        let (plain, plain_marker) = render("");
        let (inline, inline_marker) = render("linkStyle default stroke-width:12px");
        let (structural, structural_marker) = render("classDef edgePaths stroke-width:12px");
        assert!(inline_marker > plain_marker);
        assert_eq!(structural_marker, inline_marker);
        assert_eq!(structural["nodes"], inline["nodes"]);
        assert_eq!(structural["edges"], inline["edges"]);
        let height = |layout: &serde_json::Value| layout["nodes"][0]["height"].as_f64().unwrap();
        assert!(height(&structural) > height(&plain));
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn studio_shoal_separates_two_thick_arrowless_shafts() {
    use kurbo::{BezPath, Shape};
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let source = "---\nconfig: {layout: shoal, look: neo}\n---\n\
                  flowchart TB\nA --- B\nA --- B\nclassDef edgePaths stroke-width:24px\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
    let css = doc
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .unwrap();
    assert!(css.contains("stroke-width:24px!important"));
    let mut shafts: Vec<_> = doc
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-edge") == Some("true"))
        .map(|path| {
            assert_eq!(
                path.parent_element().unwrap().attribute("class"),
                Some("edgePaths")
            );
            assert!(path.attribute("marker-start").is_none());
            assert!(path.attribute("marker-end").is_none());
            BezPath::from_svg(path.attribute("d").unwrap())
                .unwrap()
                .bounding_box()
        })
        .collect();
    assert_eq!(shafts.len(), 2);
    shafts.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    assert!(shafts[0].y0 < shafts[1].y1 && shafts[1].y0 < shafts[0].y1);
    assert!(shafts[1].x0 - shafts[0].x1 >= 28.0 - 1e-6, "{shafts:?}");
}
