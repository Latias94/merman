use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::svg::{IconPack, IconRegistry, SvgDebugOptions, SvgRenderOptions};

fn render_svg_from_text(text: &str, diagram_id: &str) -> String {
    render_svg_from_text_with_options(
        text,
        &SvgRenderOptions {
            diagram_id: Some(diagram_id.to_string()),
            ..SvgRenderOptions::default()
        },
    )
}

fn render_svg_from_text_with_options(text: &str, options: &SvgRenderOptions) -> String {
    render_svg_from_text_with_environment(text, options, &RenderEnvironment::deterministic())
}

fn render_svg_from_text_with_environment(
    text: &str,
    options: &SvgRenderOptions,
    environment: &RenderEnvironment,
) -> String {
    render_svg_from_text_with_engine_and_environment(
        text,
        options,
        &MermaidEngine::new(),
        environment,
    )
}

fn render_svg_from_text_with_engine_and_environment(
    text: &str,
    options: &SvgRenderOptions,
    engine: &MermaidEngine,
    environment: &RenderEnvironment,
) -> String {
    let session = environment.begin_session().unwrap();
    let parsed = futures::executor::block_on(
        engine.parse_diagram_for_render_model(text, ParseOptions::default()),
    )
    .expect("parse ok")
    .expect("diagram detected")
    .into_presentation();

    let layout_options = LayoutOptions::default();
    let artifact = family::prepare(&parsed, &layout_options, session).expect("layout ok");
    artifact
        .render_svg(options, &SvgDebugOptions::default())
        .expect("render svg")
        .svg()
        .to_owned()
}

fn assert_scoped_marker(svg: &str, diagram_id: &str, local_id: &str) {
    let scoped_id = format!(r#"id="{diagram_id}-{local_id}""#);
    let scoped_url = format!(r#"url(#{diagram_id}-{local_id})"#);
    let bare_id = format!(r#"id="{local_id}""#);
    let bare_url = format!(r#"url(#{local_id})"#);

    assert!(
        svg.contains(&scoped_id),
        "expected scoped marker definition `{scoped_id}` in SVG:\n{svg}"
    );
    assert!(
        svg.contains(&scoped_url),
        "expected scoped marker reference `{scoped_url}` in SVG:\n{svg}"
    );
    assert!(
        !svg.contains(&bare_id),
        "expected no bare marker definition `{bare_id}` in SVG:\n{svg}"
    );
    assert!(
        !svg.contains(&bare_url),
        "expected no bare marker reference `{bare_url}` in SVG:\n{svg}"
    );
}

fn assert_scoped_definition_id(svg: &str, diagram_id: &str, local_id: &str) {
    let scoped_id = format!(r#"id="{diagram_id}-{local_id}""#);
    let bare_id = format!(r#"id="{local_id}""#);

    assert!(
        svg.contains(&scoped_id),
        "expected scoped definition `{scoped_id}` in SVG:\n{svg}"
    );
    assert!(
        !svg.contains(&bare_id),
        "expected no bare definition `{bare_id}` in SVG:\n{svg}"
    );
}

fn assert_css_root_scope_normalizes_selector_significant_id_characters(family: &str, source: &str) {
    const DIAGRAM_ID: &str = "seq:prod.v1";
    const NORMALIZED_ID: &str = "seq-prod-v1";

    let svg = render_svg_from_text(source, DIAGRAM_ID);
    let document = roxmltree::Document::parse(&svg).expect("valid SVG");
    assert_eq!(
        document.root_element().attribute("id"),
        Some(NORMALIZED_ID),
        "{family} must normalize the XML id spelling"
    );
    let css = document
        .descendants()
        .filter(|node| node.has_tag_name("style"))
        .filter_map(|node| node.text())
        .collect::<String>();
    assert!(
        css.contains("#seq-prod-v1"),
        "{family} must use the normalized root selector: {css}"
    );
    for invalid_selector_prefix in [
        "#seq:prod.v1{",
        "#seq:prod.v1 ",
        "#seq:prod.v1.",
        "#seq:prod.v1[",
    ] {
        assert!(
            !css.contains(invalid_selector_prefix),
            "{family} emitted an unescaped root selector {invalid_selector_prefix:?}: {css}"
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn css_root_scope_normalizes_selector_significant_ids_across_families() {
    for (family, source) in [
        ("Flowchart", "flowchart TD\n  A --> B\n"),
        ("State", "stateDiagram-v2\n  [*] --> Ready\n"),
        ("Class", "classDiagram\n  class Ready\n"),
        (
            "Kanban",
            "kanban\n  todo[Todo]\n    task[Write regression]\n",
        ),
        ("Block", "block\n  A[\"Alpha\"] --> B[\"Beta\"]\n"),
        (
            "C4",
            "C4Context\nPerson(customer, \"Customer\")\nSystem(system, \"System\")\nRel(customer, system, \"Uses\")\n",
        ),
        (
            "Journey",
            "journey\n  section Work\n    Write regression: 5: Developer\n",
        ),
        ("Timeline", "timeline\n  section Release\n    2026 : Ship\n"),
        ("EventModeling", "eventmodeling\ntf 01 ui View\n"),
        (
            "Ishikawa",
            "ishikawa-beta\n Root cause\n  Process\n   Slow step\n",
        ),
        (
            "Packet",
            "packet-beta\n0-7: \"Header\"\n8-15: \"Payload\"\n",
        ),
        ("Cynefin", "cynefin-beta\ncomplex\n\"A\"\n"),
        ("ER", "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n"),
        ("GitGraph", "gitGraph\n  commit id: \"1\"\n"),
        (
            "Venn",
            "venn-beta\nset A[\"Alpha\"]:20\nset B[\"Beta\"]:12\nunion A,B[\"Shared\"]:3\n",
        ),
    ] {
        assert_css_root_scope_normalizes_selector_significant_id_characters(family, source);
    }
}

#[test]
fn c4_marker_ids_are_prefixed_with_diagram_svg_id() {
    let svg = render_svg_from_text(
        r#"C4Context
Person(customer, "Customer")
System(system, "System")
Rel(customer, system, "Uses")"#,
        "m15-c4",
    );

    assert_scoped_marker(&svg, "m15-c4", "arrowhead");
}

#[test]
fn journey_marker_ids_are_prefixed_with_diagram_svg_id() {
    let svg = render_svg_from_text(
        r#"journey
title My day
section Work
  Make tea: 5: Me
  Write code: 3: Me"#,
        "m15-journey",
    );

    assert_scoped_marker(&svg, "m15-journey", "arrowhead");
}

#[test]
fn timeline_marker_ids_are_prefixed_with_diagram_svg_id() {
    let svg = render_svg_from_text(
        r#"timeline
title Release
section Phase
  Alpha : Build
  Beta : Test"#,
        "m15-timeline",
    );

    assert_scoped_marker(&svg, "m15-timeline", "arrowhead");
}

#[test]
fn vertical_timeline_preserves_upstream_marker_contract() {
    let svg = render_svg_from_text(
        r#"timeline TD
title Release
section Phase
  Alpha : Build
  Beta : Test"#,
        "m15-timeline-vertical",
    );

    assert!(
        svg.contains(r#"id="undefined-arrowhead""#),
        "expected Mermaid's vertical Timeline marker id:\n{svg}"
    );
    assert!(
        svg.contains(r#"marker-end="url(#arrowhead)""#),
        "expected Mermaid's vertical Timeline marker reference:\n{svg}"
    );
    assert!(
        !svg.contains(r#"id="m15-timeline-vertical-arrowhead""#)
            && !svg.contains(r#"url(#m15-timeline-vertical-arrowhead)"#),
        "vertical Timeline must not use the horizontal renderer's scoped marker contract:\n{svg}"
    );
}

#[test]
fn sequence_marker_ids_are_prefixed_without_exposing_raster_proof_markers() {
    let svg = render_svg_from_text(
        r#"sequenceDiagram
autonumber
Alice->>Bob: Hello
Bob-->>Alice: Back"#,
        "m15-sequence",
    );

    assert_scoped_marker(&svg, "m15-sequence", "arrowhead");
    assert_scoped_marker(&svg, "m15-sequence", "sequencenumber");
    assert_scoped_definition_id(&svg, "m15-sequence", "computer");
    assert_scoped_definition_id(&svg, "m15-sequence", "database");
    assert_scoped_definition_id(&svg, "m15-sequence", "clock");
    assert_scoped_definition_id(&svg, "m15-sequence", "solidTopArrowHead");
    assert_scoped_definition_id(&svg, "m15-sequence", "solidBottomArrowHead");
    assert_scoped_definition_id(&svg, "m15-sequence", "stickTopArrowHead");
    assert_scoped_definition_id(&svg, "m15-sequence", "stickBottomArrowHead");
    assert!(
        !svg.contains("-merman-fill-stroke-paint"),
        "renderer-owned raster proof metadata must not leak into the public SVG:\n{svg}"
    );
    assert!(
        svg.contains(r#"data-et="life-line" data-id="Alice""#),
        "expected sequence lifeline data attributes:\n{svg}"
    );
    assert!(
        svg.contains(r#"data-et="message" data-id="i1" data-from="Alice" data-to="Bob""#),
        "expected sequence message data attributes:\n{svg}"
    );
    assert!(
        svg.contains(r#"[id="m15-sequence-arrowhead"] path"#),
        "expected sequence CSS to target the exact prefixed marker ID:\n{svg}"
    );
    assert!(
        svg.contains(r#"[id="m15-sequence-sequencenumber"]"#),
        "expected sequence CSS to target the exact prefixed sequence number ID:\n{svg}"
    );
    assert!(
        !svg.contains(r#"#arrowhead path"#),
        "expected no exact bare arrowhead CSS selector:\n{svg}"
    );
    assert!(
        !svg.contains(r#"#sequencenumber"#),
        "expected no exact bare sequence number CSS selector:\n{svg}"
    );
}

#[test]
fn gantt_task_and_exclude_ids_are_prefixed_with_diagram_svg_id() {
    let svg = render_svg_from_text(
        r#"gantt
dateFormat YYYY-MM-DD
excludes 2024-01-02
section Work
  Build: a1, 2024-01-01, 3d"#,
        "m15-gantt",
    );

    assert_scoped_definition_id(&svg, "m15-gantt", "a1");
    assert_scoped_definition_id(&svg, "m15-gantt", "a1-text");
    assert_scoped_definition_id(&svg, "m15-gantt", "exclude-2024-01-02");
}

#[test]
fn gantt_prototype_like_task_ids_are_prefixed_with_diagram_svg_id() {
    let svg = render_svg_from_text(
        r#"gantt
dateFormat YYYY-MM-DD
section Work
  Proto task: __proto__, 2024-01-01, 1d
  Ctor task: constructor, 2024-01-02, 1d"#,
        "m15-gantt-proto",
    );

    assert_scoped_definition_id(&svg, "m15-gantt-proto", "__proto__");
    assert_scoped_definition_id(&svg, "m15-gantt-proto", "__proto__-text");
    assert_scoped_definition_id(&svg, "m15-gantt-proto", "constructor");
    assert_scoped_definition_id(&svg, "m15-gantt-proto", "constructor-text");
}

#[cfg(feature = "layout-elk")]
#[test]
fn flowchart_iconify_internal_ids_are_scoped_per_node() {
    let pack = br##"{
        "prefix":"test",
        "icons":{
            "clip":{
                "body":"<defs><clipPath id=\"clip\"><path id=\"shape\" d=\"M0 0H16V16H0z\"/></clipPath></defs><path data-icon=\"fixture\" clip-path=\"url(#clip)\" d=\"M0 0H16V16H0z\"/><use href=\"#shape\" xlink:href=\"#shape\"/>"
            }
        }
    }"##;
    let registry = IconRegistry::from_packs([IconPack::new(pack)]).unwrap();

    let environment = RenderEnvironment::deterministic().with_icon_registry(registry);
    let svg = render_svg_from_text_with_environment(
        r#"flowchart TD
A@{ icon: "test:clip", label: "A" }
B@{ icon: "test:clip", label: "B" }
A --> B"#,
        &SvgRenderOptions {
            diagram_id: Some("m15-flowchart-icons".to_string()),
            ..SvgRenderOptions::default()
        },
        &environment,
    );

    assert!(!svg.contains(r#"id="clip""#), "{svg}");
    assert!(!svg.contains(r#"id="shape""#), "{svg}");
    assert!(!svg.contains(r#"url(#clip)"#), "{svg}");
    assert!(!svg.contains(r##"href="#shape""##), "{svg}");
    assert_eq!(svg.matches(r#"data-icon="fixture""#).count(), 2, "{svg}");

    let ids = internal_iconify_ids(&svg);
    assert_eq!(ids.len(), 4, "{svg}");
    let unique = ids.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), ids.len(), "{svg}");
}

#[test]
fn tree_view_iconify_internal_ids_are_scoped_per_node_and_deterministic() {
    let icon_body = r##"<defs><clipPath id="none"><path id="shape" d="M0 0H16V16H0z"/></clipPath></defs><path data-icon="tree-view-id-fixture" fill="none" clip-path="url(#none)" d="M0 0H16V16H0z"/><use href="#shape" xlink:href="#shape"/><animate begin="shape.end;shape.click"/>"##;
    let foo = serde_json::json!({
        "prefix": "foo",
        "icons": {
            "bar-baz": { "body": icon_body },
            "bar-baz-2": { "body": icon_body }
        }
    })
    .to_string();
    let foo_bar = serde_json::json!({
        "prefix": "foo-bar",
        "icons": { "baz": { "body": icon_body } }
    })
    .to_string();
    let registry = IconRegistry::from_packs([
        IconPack::new(foo.as_bytes()),
        IconPack::new(foo_bar.as_bytes()),
    ])
    .unwrap();
    let environment = RenderEnvironment::deterministic().with_icon_registry(registry);
    let options = SvgRenderOptions {
        diagram_id: Some("m15-tree-view-icons".to_string()),
        ..SvgRenderOptions::default()
    };
    let input = "treeView-beta\nRoot\n    One icon(foo:bar-baz)\n    Two icon(foo-bar:baz)\n    Three icon(foo:bar-baz-2)\n";
    let loose_engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(
            serde_json::json!({ "securityLevel": "loose" }),
        ),
    );

    let svg = render_svg_from_text_with_engine_and_environment(
        input,
        &options,
        &loose_engine,
        &environment,
    );
    let repeated_svg = render_svg_from_text_with_engine_and_environment(
        input,
        &options,
        &loose_engine,
        &environment,
    );

    assert_eq!(svg, repeated_svg);
    assert!(!svg.contains(r#"id="none""#), "{svg}");
    assert!(!svg.contains(r#"id="shape""#), "{svg}");
    assert!(!svg.contains(r#"url(#none)"#), "{svg}");
    assert!(!svg.contains(r##"href="#shape""##), "{svg}");
    assert!(!svg.contains("shape.end"), "{svg}");
    assert!(!svg.contains("shape.click"), "{svg}");
    assert_eq!(svg.matches(r#"fill="none""#).count(), 3, "{svg}");
    assert_eq!(
        svg.matches(r#"data-icon="tree-view-id-fixture""#).count(),
        3,
        "{svg}"
    );

    let document = roxmltree::Document::parse(&svg).expect("valid SVG");
    let inline_icons = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("g") && node.attribute("class") == Some("treeView-node-icon")
        })
        .count();
    assert_eq!(inline_icons, 3, "{svg}");

    let ids = internal_iconify_ids(&svg);
    assert_eq!(ids.len(), 6, "{svg}");
    let unique = ids.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), ids.len(), "{svg}");

    let defined_ids = document
        .descendants()
        .filter_map(|node| node.attribute("id"))
        .collect::<std::collections::BTreeSet<_>>();
    let local_reference_targets = document
        .descendants()
        .flat_map(|node| node.attributes())
        .filter_map(|attribute| {
            let value = attribute.value();
            if attribute.name() == "href" {
                value.strip_prefix('#').map(str::to_string)
            } else {
                value
                    .strip_prefix("url(#")
                    .and_then(|value| value.strip_suffix(')'))
                    .map(str::to_string)
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        local_reference_targets
            .iter()
            .filter(|target| target.starts_with("IconifyId"))
            .count(),
        3,
        "{svg}"
    );
    for target in local_reference_targets {
        assert!(
            defined_ids.contains(target.as_str()),
            "reference target `{target}` has no matching id in SVG:\n{svg}"
        );
    }
}

#[cfg(feature = "layout-cytoscape")]
#[test]
fn architecture_builtin_icon_internal_ids_are_scoped_per_node() {
    let svg = render_svg_from_text(
        r#"architecture-beta
  service a(database)[A]
  service b(database)[B]
  a:R --> L:b"#,
        "m15-architecture-icons",
    );

    assert!(!svg.contains(r#"id="b""#), "{svg}");
    assert!(!svg.contains(r#"id="c""#), "{svg}");
    assert!(!svg.contains(r#"id="d""#), "{svg}");
    assert!(!svg.contains(r#"id="e""#), "{svg}");

    let ids = internal_iconify_ids(&svg);
    assert_eq!(ids.len(), 8, "{svg}");
    let unique = ids.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), ids.len(), "{svg}");
}

#[cfg(feature = "layout-cytoscape")]
#[test]
fn architecture_builtin_icons_without_internal_ids_skip_iconify_id_scoping() {
    let svg = render_svg_from_text(
        r#"architecture-beta
  service a(server)[A]
  service b(server)[B]
  a:R --> L:b"#,
        "m15-architecture-server-icons",
    );

    assert_eq!(internal_iconify_ids(&svg).len(), 0, "{svg}");
    assert_eq!(
        svg.matches(r#"<rect x="17.5" y="17.5""#).count(),
        2,
        "{svg}"
    );
}

fn internal_iconify_ids(svg: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut index = 0;
    while let Some(relative) = svg[index..].find(r#"id="IconifyId"#) {
        let id_start = index + relative + r#"id=""#.len();
        let id_end = svg[id_start..].find('"').expect("id end") + id_start;
        ids.push(svg[id_start..id_end].to_string());
        index = id_end + 1;
    }
    ids
}

#[allow(unused_imports)]
use crate::common;
