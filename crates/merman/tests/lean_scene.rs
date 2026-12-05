//! A real native scene consumer using only the additive lean Cargo entry points.
#![cfg(all(
    not(feature = "svg"),
    any(feature = "lean-draw-list", feature = "lean-compact-svg"),
    any(feature = "lean-flowchart", feature = "lean-sequence")
))]

use merman::{
    OperationControl, RenderError, Renderer,
    scene::{RenderResourcePolicy, ResourceLimitId},
};

#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
const FLOWCHART: &str =
    "flowchart LR\nA[\"Start & review<BR/>2 < 3 &lt;br&gt;\"] -->|next| B{Done}";
#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
const FLOWCHART_TEXT: &[&str] = &["Start & review", "2 < 3 <br>", "next", "Done"];
#[cfg(feature = "lean-sequence")]
const SEQUENCE: &str = "sequenceDiagram\nAlice->>Bob: Hi & bye < 3";

#[cfg(feature = "lean-draw-list")]
fn assert_draw_list(source: &str, family: &str, expected_text: &[&str]) {
    use merman::draw_list::{DrawItem, DrawRole};
    let renderer = Renderer::new();
    let draw = renderer.render_draw_list(source).expect("lean typed scene");
    assert_eq!(draw.schema_version(), 1);
    assert_eq!(draw.family(), family);
    assert!(draw.viewport().view_box.width > 0.0);
    assert!(draw.viewport().view_box.height > 0.0);
    assert!(
        draw.groups()
            .iter()
            .any(|group| group.role == DrawRole::Edge)
    );
    assert!(
        draw.groups()
            .iter()
            .any(|group| group.role == DrawRole::Node)
    );
    let text: Vec<&str> = draw
        .groups()
        .iter()
        .flat_map(|group| &group.items)
        .flat_map(|item| match item {
            DrawItem::Text(text) => vec![text.text.as_str()],
            DrawItem::TextRuns(text) => text.runs.iter().map(|run| run.text.as_str()).collect(),
            _ => Vec::new(),
        })
        .collect();
    for label in expected_text {
        assert!(text.contains(label), "missing label {label:?} in {text:?}");
    }
    let json = renderer.render_draw_list_json(source).unwrap();
    assert_eq!(merman::DrawList::from_json(&json).unwrap(), draw);

    let resource_policy = RenderResourcePolicy::interactive()
        .with_limit(ResourceLimitId::MaxLayoutJsonBytes, 32)
        .unwrap();
    let mut request = renderer.default_draw_list_request();
    request.environment = request.environment.with_resource_policy(resource_policy);
    assert!(matches!(
        renderer.render_draw_list_json_with(source, request, OperationControl::new()),
        Err(RenderError::ResourceLimitExceeded(_))
    ));
}

#[cfg(all(
    feature = "lean-flowchart",
    feature = "layout-shoal-flat",
    feature = "lean-draw-list"
))]
#[test]
fn flowchart_draw_list() {
    assert_draw_list(FLOWCHART, "flowchart", FLOWCHART_TEXT);
}

#[cfg(all(feature = "lean-sequence", feature = "lean-draw-list"))]
#[test]
fn sequence_draw_list() {
    assert_draw_list(SEQUENCE, "sequence", &["Alice", "Bob", "Hi & bye < 3"]);
}

#[cfg(feature = "lean-compact-svg")]
fn assert_compact_svg(source: &str, expected_text: &[&str]) {
    let renderer = Renderer::new();
    let svg = renderer
        .render_compact_svg(source)
        .expect("lean compact SVG");
    let parsed = roxmltree::Document::parse(&svg).expect("valid typed SVG XML");
    let root = parsed.root_element();
    assert_eq!(root.tag_name().name(), "svg");
    assert!(root.attribute("viewBox").is_some());
    assert!(
        !root
            .descendants()
            .any(|node| node.has_tag_name("foreignObject"))
    );
    for label in expected_text {
        assert!(
            root.descendants()
                .any(|node| node.is_text() && node.text() == Some(label)),
            "missing {label:?}: {svg}"
        );
    }
    let policy = RenderResourcePolicy::interactive()
        .with_limit(ResourceLimitId::MaxSvgBytes, 32)
        .unwrap();
    let request = renderer
        .default_compact_svg_request()
        .with_resource_policy(policy);
    assert!(matches!(
        renderer.render_compact_svg_with(source, request, OperationControl::new()),
        Err(RenderError::ResourceLimitExceeded(_))
    ));
}

#[cfg(all(
    feature = "lean-flowchart",
    feature = "layout-shoal-flat",
    feature = "lean-compact-svg"
))]
#[test]
fn flowchart_compact_svg() {
    assert_compact_svg(FLOWCHART, FLOWCHART_TEXT);
}

#[cfg(all(feature = "lean-sequence", feature = "lean-compact-svg"))]
#[test]
fn sequence_compact_svg() {
    assert_compact_svg(SEQUENCE, &["Alice", "Bob", "Hi & bye < 3"]);
}

#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
#[test]
fn flowchart_layout_admission_and_work_budget() {
    use merman::{LayoutBackend, scene::RenderError as SceneRenderError};

    let render = |renderer: &Renderer| {
        #[cfg(feature = "lean-draw-list")]
        let result = renderer.render_draw_list(FLOWCHART).map(|_| ());
        #[cfg(all(feature = "lean-compact-svg", not(feature = "lean-draw-list")))]
        let result = renderer.render_compact_svg(FLOWCHART).map(|_| ());
        result
    };
    let dagre = Renderer::builder()
        .with_default_layout(LayoutBackend::Dagre)
        .build()
        .unwrap();
    assert!(matches!(
        render(&dagre),
        Err(RenderError::Svg(
            SceneRenderError::UnsupportedSvgOutputProfile {
                reason: "flowchart-requires-shoal",
                ..
            }
        ))
    ));

    let renderer = Renderer::new();
    let policy = RenderResourcePolicy::interactive()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
        .unwrap();
    #[cfg(feature = "lean-draw-list")]
    let limited = {
        let mut request = renderer.default_draw_list_request();
        request.environment = request.environment.with_resource_policy(policy);
        renderer
            .render_draw_list_with(FLOWCHART, request, OperationControl::new())
            .map(|_| ())
    };
    #[cfg(all(feature = "lean-compact-svg", not(feature = "lean-draw-list")))]
    let limited = {
        let request = renderer
            .default_compact_svg_request()
            .with_resource_policy(policy);
        renderer
            .render_compact_svg_with(FLOWCHART, request, OperationControl::new())
            .map(|_| ())
    };
    assert!(matches!(
        limited,
        Err(RenderError::ResourceLimitExceeded(_))
    ));
}

fn assert_unsupported(source: &str, capability: &str) {
    #[cfg(feature = "lean-draw-list")]
    let result = Renderer::new().render_draw_list(source).map(|_| ());
    #[cfg(all(feature = "lean-compact-svg", not(feature = "lean-draw-list")))]
    let result = Renderer::new().render_compact_svg(source).map(|_| ());
    let Err(RenderError::Parse(diagnostic)) = result else {
        panic!("expected source capability failure for {source:?}, got {result:?}");
    };
    let details = diagnostic.terminal_diagnostic_details();
    assert_eq!(details.code, "merman.parse.unsupported_capability");
    assert_eq!(details.field.as_deref(), Some(capability));
}

#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
#[test]
fn unsupported_flowchart_source_capabilities() {
    assert_unsupported("flowchart LR\nA[\"<b>Rich</b>\"] --> B", "rich-html");
    assert_unsupported(
        "flowchart LR\nA --> B\nclick A \"https://example.com\"",
        "links",
    );
    assert_unsupported("flowchart LR\nA --> B\nstyle A fill:#f00", "css-styles");
    assert_unsupported(
        "%%{init: {'theme': 'dark'}}%%\nflowchart LR\nA --> B",
        "source-config",
    );
}

#[cfg(feature = "lean-sequence")]
#[test]
fn unsupported_sequence_source_config() {
    assert_unsupported(
        "---\nconfig:\n  theme: dark\n---\nsequenceDiagram\nAlice->>Bob: Hi",
        "source-config",
    );
}
