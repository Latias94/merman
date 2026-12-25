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
    "flowchart LR\nA[\"雪 & review<BR/><br>2 < 3 &lt;br&gt;\"] -->|next| B{Done}";
#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
const FLOWCHART_TEXT: &[&str] = &["雪 & review", "2 < 3 <br>", "next", "Done"];
#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
const STYLED_FLOWCHART: &str = r#"flowchart LR
accTitle: Release & review
accDescr {Build and ship}
A["雪<br/><br>café</BR >終"]:::hot -->|next| B[Ship]
B -->|last| C[Done]
classDef hot fill:#112233,stroke:navy,color:#443322,stroke-width:2px
class B hot
style A fill:rgb(18, 52, 86),stroke-width:4px,stroke-dasharray:6 2,rx:8px,ry:4
linkStyle default stroke:navy,color:#224466
linkStyle 0 stroke:#2468ac,stroke-width:5px,stroke-dasharray:7\,3,color:#aa1177
"#;
#[cfg(feature = "lean-sequence")]
const SEQUENCE: &str = "sequenceDiagram\ntitle Release status\naccTitle: Status\naccDescr {A message}\nAlice->>Bob: Hi & bye < 3<br/>雪";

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
    let binary = renderer.render_draw_list_binary(source).unwrap();
    assert_eq!(binary, draw.to_binary().unwrap());
    assert_eq!(merman::DrawList::from_binary(&binary).unwrap(), draw);
    let expanded_request = renderer
        .default_draw_list_request()
        .with_expand_markers(true);
    let expanded_binary = renderer
        .render_draw_list_binary_with(source, expanded_request.clone(), OperationControl::new())
        .unwrap();
    let expanded_json = renderer
        .render_draw_list_json_with(source, expanded_request, OperationControl::new())
        .unwrap();
    assert_eq!(
        merman::DrawList::from_binary(&expanded_binary).unwrap(),
        merman::DrawList::from_json(&expanded_json).unwrap()
    );

    let resource_policy = RenderResourcePolicy::interactive()
        .with_limit(ResourceLimitId::MaxLayoutJsonBytes, 32)
        .unwrap();
    let mut request = renderer.default_draw_list_request();
    request.environment = request.environment.with_resource_policy(resource_policy);
    assert!(matches!(
        renderer.render_draw_list_json_with(source, request.clone(), OperationControl::new()),
        Err(RenderError::ResourceLimitExceeded(_))
    ));
    assert!(matches!(
        renderer.render_draw_list_binary_with(source, request, OperationControl::new()),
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
    assert_draw_list(
        SEQUENCE,
        "sequence",
        &["Alice", "Bob", "Hi & bye < 3", "雪", "Release status"],
    );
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

#[cfg(all(
    feature = "lean-flowchart",
    feature = "layout-shoal-flat",
    feature = "lean-compact-svg"
))]
#[test]
fn flowchart_compact_svg_emits_accessibility_metadata() {
    let svg = Renderer::new()
        .render_compact_svg(STYLED_FLOWCHART)
        .unwrap();
    let dom = roxmltree::Document::parse(&svg).unwrap();
    let root = dom.root_element();
    for (tag, aria, label) in [
        ("title", "aria-labelledby", "Release & review"),
        ("desc", "aria-describedby", "Build and ship"),
    ] {
        let node = root.children().find(|node| node.has_tag_name(tag)).unwrap();
        assert_eq!(node.text(), Some(label));
        assert_eq!(node.attribute("id"), root.attribute(aria));
    }
}

#[cfg(all(
    feature = "lean-flowchart",
    feature = "layout-shoal-flat",
    feature = "lean-draw-list"
))]
#[test]
fn flowchart_draw_list_projects_inline_class_and_link_paint() {
    use merman::draw_list::{DrawItem, DrawPathCommand, DrawRole};

    let draw = Renderer::new().render_draw_list(STYLED_FLOWCHART).unwrap();
    let edge = draw
        .groups()
        .iter()
        .find(|group| group.role == DrawRole::Edge)
        .unwrap();
    let [DrawItem::Path(edge)] = edge.items.as_slice() else {
        panic!("missing edge path")
    };
    let stroke = edge.paint.stroke.unwrap();
    let rgb = |color: merman::draw_list::DrawColor| [color.red, color.green, color.blue];
    assert_eq!(rgb(stroke.color), [36.0, 104.0, 172.0]);
    assert_eq!(stroke.width, 5.0);
    assert_eq!(stroke.dash, Some([7.0, 3.0]));
    let node = draw
        .groups()
        .iter()
        .find(|group| group.role == DrawRole::Node)
        .unwrap();
    let node_path = node
        .items
        .iter()
        .find_map(|item| match item {
            DrawItem::Path(path) => Some(path),
            _ => None,
        })
        .unwrap();
    let stroke = node_path.paint.stroke.unwrap();
    assert_eq!(stroke.width, 4.0);
    assert_eq!(stroke.dash, Some([6.0, 2.0]));
    assert_eq!(rgb(node_path.paint.fill.unwrap()), [18.0, 52.0, 86.0]);
    assert!(node_path.commands.iter().any(
        |command| matches!(command, DrawPathCommand::ArcTo { radii, .. } if *radii == [8.0, 4.0])
    ));
    let labels = |role| {
        draw.groups()
            .iter()
            .filter(move |group| group.role == role)
            .flat_map(|group| &group.items)
            .filter_map(|item| match item {
                DrawItem::Text(text) => Some(text),
                _ => None,
            })
    };
    let label = |name| {
        labels(DrawRole::Node)
            .find(|text| text.text == name)
            .unwrap()
    };
    let y = |name| label(name).position[1];
    assert!(((y("café") - y("雪")) - 2.0 * (y("終") - y("café"))).abs() < 1e-5);
    assert_eq!(label("Ship").style.fill.red, 68.0);
    let caption = labels(DrawRole::EdgeLabel)
        .find(|text| text.text == "next")
        .unwrap();
    assert_eq!(caption.style.fill.red, 170.0);
}

#[cfg(all(feature = "lean-sequence", feature = "lean-compact-svg"))]
#[test]
fn sequence_compact_svg() {
    assert_compact_svg(
        SEQUENCE,
        &[
            "Alice",
            "Bob",
            "Hi & bye < 3",
            "雪",
            "Release status",
            "Status",
            "A message",
        ],
    );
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
            SceneRenderError::UnsupportedLayoutBackend {
                backend: "dagre",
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
        "flowchart LR\nA[\"One<br class='x'>Two\"] --> B",
        "rich-html",
    );
    assert_unsupported(
        "flowchart LR\nA --> B\nclick A \"https://example.com\"",
        "links",
    );
    assert_unsupported(
        "%%{init: {'theme': 'dark'}}%%\nflowchart LR\nA --> B",
        "source-config",
    );
}

#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
#[test]
fn rejects_unprojected_flowchart_styles() {
    for body in [
        "style A fill:#f00,filter:none",
        "classDef hot background:red\nclass A hot",
        "linkStyle 0 stroke-dasharray:1 2 3",
        "linkStyle default background:red",
    ] {
        let source = format!("flowchart LR\nA --> B\n{body}");
        #[cfg(feature = "lean-compact-svg")]
        let result = Renderer::new().render_compact_svg(&source).map(|_| ());
        #[cfg(not(feature = "lean-compact-svg"))]
        let result = Renderer::new().render_draw_list(&source).map(|_| ());
        assert!(
            matches!(
                result,
                Err(RenderError::Svg(
                    merman::scene::RenderError::UnsupportedSvgOutputProfile { .. }
                ))
            ),
            "{source}: {result:?}"
        );
    }
}

#[cfg(feature = "lean-sequence")]
#[test]
fn unsupported_sequence_source_config() {
    assert_unsupported(
        "---\nconfig:\n  theme: dark\n---\nsequenceDiagram\nAlice->>Bob: Hi",
        "source-config",
    );
}
