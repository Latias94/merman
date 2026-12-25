#![cfg(feature = "diagram-venn")]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;

use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::model::VennDiagramLayout;
use merman_render::resources::{
    RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
};
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};

const THEME_TYPOGRAPHY_SOURCE: &str = r#"venn-beta
title Typography Surface
set A["Alpha"]:20
  text A1["Nested Alpha"]
set B["Beta"]:12
union A,B["Shared"]:3
  text AB1["Nested Shared"]
"#;

#[test]
fn venn_adjacent_statements_reach_the_same_typed_layout_and_svg() {
    let separated = concat!(
        "venn-beta\nset A[Alpha]:20\nset B[Beta]:12\n",
        "union A,B[Shared]:3\ntext A note[set union text style]\n",
        "style A fill:rgb(1, 2, 3)\nstyle B fill:\"#123456\"\n",
    );
    let adjacent = concat!(
        "venn-beta\nset A[Alpha]:20set B[Beta]:12",
        "union A,B[Shared]:3text A note[set union text style]",
        "style A fill:rgb(1, 2, 3)style B fill:\"#123456\"\n",
    );
    let (expected_layout, expected_svg) = render_typed_venn(separated);
    let (actual_layout, actual_svg) = render_typed_venn(adjacent);
    assert_eq!(
        serde_json::to_value(actual_layout).unwrap(),
        serde_json::to_value(expected_layout).unwrap()
    );
    assert_eq!(actual_svg, expected_svg);
}

#[test]
fn venn_blank_and_non_string_roles_preserve_distinct_svg_and_html_fallbacks() {
    for explicit_default in [false, true] {
        for source_override in [false, true] {
            for local in [
                serde_json::json!(""),
                serde_json::json!(" "),
                serde_json::json!(false),
                serde_json::json!(7),
                serde_json::Value::Null,
                serde_json::json!("#654321"),
            ] {
                let mut site = serde_json::json!({
                    "themeVariables": {
                        "primaryTextColor": "#abcdef", "textColor": "#135724",
                        "vennSetTextColor": if source_override { serde_json::json!("#bbaa99") } else { local.clone() }
                    }
                });
                if explicit_default {
                    site["theme"] = serde_json::json!("default");
                }
                let source = if source_override {
                    format!(
                        "%%{{init: {}}}%%\n{THEME_TYPOGRAPHY_SOURCE}",
                        serde_json::json!({"themeVariables": {"vennSetTextColor": local}})
                    )
                } else {
                    THEME_TYPOGRAPHY_SOURCE.to_owned()
                };
                let engine = MermaidEngine::new().with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(site),
                );
                let metadata = engine.parse_metadata_sync(&source).unwrap();
                let effective_role = metadata
                    .effective_config
                    .as_value()
                    .pointer("/themeVariables/vennSetTextColor")
                    .unwrap();
                // With no authored theme selection, Venn's family default is redux-color.
                // Its nullish role derives from textColor; Default retains its constructor snapshot.
                let initialized = if source_override {
                    "#bbaa99"
                } else if explicit_default {
                    "#333"
                } else {
                    "#135724"
                };
                assert_eq!(
                    metadata.effective_config.get_str("theme"),
                    Some(if explicit_default {
                        "default"
                    } else {
                        "redux-color"
                    }),
                );
                assert_eq!(
                    *effective_role,
                    if local.is_null() {
                        serde_json::json!(initialized)
                    } else {
                        local.clone()
                    }
                );
                let (_, svg) = render_typed_venn_with_engine(&source, engine);
                let document = roxmltree::Document::parse(&svg).unwrap();
                let css = document
                    .descendants()
                    .find(|node| node.has_tag_name("style"))
                    .unwrap()
                    .text()
                    .unwrap();
                let data_rule = css
                    .split(".venn-text-node{")
                    .nth(1)
                    .unwrap()
                    .split('}')
                    .next()
                    .unwrap();
                let expected = if local.is_null() {
                    Some(initialized)
                } else {
                    local.as_str().filter(|value| value.starts_with('#'))
                };
                if let Some(color) = expected {
                    assert!(data_rule.contains(&format!("color:{color};")));
                } else {
                    assert!(
                        !data_rule.contains("color:"),
                        "local={local}, source={source_override}: {data_rule}"
                    );
                }
                let intersection = find_venn_area(&document, "A_B", "venn-intersection");
                let text_style = intersection
                    .children()
                    .find(|node| node.has_tag_name("text"))
                    .unwrap()
                    .attribute("style")
                    .unwrap();
                if local == serde_json::json!("") {
                    assert_eq!(text_style, "font-size: 24px;");
                    assert!(css.contains("#venn-test{fill:#135724;}"));
                } else {
                    assert!(
                        text_style.contains(&format!("fill: {};", expected.unwrap_or("#444"))),
                        "local={local}, source={source_override}: {text_style}"
                    );
                }
                assert!(!text_style.contains("#abcdef"));
            }
        }
    }
}

fn render_typed_venn(input: &str) -> (VennDiagramLayout, String) {
    render_typed_venn_with_engine(input, MermaidEngine::new())
}

fn render_typed_venn_with_engine(
    input: &str,
    engine: MermaidEngine,
) -> (VennDiagramLayout, String) {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let parsed = engine
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    assert_eq!(parsed.metadata().diagram_type, "venn");

    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("layout ok");
    let projection = artifact.layout_json().expect("serialize Venn layout");
    let layout: VennDiagramLayout =
        serde_json::from_value(projection["layout"]["VennDiagram"].clone())
            .expect("Venn layout projection");
    let svg = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("venn-test".to_string()),
                ..Default::default()
            },
            &SvgDebugOptions::default(),
        )
        .expect("render SVG")
        .svg()
        .to_owned();

    (layout, svg)
}

fn try_render_venn_svg_with_resource_policy(
    input: &str,
    resource_policy: RenderResourcePolicy,
) -> merman_render::Result<String> {
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(resource_policy)
        .begin_session()
        .expect("begin Venn resource-bound session");
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .expect("parse Venn resource-bound fixture")
        .expect("detect Venn resource-bound fixture")
        .into_presentation();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)?;
    let rendered = artifact.render_svg(
        &SvgRenderOptions {
            diagram_id: Some("venn-bounded".to_string()),
            ..Default::default()
        },
        &SvgDebugOptions::default(),
    )?;
    Ok(rendered.svg().to_owned())
}

#[test]
fn venn_family_svg_accepts_exact_max_svg_bytes_and_rejects_one_byte_less() {
    let source = "venn-beta\nset A[\"Alpha\"]:20\nset B[\"Beta\"]:12\nunion A,B[\"Shared\"]:3\n";
    let baseline = try_render_venn_svg_with_resource_policy(
        source,
        RenderResourcePolicy::unbounded_for_trusted_input(),
    )
    .expect("render the unbounded Venn baseline");
    let exact_bytes = baseline.len();
    assert!(exact_bytes > 1, "Venn fixture must emit a non-empty SVG");

    let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, exact_bytes)
        .expect("valid exact Venn SVG byte ceiling");
    let exact = try_render_venn_svg_with_resource_policy(source, exact_policy)
        .expect("the exact Venn family SVG byte ceiling must succeed");
    assert_eq!(exact.as_bytes(), baseline.as_bytes());

    let below_exact = exact_bytes - 1;
    let below_policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, below_exact)
        .expect("valid below-exact Venn SVG byte ceiling");
    let error = try_render_venn_svg_with_resource_policy(source, below_policy)
        .expect_err("one byte below the Venn family SVG size must fail");
    let merman_render::Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected Venn MaxSvgBytes rejection, got {error}");
    };
    assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
    assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput);
    assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
    assert_eq!(limit.max, below_exact);
    assert!(limit.actual > limit.max);
    assert!(limit.explicit_overrides.iter().any(|resource_override| {
        resource_override.id == ResourceLimitId::MaxSvgBytes
            && resource_override.value == below_exact
    }));
}

fn find_venn_area<'a, 'input>(
    document: &'a roxmltree::Document<'input>,
    sets: &str,
    class: &str,
) -> roxmltree::Node<'a, 'input> {
    document
        .descendants()
        .find(|node| {
            node.has_tag_name("g")
                && node.attribute("data-venn-sets") == Some(sets)
                && node
                    .attribute("class")
                    .is_some_and(|classes| classes.split_whitespace().any(|item| item == class))
        })
        .unwrap_or_else(|| panic!("Venn area `{sets}` with class `{class}`"))
}

#[test]
fn venn_typed_render_model_outputs_classic_svg_structure() {
    let input = r##"venn-beta
title Product Surface
set A["Core"]:20
set B["Editor"]:14
union A,B["Shared"]:4
"##;

    let (layout, svg) = render_typed_venn(input);
    assert_eq!(layout.areas.len(), 3);
    assert!(svg.contains(r#"aria-roledescription="venn""#));
    assert!(svg.contains(r#"viewBox="0 0 800 450""#));
    assert!(svg.contains(r#"<text class="venn-title""#));
    assert!(svg.contains(">Product Surface</text>"));
    assert!(svg.contains(r#"<g transform="translate(0, 24)">"#));
    assert!(svg.contains(r#"class="venn-area venn-circle venn-set-0""#));
    assert!(svg.contains(r#"class="venn-area venn-circle venn-set-1""#));
    assert!(svg.contains(r#"class="venn-area venn-intersection""#));
    assert!(svg.contains(r#"data-venn-sets="A_B""#));
    assert!(svg.contains(">Core</tspan></text>"));
    assert!(svg.contains(">Shared</tspan></text>"));
}

#[test]
fn venn_non_default_theme_rederives_title_and_set_text_colors() {
    let input = r##"%%{init: {"theme": "base", "themeVariables": {"titleColor": "#123456", "textColor": "#abcdef"}}}%%
venn-beta
title Dependency Surface
set A["Alpha"]:20
set B["Beta"]:12
union A,B["Shared"]:3
"##;

    let (_, svg) = render_typed_venn_with_engine(
        input,
        MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "secure": []
            })),
        ),
    );

    assert!(
        svg.contains(".venn-title{font-size:32px;fill:#123456;"),
        "Venn stylesheet title fill must use the non-Default calculated dependency: {svg}"
    );
    assert!(
        svg.contains(r#"class="venn-title" font-size="16px" text-anchor="middle" dominant-baseline="middle" x="50%" y="16" style="fill: #123456;""#),
        "Venn title terminal must use the same calculated dependency: {svg}"
    );
    assert!(
        svg.contains(".venn-intersection text{font-size:48px;fill:#abcdef;"),
        "Venn set text must use the non-Default textColor dependency: {svg}"
    );
}

#[test]
fn venn_default_theme_preserves_constructor_snapshot_colors() {
    let input = r##"%%{init: {"theme": "default", "themeVariables": {"titleColor": "#123456", "textColor": "#abcdef"}}}%%
venn-beta
title Constructor Snapshot
set A["Alpha"]:20
set B["Beta"]:12
union A,B["Shared"]:3
"##;

    let (_, svg) = render_typed_venn_with_engine(
        input,
        MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "secure": []
            })),
        ),
    );

    assert!(
        svg.contains(".venn-title{font-size:32px;fill:#333;"),
        "Default Venn title must retain its constructor snapshot: {svg}"
    );
    assert!(
        svg.contains(r#"class="venn-title" font-size="16px" text-anchor="middle" dominant-baseline="middle" x="50%" y="16" style="fill: #333;""#),
        "Default Venn terminal title must retain its constructor snapshot: {svg}"
    );
    assert!(
        svg.contains(".venn-intersection text{font-size:48px;fill:#333;"),
        "Default Venn set text must retain its constructor snapshot: {svg}"
    );
}

#[test]
fn venn_styles_and_text_nodes_render_inline_overrides() {
    let input = r##"%%{init: {"venn": {"useDebugLayout": true}, "themeVariables": {"vennSetTextColor": "#222222"}}}%%
venn-beta
set A["Frontend"]:20
  text A1["React"]
set B["Backend"]:16
union A,B["API"]:5
  text AB1["OpenAPI"]
style A fill:#ff6b6b, color:#101010, stroke:#202020, stroke-width:7, fill-opacity:0.42
style A,B fill:#00ffcc, color:#003333
style A1 color:#123456
"##;

    let (_layout, svg) = render_typed_venn(input);

    assert!(svg.contains(r#"style="fill: #ff6b6b; fill-opacity: 0.42; stroke: #202020; stroke-width: 7; stroke-opacity: 0.95;""#));
    assert!(svg.contains(r#"style="font-size: 24px; fill: #101010;""#));
    assert!(svg.contains(r#"style="fill-opacity: 1; fill: #00ffcc;""#));
    assert!(svg.contains(r#"style="font-size: 24px; fill: #003333;""#));
    assert!(svg.contains(r#"<g class="venn-text-nodes">"#));
    assert!(svg.contains(r#"<g class="venn-text-area" font-size="20px">"#));
    assert!(svg.contains(r#"class="venn-text-debug-circle""#));
    assert!(svg.contains(r#"class="venn-text-debug-cell""#));
    assert!(svg.contains(r#"<foreignObject class="venn-text-node-fo""#));
    assert!(svg.contains(r#"<span xmlns="http://www.w3.org/1999/xhtml" class="venn-text-node""#));
    assert!(svg.contains("color: #123456;\">React</span>"));
}

#[test]
fn venn_canonical_typed_path_renders_svg() {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            r##"%%{init: {"venn": {"useMaxWidth": false, "width": 640, "height": 360}}}%%
venn-beta
set A
set B
union A,B
"##,
            ParseOptions::strict(),
        )
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    assert_eq!(parsed.metadata().diagram_type, "venn");

    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("layout ok");
    assert_eq!(artifact.family_id(), merman_render::DiagramFamilyId::VENN);
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render SVG")
        .svg()
        .to_owned();

    assert!(svg.contains(r#"aria-roledescription="venn""#));
    assert!(svg.contains(r#"viewBox="0 0 640 360""#));
    assert!(!svg.contains(r#"width="100%""#));
    assert!(svg.contains(r#"height="360""#));
    assert!(svg.contains(r#"class="venn-area venn-intersection""#));
}

#[test]
fn venn_typed_layout_and_canonical_renderer_agree() {
    let input = r##"venn-beta
set A
set B
union A,B
"##;

    let (layout, svg) = render_typed_venn(input);

    assert_eq!(layout.areas.len(), 3);
    assert!(svg.contains(r#"aria-roledescription="venn""#));
    assert!(svg.contains(r#"class="venn-area venn-circle venn-set-0""#));
}

#[test]
fn venn_repeated_union_members_keep_upstream_constraints_and_finite_geometry() {
    let input = r##"venn-beta
set A["Alpha"]:20
set B["Beta"]:12
union A,A,B["Repeated"]:3
"##;

    let (layout, svg) = render_typed_venn(input);
    let (repeated_layout, repeated_svg) = render_typed_venn(input);

    // Mermaid 11.16 enumerates member positions, then de-duplicates pair keys. Therefore A,A,B
    // contributes exactly the A,A self-pair and the A,B pair to the layout-only constraints.
    assert_eq!(
        layout
            .areas
            .iter()
            .map(|area| (area.sets.join("|"), area.size))
            .collect::<Vec<_>>(),
        [
            ("A".to_string(), 20.0),
            ("B".to_string(), 12.0),
            ("A|A|B".to_string(), 3.0),
            ("A|A".to_string(), 5.0),
            ("A|B".to_string(), 3.0),
        ]
    );
    assert_eq!(
        serde_json::to_value(&layout).expect("serialize first typed layout"),
        serde_json::to_value(&repeated_layout).expect("serialize repeated typed layout"),
        "the source-backed Venn optimizer must remain deterministic"
    );
    assert_eq!(svg, repeated_svg);

    for area in &layout.areas {
        assert!(area.size.is_finite(), "non-finite size for {:?}", area.sets);
        assert!(
            area.text_x.is_finite() && area.text_y.is_finite(),
            "non-finite label position for {:?}",
            area.sets
        );
        assert!(!area.path.is_empty(), "missing path for {:?}", area.sets);
        assert!(
            !area.path.contains("NaN") && !area.path.contains("inf"),
            "non-finite path for {:?}: {}",
            area.sets,
            area.path
        );
        assert_eq!(area.circles.len(), area.sets.len());
        for circle in &area.circles {
            assert!(
                circle.x.is_finite()
                    && circle.y.is_finite()
                    && circle.radius.is_finite()
                    && circle.radius > 0.0,
                "non-finite circle for {:?}: {circle:?}",
                area.sets
            );
        }
    }

    let document = roxmltree::Document::parse(&svg).expect("valid repeated-member Venn SVG");
    let self_pair = find_venn_area(&document, "A_A", "venn-intersection");
    let repeated_union = find_venn_area(&document, "A_A_B", "venn-intersection");
    for area in [self_pair, repeated_union] {
        let path = area
            .children()
            .find(|child| child.has_tag_name("path"))
            .and_then(|path| path.attribute("d"))
            .expect("rendered intersection path");
        assert!(!path.is_empty());
        assert!(!path.contains("NaN") && !path.contains("inf"));
    }
    assert_eq!(svg.matches(">Repeated</tspan></text>").count(), 1);
}

#[cfg(feature = "rough-svg")]
#[test]
fn venn_hand_drawn_generation_consumes_the_operation_work_budget() {
    let policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 20_000)
        .unwrap();
    let source = "---\nconfig:\n  look: classic\n  handDrawnSeed: 1\n  venn:\n    width: 4096\n    height: 4096\n---\nvenn-beta\nset A\n";
    try_render_venn_svg_with_resource_policy(source, policy)
        .expect("the small model and classic geometry fit the work budget");
    let error = match try_render_venn_svg_with_resource_policy(
        &source.replace("look: classic", "look: handDrawn"),
        policy,
    ) {
        Ok(_) => panic!("hachure generation must consume the remaining operation work budget"),
        Err(error) => error,
    };
    let merman_render::Error::ResourceLimitExceeded(details) = error else {
        panic!("expected generation work rejection, got {error}");
    };
    assert_eq!(details.limit, ResourceLimitId::MaxLayoutWorkUnits.as_str());
    assert_eq!(details.cause, ResourceLimitCause::Ceiling);
    assert_eq!(details.phase, ResourceLimitPhase::LayoutModel);
}

#[cfg(feature = "rough-svg")]
#[test]
fn venn_hand_drawn_replaces_styled_areas_with_seeded_rough_paths() {
    let input = r##"---
config:
  look: handDrawn
  handDrawnSeed: 1
---
venn-beta
set A
set B
union A,B
style A fill:#ff6b6b,stroke:#202020,stroke-width:7
style A,B fill:#ffe66d,color:#003333
"##;

    let (_, svg) = render_typed_venn(input);
    let document = roxmltree::Document::parse(&svg).expect("valid Venn SVG");
    let circle_a = find_venn_area(&document, "A", "venn-circle");
    let circle_a_children: Vec<_> = circle_a
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(circle_a_children.len(), 2);
    assert!(circle_a_children[0].has_tag_name("g"));
    assert!(circle_a_children[1].has_tag_name("text"));

    let circle_a_paths: Vec<_> = circle_a_children[0]
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(circle_a_paths.len(), 2);
    assert!(circle_a_paths.iter().all(|path| path.has_tag_name("path")));
    assert_eq!(
        circle_a_paths[0].attribute("stroke"),
        Some("rgba(255, 107, 107, 0.3)")
    );
    assert_eq!(circle_a_paths[0].attribute("stroke-width"), Some("2"));
    assert_eq!(circle_a_paths[0].attribute("fill"), Some("none"));
    assert_eq!(circle_a_paths[1].attribute("stroke"), Some("#202020"));
    assert_eq!(circle_a_paths[1].attribute("stroke-width"), Some("7"));
    assert_eq!(circle_a_paths[1].attribute("fill"), Some("none"));

    let circle_b = find_venn_area(&document, "B", "venn-circle");
    let circle_b_fill_d = circle_b
        .children()
        .find(roxmltree::Node::is_element)
        .and_then(|rough_group| rough_group.children().find(roxmltree::Node::is_element))
        .and_then(|path| path.attribute("d"))
        .expect("set B rough fill path");
    assert_ne!(circle_a_paths[0].attribute("d"), Some(circle_b_fill_d));

    let intersection = find_venn_area(&document, "A_B", "venn-intersection");
    let intersection_children: Vec<_> = intersection
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(intersection_children.len(), 2);
    assert!(intersection_children[0].has_tag_name("g"));
    assert!(intersection_children[1].has_tag_name("text"));
    let intersection_paths: Vec<_> = intersection_children[0]
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(intersection_paths.len(), 1);
    assert_eq!(
        intersection_paths[0].attribute("stroke"),
        Some("rgba(255, 230, 109, 0.7)")
    );
    assert_eq!(intersection_paths[0].attribute("stroke-width"), Some("2"));
    assert_eq!(intersection_paths[0].attribute("fill"), Some("none"));

    let (_, repeated_svg) = render_typed_venn(input);
    assert_eq!(svg, repeated_svg);

    let (_, other_seed_svg) =
        render_typed_venn(&input.replace("handDrawnSeed: 1", "handDrawnSeed: 2"));
    let other_seed_document =
        roxmltree::Document::parse(&other_seed_svg).expect("valid Venn SVG for another seed");
    let other_seed_circle_a_fill_d = find_venn_area(&other_seed_document, "A", "venn-circle")
        .children()
        .find(roxmltree::Node::is_element)
        .and_then(|rough_group| rough_group.children().find(roxmltree::Node::is_element))
        .and_then(|path| path.attribute("d"))
        .expect("set A rough fill path for another seed");
    assert_ne!(
        circle_a_paths[0].attribute("d"),
        Some(other_seed_circle_a_fill_d)
    );
}

#[cfg(feature = "rough-svg")]
#[test]
fn venn_hand_drawn_keeps_unstyled_intersection_path_transparent() {
    let input = r##"---
config:
  look: handDrawn
  handDrawnSeed: 1
---
venn-beta
set A
set B
union A,B
"##;

    let (_, svg) = render_typed_venn(input);
    let document = roxmltree::Document::parse(&svg).expect("valid Venn SVG");
    let circle_a = find_venn_area(&document, "A", "venn-circle");
    let circle_a_fill = circle_a
        .children()
        .find(roxmltree::Node::is_element)
        .and_then(|rough_group| rough_group.children().find(roxmltree::Node::is_element))
        .expect("set A rough fill path");
    assert_eq!(
        circle_a_fill.attribute("stroke"),
        Some("rgba(232, 121, 249, 0.3)")
    );

    let intersection = find_venn_area(&document, "A_B", "venn-intersection");
    let children: Vec<_> = intersection
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();

    assert_eq!(children.len(), 2);
    assert!(children[0].has_tag_name("path"));
    assert_eq!(children[0].attribute("style"), Some("fill-opacity: 0;"));
    assert!(children[1].has_tag_name("text"));
}

#[test]
fn venn_font_ampersand_is_xml_text_encoded_without_changing_css() {
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
            "themeVariables": {"fontFamily": "\"A&B\", monospace"}
        })),
    );
    let (_, svg) = render_typed_venn_with_engine(THEME_TYPOGRAPHY_SOURCE, engine);
    let document =
        roxmltree::Document::parse(&svg).expect("font ampersand must produce valid SVG XML");
    let css = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .unwrap();
    assert!(css.contains("font-family:\"A&B\",monospace;"));
    assert!(svg.contains("A&amp;B"));
}

#[allow(unused_imports)]
use crate::common;

#[test]
fn native_theme_v2_venn_composites_circle_ink_and_preserves_source_paint() {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::ThemeCompiler;

    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,"extends":"paper",
                "roles":{"canvas":"#FFFFFF","text.primary":"#FFFFFF","text.title":"#123456"},
                "typography":{"sans":["Venn Body","sans-serif"],"base_size_px":18},
                "appearances":{"light":{"data":{"ink":["#15505D","#54216B","#713336","#433511"],"fill":["#CCEEDD","#EEDDEE","#EEDDDD","#EEEEDD"]}}}
            }"##,
            None,
        )
        .unwrap();
    let source = concat!(
        "venn-beta\ntitle Venn Roles\n",
        "set A[\"Alpha\"]:20\nset B[\"Beta\"]:12\nunion A,B[\"Overlap\"]:3\n",
        "style A fill:#aabbcc\n",
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let prepared = family::prepare(
        parsed.presentation(),
        &LayoutOptions::default(),
        RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap(),
    )
    .unwrap();
    let rendered = prepared
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let dom = roxmltree::Document::parse(rendered.svg()).unwrap();
    let circles = dom
        .descendants()
        .filter(|node| {
            node.attribute("class").is_some_and(|classes| {
                classes
                    .split_whitespace()
                    .any(|class| class == "venn-circle")
            })
        })
        .map(|node| {
            node.children()
                .find(|node| node.has_tag_name("path"))
                .unwrap()
                .attribute("style")
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert!(circles[0].contains("fill: #aabbcc; fill-opacity: 0.45;"));
    assert!(circles[1].contains("fill: #EEDDEE; fill-opacity: 0.45; stroke: #54216B;"));
    let overlap = dom
        .descendants()
        .find(|node| node.has_tag_name("tspan") && node.text() == Some("Overlap"))
        .unwrap();
    assert!(
        overlap
            .parent_element()
            .unwrap()
            .attribute("style")
            .unwrap()
            .contains("fill: #000000;")
    );
    let title = dom
        .descendants()
        .find(|node| node.attribute("class") == Some("venn-title"))
        .unwrap();
    assert_eq!(title.attribute("font-size"), Some("22.5px"));
}

#[test]
fn native_theme_v2_venn_uses_the_theme_tone_on_a_transparent_canvas() {
    use merman_render::theme::{Appearance, Color, NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let input =
        "venn-beta\nset A[\"Alpha\"]:20\n  text A1[\"Nested Alpha\"]\nstyle A fill:transparent\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
        .unwrap()
        .unwrap();
    for appearance in [Appearance::Light, Appearance::Dark] {
        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, Some(appearance))
            .unwrap();
        let expected = theme.family("venn").roles.text_primary;
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap()
            .with_canvas_background(Color::TRANSPARENT);
        let artifact =
            family::prepare(parsed.presentation(), &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
        let label = doc
            .descendants()
            .find(|node| node.has_tag_name("tspan") && node.text() == Some("Alpha"))
            .unwrap();
        assert!(
            label
                .parent_element()
                .unwrap()
                .attribute("style")
                .unwrap()
                .contains(&format!("fill: {expected};")),
            "{appearance:?}"
        );
        let nested = doc
            .descendants()
            .find(|node| {
                node.attribute("class") == Some("venn-text-node")
                    && node.text() == Some("Nested Alpha")
            })
            .unwrap();
        assert!(
            nested
                .attribute("style")
                .unwrap()
                .contains(&format!("color: {expected};")),
            "{appearance:?}"
        );
    }
}
