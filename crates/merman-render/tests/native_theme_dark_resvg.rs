#![cfg(any(
    feature = "diagram-state",
    feature = "diagram-flowchart",
    feature = "diagram-zenuml",
    feature = "diagram-c4",
    feature = "diagram-packet",
    feature = "diagram-class",
    feature = "diagram-requirement",
    feature = "diagram-event-modeling"
))]

use merman_core::{MermaidEngine, ParseOptions, presentation::SourcePresentationConfig};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgDebugOptions, SvgOutputPolicy, SvgPipelinePreset, SvgRenderOptions};
use merman_render::theme::{Appearance, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use serde_json::Value;

fn dark_native_theme() -> NativeTheme {
    let resolved = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))
        .expect("compile Studio dark preset");
    NativeTheme::new(resolved)
}

fn render_svg(
    source: &str,
    site_config: Value,
    native: Option<&NativeTheme>,
    preset: SvgPipelinePreset,
) -> String {
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(site_config));
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse diagram")
        .expect("render model");
    let environment = RenderEnvironment::deterministic();
    let session = native
        .map_or_else(
            || environment.begin_session(),
            |theme| environment.begin_session_with_native_theme(theme.clone()),
        )
        .expect("render session");
    let artifact = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .expect("prepare diagram");
    let rendered = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("dark-audit".into()),
                ..Default::default()
            },
            &SvgDebugOptions::default(),
        )
        .expect("render SVG");
    match preset {
        SvgPipelinePreset::ResvgSafe => {
            let pipeline = SvgOutputPolicy {
                preset: SvgPipelinePreset::ResvgSafe,
                ..SvgOutputPolicy::default()
            }
            .pipeline();
            rendered
                .finalize_resvg(&pipeline)
                .expect("finalize ResvgSafe SVG")
                .svg()
                .as_str()
                .to_owned()
        }
        _ => rendered.svg().to_owned(),
    }
}

fn collect_styles(svg: &str) -> String {
    let doc = roxmltree::Document::parse(svg).expect("valid SVG");
    doc.descendants()
        .filter(|node| node.has_tag_name("style"))
        .filter_map(|node| node.text())
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_resvg_safe_clean(svg: &str, label: &str) {
    let css = collect_styles(svg);
    assert!(
        !css.contains("var("),
        "{label}: ResvgSafe stylesheet leaked CSS var(): {css}"
    );
    assert!(
        !css.contains(":nth-of-type"),
        "{label}: ResvgSafe stylesheet leaked :nth-of-type: {css}"
    );
    assert!(
        !css.contains(":first-of-type"),
        "{label}: ResvgSafe stylesheet leaked :first-of-type: {css}"
    );
}

#[cfg(feature = "layout-elk")]
#[cfg(feature = "diagram-state")]
#[test]
fn state_dark_native_theme_omits_parity_red_edge_label_and_css_vars() {
    let source = "stateDiagram-v2\n  [*] --> Active\n  Active --> Done: finish\n";
    let theme = dark_native_theme();
    let svg = render_svg(
        source,
        serde_json::json!({}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "state-dark");
    let css = collect_styles(&svg);
    assert!(
        !css.contains(".statediagram .edgeLabel{color:red;}"),
        "native Theme v2 state stylesheet must not emit parity red edgeLabel rule: {css}"
    );

    let parity_svg = render_svg(
        source,
        serde_json::json!({}),
        None,
        SvgPipelinePreset::Parity,
    );
    assert!(
        collect_styles(&parity_svg).contains(".statediagram .edgeLabel{color:red;}"),
        "Mermaid parity state stylesheet must retain upstream rule"
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "diagram-flowchart")]
#[test]
fn flowchart_dark_native_theme_binds_anchor_and_handdrawn_edges_and_lowers_palette() {
    let theme = dark_native_theme();
    let connector = theme
        .resolved()
        .family("flowchart")
        .roles
        .stroke_connector
        .to_string();

    let source = "flowchart LR\n  A@{ shape: anchor } --> B[Target]\n";
    let svg = render_svg(
        source,
        serde_json::json!({"look": "handDrawn"}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "flowchart-dark-handdrawn");
    assert!(
        !svg.contains(r#"fill="black""#),
        "dark native flowchart anchor must not hardcode fill=\"black\": {svg}"
    );
    assert!(
        !svg.contains(r##"stroke="#000""##),
        "dark native hand-drawn flowchart edge must not hardcode stroke=\"#000\": {svg}"
    );
    assert!(
        svg.contains(&format!(r#"fill="{connector}""#)),
        "dark native anchor should bind connector color {connector}: {svg}"
    );

    // Also verify ResvgSafe strips dead flowchart-parity swimlane pseudo-class rules
    // when a categorical container palette is active.
    let palette_source = "flowchart TB\n  subgraph Group\n    A --> B\n  end\n";
    let palette_resvg = render_svg(
        palette_source,
        serde_json::json!({
            "theme": "redux-color",
            "look": "handDrawn",
            "layout": "dagre",
        }),
        None,
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&palette_resvg, "flowchart-palette-resvg");
    assert!(
        !collect_styles(&palette_resvg).contains(":not(.swimlane)"),
        "ResvgSafe must lower :not(.swimlane) container palette selectors"
    );
}

#[cfg(feature = "diagram-zenuml")]
#[test]
fn zenuml_dark_native_theme_binds_filled_fragment_icons_to_emphasis_ink() {
    let theme = dark_native_theme();
    let on_emphasis = theme
        .resolved()
        .family("zenuml")
        .roles
        .text_on_emphasis
        .to_string();
    let source = "zenuml\n  while(running) {\n    A->B: tick\n  }\n";
    let svg = render_svg(
        source,
        serde_json::json!({}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "zenuml-dark");
    let doc = roxmltree::Document::parse(&svg).expect("valid ZenUML SVG");
    let loop_icon = doc
        .descendants()
        .find(|node| node.attribute("data-icon") == Some("loop"))
        .expect("loop fragment icon");
    assert_eq!(
        loop_icon.attribute("fill"),
        Some(on_emphasis.as_str()),
        "loop icon must use Theme v2 text_on_emphasis instead of #000"
    );
}

#[cfg(feature = "diagram-c4")]
#[test]
fn c4_dark_native_theme_binds_relation_marker_defs_to_connector_ink() {
    let source = "C4Context\n  Person(u, \"User\")\n  System(s, \"App\")\n  Rel(u, s, \"Uses\")\n";

    // Default dark Studio uses canonical inline relation markers (no legacy <marker> defs).
    let canonical_theme = dark_native_theme();
    let canonical_connector = canonical_theme
        .resolved()
        .family("c4")
        .roles
        .stroke_connector
        .to_string();
    let canonical_svg = render_svg(
        source,
        serde_json::json!({}),
        Some(&canonical_theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&canonical_svg, "c4-dark-canonical");
    assert!(
        !canonical_svg.contains(r#"fill="black""#)
            && !canonical_svg.contains(r##"stroke="#000000""##),
        "dark native C4 canonical markers must not hardcode black/#000000: {canonical_svg}"
    );
    assert!(
        canonical_svg.contains(&format!(r#"fill="{canonical_connector}""#)),
        "expected canonical C4 relation marker in connector ink {canonical_connector}: {canonical_svg}"
    );

    // Classic marker_style falls back to write_c4_relation_defs, which must bind marker defs
    // to the connector role rather than hardcoded black/#000000.
    let classic_resolved = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"studio","form":{"marker_style":"classic"}}"#,
            Some(Appearance::Dark),
        )
        .expect("dark studio classic-marker theme");
    let classic_theme = NativeTheme::new(classic_resolved);
    let connector = classic_theme
        .resolved()
        .family("c4")
        .roles
        .stroke_connector
        .to_string();
    let svg = render_svg(
        source,
        serde_json::json!({}),
        Some(&classic_theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "c4-dark-classic");
    assert!(
        !svg.contains(r#"fill="black""#) && !svg.contains(r##"stroke="#000000""##),
        "dark native C4 markers must not hardcode black/#000000: {svg}"
    );
    let doc = roxmltree::Document::parse(&svg).expect("valid C4 SVG");
    let crosshead = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("marker")
                && node
                    .attribute("id")
                    .is_some_and(|id| id.ends_with("crosshead"))
        })
        .expect("crosshead marker");
    let paths: Vec<_> = crosshead
        .children()
        .filter(|node| node.has_tag_name("path"))
        .collect();
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0].attribute("fill"), Some(connector.as_str()));
    assert_eq!(paths[0].attribute("stroke"), Some(connector.as_str()));
    assert_eq!(paths[1].attribute("stroke"), Some(connector.as_str()));
    let filled_head = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("marker")
                && node
                    .attribute("id")
                    .is_some_and(|id| id.ends_with("filled-head"))
        })
        .expect("filled-head marker");
    let filled_path = filled_head
        .children()
        .find(|node| node.has_tag_name("path"))
        .expect("filled-head path");
    assert_eq!(filled_path.attribute("fill"), Some(connector.as_str()));
}

#[cfg(feature = "diagram-packet")]
#[test]
fn packet_dark_native_theme_binds_base_css_prefix_colors() {
    let theme = dark_native_theme();
    let roles = &theme.resolved().family("packet").roles;
    let source = "packet-beta\n  0-15: \"Source Port\"\n  16-31: \"Dest Port\"\n";
    let svg = render_svg(
        source,
        serde_json::json!({}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "packet-dark");
    let css = collect_styles(&svg);
    assert!(
        !css.contains("fill:#333;") && !css.contains("#333333") && !css.contains("#552222"),
        "dark native packet CSS must not leak hardcoded parity base colors: {css}"
    );
    assert!(
        css.contains(&format!("fill:{};", roles.text_primary)),
        "dark native packet root must use text_primary: {css}"
    );
    assert!(
        css.contains(&format!("stroke:{};", roles.stroke_connector)),
        "dark native packet markers must use stroke_connector: {css}"
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "diagram-class")]
#[test]
fn class_dark_native_theme_handdrawn_edges_bind_connector_ink() {
    let theme = dark_native_theme();
    let connector = theme
        .resolved()
        .family("class")
        .roles
        .stroke_connector
        .to_string();
    let source = "classDiagram\n  Animal <|-- Duck\n";
    let svg = render_svg(
        source,
        serde_json::json!({"look": "handDrawn"}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "class-dark-handdrawn");
    assert!(
        !svg.contains(r##"stroke="#000""##),
        "dark native hand-drawn class edges must not hardcode stroke=\"#000\": {svg}"
    );
    assert!(
        svg.contains(&format!(r#"stroke="{connector}""#)),
        "dark native hand-drawn class edges should bind connector color {connector}: {svg}"
    );
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "diagram-requirement")]
#[test]
fn requirement_dark_native_theme_handdrawn_passes_resvg_safe_without_hardcoded_black() {
    let theme = dark_native_theme();
    let source = "requirementDiagram\n  requirement r1 {\n    id: 1\n    text: Check\n    risk: high\n    verifymethod: test\n  }\n  element e1 {\n    type: service\n  }\n  e1 - satisfies -> r1\n";
    let svg = render_svg(
        source,
        serde_json::json!({"look": "handDrawn"}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "requirement-dark-handdrawn");
    assert!(
        !svg.contains(r##"stroke="#000000""##) && !svg.contains(r##"stroke="#000""##),
        "dark native hand-drawn requirement must not hardcode black strokes: {svg}"
    );
}

#[cfg(feature = "diagram-event-modeling")]
#[test]
fn eventmodeling_dark_native_theme_passes_resvg_safe_without_hardcoded_fallbacks() {
    let theme = dark_native_theme();
    let source = "eventmodeling\n  tf 01 ui Register\n  tf 02 cmd CreateAccount\n  tf 03 evt AccountCreated\n";
    let svg = render_svg(
        source,
        serde_json::json!({}),
        Some(&theme),
        SvgPipelinePreset::ResvgSafe,
    );
    assert_resvg_safe_clean(&svg, "eventmodeling-dark");
    assert!(
        !svg.contains(r#"fill="red""#)
            && !svg.contains(r#"stroke="black""#)
            && !svg.contains(r##"stroke="#000""##),
        "dark native eventmodeling must not leak hardcoded red/black paints: {svg}"
    );
}
