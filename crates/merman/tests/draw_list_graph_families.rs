#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-class",
        feature = "diagram-state",
        feature = "diagram-er"
    ),
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal",
        feature = "layout-grid",
        feature = "layout-layered"
    )
))]

use merman::draw_list::{DrawItem, DrawList, DrawRole};
use merman::svg::SvgOutputProfile;
#[cfg(feature = "diagram-er")]
use merman::theme::BuiltinPreset;
use merman::theme::{Color, ThemeCompiler, ThemeSelection};
use merman::{DrawListRequest, OperationControl, RenderError, Renderer, SvgRequest};

const BACKENDS: &[&str] = &[
    #[cfg(feature = "layout-dagre")]
    "dagre",
    #[cfg(feature = "layout-elk")]
    "elk",
    #[cfg(feature = "layout-shoal")]
    "shoal",
    #[cfg(feature = "layout-grid")]
    "grid",
    #[cfg(feature = "layout-layered")]
    "layered",
];

const FAMILIES: &[(&str, &str, &str)] = &[
    #[cfg(feature = "diagram-class")]
    ("class", "classDiagram\nAlpha --> Beta : uses", "uses"),
    #[cfg(feature = "diagram-state")]
    ("state", "stateDiagram-v2\nAlpha --> Beta : next", "next"),
    #[cfg(feature = "diagram-er")]
    ("er", "erDiagram\nAlpha ||--o{ Beta : owns", "owns"),
];

fn source(backend: &str, look: &str, body: &str) -> String {
    format!(
        "---\nconfig:\n  layout: {backend}\n  look: {look}\n  htmlLabels: false\n  class:\n    htmlLabels: false\n  state:\n    htmlLabels: false\n---\n{body}"
    )
}

fn compact() -> SvgRequest {
    SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact)
}

fn render_scene(source: &str, family: &str, request: SvgRequest) -> DrawList {
    let renderer = Renderer::new();
    let svg = renderer
        .render_svg_with(source, request.clone(), OperationControl::new())
        .unwrap_or_else(|error| panic!("{family} compact SVG: {error}\n{source}"));
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    let root = document.root_element();
    assert_eq!(root.tag_name().name(), "svg");
    assert!(
        !root
            .descendants()
            .any(|node| node.has_tag_name("foreignObject"))
    );
    let tree = usvg::Tree::from_str(
        svg.svg(),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .unwrap();
    let size = tree.size().to_int_size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height()).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    assert!(pixmap.pixels().iter().any(|pixel| pixel.alpha() != 0));

    let request = DrawListRequest::from(request);
    let read_draw = |expand| {
        let json = renderer
            .render_draw_list_json_with(
                source,
                request.clone().with_expand_markers(expand),
                OperationControl::new(),
            )
            .unwrap_or_else(|error| panic!("{family} DrawList: {error}\n{source}"));
        let draw = DrawList::from_json(&json).unwrap();
        assert_eq!(draw.family(), family);
        assert_eq!(draw.markers().is_empty(), expand);
        draw
    };
    let draw = read_draw(false);
    let expanded = read_draw(true);
    assert_eq!(draw.viewport(), expanded.viewport());
    let view_box = draw.viewport().view_box;
    let svg_view_box: Vec<f64> = root
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|component| component.parse().unwrap())
        .collect();
    assert_eq!(
        svg_view_box,
        [view_box.x, view_box.y, view_box.width, view_box.height]
    );
    assert!(items(&expanded).all(|item| match item {
        DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } => {
            path.start_marker.is_none() && path.end_marker.is_none()
        }
        _ => true,
    }));
    assert!(
        expanded
            .edge_layers()
            .paths
            .iter()
            .flatten()
            .all(|layer| { layer.start_marker.is_none() && layer.end_marker.is_none() })
    );
    assert!(items(&expanded).count() > items(&draw).count());
    draw
}

fn items(draw: &DrawList) -> impl Iterator<Item = &DrawItem> {
    draw.groups().iter().flat_map(|group| &group.items)
}

fn has_text(draw: &DrawList, label: &str) -> bool {
    items(draw).any(|item| match item {
        DrawItem::Text(text) => text.text == label,
        DrawItem::TextRuns(text) => text.runs.iter().any(|run| run.text == label),
        _ => false,
    })
}

fn assert_roles(draw: &DrawList, roles: &[DrawRole]) {
    for role in roles {
        assert!(
            draw.groups().iter().any(|group| group.role == *role),
            "missing {role:?}"
        );
    }
}

#[test]
fn graph_families_share_compact_svg_and_draw_list_across_backends() {
    for &(family, body, label) in FAMILIES {
        for backend in BACKENDS {
            let diagram = source(backend, "classic", body);
            let draw = render_scene(&diagram, family, compact());
            assert_roles(
                &draw,
                &[DrawRole::Node, DrawRole::Edge, DrawRole::EdgeLabel],
            );
            for text in ["Alpha", "Beta", label] {
                assert!(
                    has_text(&draw, text),
                    "missing {text:?} in {family}/{backend}"
                );
            }
        }
    }
}

#[test]
fn graph_families_project_plain_labels_with_html_labels_enabled() {
    for &(family, body, label) in FAMILIES {
        let diagram =
            source(BACKENDS[0], "classic", body).replace("htmlLabels: false", "htmlLabels: true");
        let draw = render_scene(&diagram, family, compact());
        for text in ["Alpha", "Beta", label] {
            assert!(has_text(&draw, text), "missing {text:?} in {family}");
        }
    }
}

#[test]
fn graph_families_paint_solid_canvases_and_native_hard_shadows() {
    let canvas = Color::rgb(234, 239, 246);
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"monograph","form":{"elevation":{"kind":"layered_stack","layers":[{"dx":3.0,"dy":4.0,"blur":0.0,"color":"#16243A","opacity":0.35}]}}}"##,
            None,
        )
        .unwrap();
    let request = compact()
        .with_native_theme(ThemeSelection::compiled(theme))
        .with_background(canvas);
    for &(family, body, _) in FAMILIES {
        let draw = render_scene(
            &source(BACKENDS[0], "classic", body),
            family,
            request.clone(),
        );
        let background = draw.viewport().canvas.unwrap();
        assert_eq!(
            [
                background.red,
                background.green,
                background.blue,
                background.alpha
            ],
            [234.0, 239.0, 246.0, 1.0]
        );
        assert_eq!(draw.groups()[0].role, DrawRole::Depth);
        assert!(
            draw.groups()
                .iter()
                .any(|group| group.role == DrawRole::Depth && !group.items.is_empty())
        );
    }
}

fn assert_unsupported(diagram: &str, request: SvgRequest) {
    let renderer = Renderer::new();
    let svg = renderer.render_svg_with(diagram, request.clone(), OperationControl::new());
    assert!(
        matches!(
            svg,
            Err(RenderError::Svg(
                merman_render::Error::UnsupportedSvgOutputProfile { .. }
            ))
        ),
        "expected compact SVG rejection for {diagram}\n{svg:?}"
    );
    let draw = renderer.render_draw_list_with(diagram, request.into(), OperationControl::new());
    assert!(
        matches!(
            draw,
            Err(RenderError::Svg(
                merman_render::Error::UnsupportedSvgOutputProfile { .. }
            ))
        ),
        "expected DrawList rejection for {diagram}\n{draw:?}"
    );
}

#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn graph_families_reject_hand_drawn_and_gradient_canvases() {
    let gradient = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"monograph","roles":{"canvas":{"kind":"linear_gradient","stops":[{"offset":0.0,"color":"#FFFFFF"},{"offset":1.0,"color":"#EEEEEE"}]}}}"##,
            None,
        )
        .unwrap();
    let gradient = compact().with_native_theme(ThemeSelection::compiled(gradient));
    for &(_, body, _) in FAMILIES {
        assert_unsupported(&source(BACKENDS[0], "handDrawn", body), compact());
        assert_unsupported(&source(BACKENDS[0], "classic", body), gradient.clone());
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_rejects_authored_html() {
    assert_unsupported(
        &source(
            BACKENDS[0],
            "classic",
            "classDiagram\nclass Alpha[\"<span style='color:red'>Alpha</span>\"]\nAlpha --> Beta",
        ),
        compact(),
    );
}

#[cfg(all(feature = "diagram-class", feature = "math"))]
#[test]
fn class_rejects_unvectorized_math() {
    assert_unsupported(
        &source(
            BACKENDS[0],
            "classic",
            "classDiagram\nclass Alpha[\"$$x^2$$\"]\nAlpha --> Beta",
        ),
        compact().with_environment(merman::SvgEnvironment::default().with_compiled_math_renderer()),
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn graph_families_preserve_mermaid_parity_svg_structure() {
    for &(family, body, label) in FAMILIES {
        let svg = Renderer::builder()
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
            .build()
            .unwrap()
            .render_svg(&source(BACKENDS[0], "classic", body))
            .unwrap();
        let document = roxmltree::Document::parse(svg.svg()).unwrap();
        let root = document.root_element();
        assert!(
            root.attribute("aria-roledescription")
                .unwrap()
                .starts_with(family)
        );
        assert!(root.attribute("viewBox").is_some());
        assert!(
            !root
                .descendants()
                .any(|node| node.attribute("data-scene-role").is_some())
        );
        assert!(root.descendants().any(|node| node.has_tag_name("marker")));
        assert!(
            root.descendants()
                .any(|node| node.is_text() && node.text() == Some(label))
        );
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_owns_namespace_member_note_and_relation_paint() {
    let body = r#"classDiagram
direction LR
namespace Domain {
    class Actor {
        <<interface>>
        +String name
        +open() bool
    }
    class Document
}
Actor "1" o-- "0..*" Document : shares
Document *-- Page : contains
Actor <|-- Editor : extends
Editor ..> Document : uses
Editor --() Callback
note for Actor "Owns a name"
"#;
    let draw = render_scene(&source(BACKENDS[0], "classic", body), "class", compact());
    assert_roles(
        &draw,
        &[DrawRole::Cluster, DrawRole::Note, DrawRole::EdgeLabel],
    );
    for text in [
        "Domain",
        "Actor",
        "+String name",
        "+open() : bool",
        "0..*",
        "shares",
        "Owns a name",
    ] {
        assert!(has_text(&draw, text), "missing {text:?}");
    }
    assert!(draw.markers().len() >= 4);
    assert!(draw.markers().iter().any(|marker| {
        marker
            .commands
            .iter()
            .any(|command| matches!(command, merman::draw_list::DrawPathCommand::ArcTo { .. }))
    }));
    assert!(items(&draw).any(|item| matches!(item, DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } if path.paint.stroke.is_some_and(|stroke| stroke.dash.is_some()))));
}

#[cfg(feature = "diagram-class")]
#[test]
fn class_draw_list_preserves_class_navigation_metadata() {
    let renderer =
        Renderer::new().with_presentation_engine(merman::MermaidEngine::new().with_site_config(
            merman::SourcePresentationConfig::from_value(
                serde_json::json!({"securityLevel": "loose"}),
            ),
        ));
    let diagram = source(
        BACKENDS[0],
        "classic",
        "classDiagram\nAlpha --> Beta\nclick Alpha href \"https://example.com/alpha\" \"Open Alpha\"",
    );
    let draw = renderer.render_draw_list(&diagram).unwrap();
    let linked = draw
        .groups()
        .iter()
        .find(|group| group.interaction.is_some())
        .unwrap();
    assert_eq!(linked.id.as_deref(), Some("Alpha"));
    let interaction = linked.interaction.as_ref().unwrap();
    assert_eq!(
        interaction.href.as_deref(),
        Some("https://example.com/alpha")
    );
    assert_eq!(interaction.tooltip.as_deref(), Some("Open Alpha"));
}

#[cfg(feature = "diagram-state")]
#[test]
fn state_keeps_comparison_signs_in_labels() {
    let body = "stateDiagram-v2\nstate \"x < 10\" as Waiting\nWaiting --> Failed : attempts > 3\nnote right of Waiting : retries > 0\n";
    for diagram in [body.to_owned(), source(BACKENDS[0], "classic", body)] {
        let draw = render_scene(&diagram, "state", compact());
        for expected in ["x < 10", "attempts > 3", "retries > 0"] {
            assert!(
                has_text(&draw, expected),
                "missing {expected:?} in draw list for:\n{diagram}"
            );
        }
    }
}

#[cfg(feature = "diagram-state")]
#[test]
fn state_owns_composite_note_pseudostate_and_loop_paint() {
    let body = r#"stateDiagram-v2
state Fork <<fork>>
state Join <<join>>
state Choice <<choice>>
state "Active title" as Active
[*] --> Fork
Fork --> Active
Fork --> Passive
Active --> Join
Passive --> Join
Join --> Choice
Choice --> [*]
Choice --> Fork : retry
Active --> Active : refresh
note right of Active : Keep active
state Active {
    [*] --> Start
    Start --> Finish : advance
    --
    [*] --> Waiting
    Waiting --> Done
}
"#;
    let draw = render_scene(&source(BACKENDS[0], "classic", body), "state", compact());
    assert_roles(
        &draw,
        &[DrawRole::Cluster, DrawRole::Note, DrawRole::EdgeLabel],
    );
    for text in ["Active title", "refresh", "advance", "Keep active"] {
        assert!(has_text(&draw, text), "missing {text:?}");
    }
    assert!(
        items(&draw)
            .filter(|item| matches!(item, DrawItem::Circle { .. }))
            .count()
            >= 3
    );
    assert!(items(&draw).any(|item| matches!(item, DrawItem::Polygon { .. } | DrawItem::Path(_))));
}

#[cfg(all(feature = "diagram-state", feature = "layout-dagre"))]
#[test]
fn state_dagre_compact_arrow_follows_the_vertical_edge_in_resvg() {
    let source = source("dagre", "classic", "stateDiagram-v2\nA --> B");
    let output = Renderer::new()
        .render_svg_with(&source, compact(), OperationControl::new())
        .unwrap();
    let svg = output.svg();
    let xml = roxmltree::Document::parse(svg).unwrap();
    let path = xml
        .descendants()
        .find(|node| node.has_tag_name("path") && node.attribute("marker-end").is_some())
        .unwrap();
    let data = path.attribute("d").unwrap();
    let mut points = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let bytes = data.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let cmd = bytes[i] as char;
        i += 1;
        let start = i;
        while i < bytes.len() && !(bytes[i] as char).is_ascii_alphabetic() {
            i += 1;
        }
        let nums: Vec<f64> = data[start..i]
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<f64>()
                    .unwrap_or_else(|_| panic!("invalid number {s:?} in {data}"))
            })
            .collect();
        match cmd {
            'M' | 'L' => {
                for pair in nums.as_chunks::<2>().0 {
                    cur_x = pair[0];
                    cur_y = pair[1];
                    points.push((cur_x, cur_y));
                }
            }
            'H' => {
                for &x in &nums {
                    cur_x = x;
                    points.push((cur_x, cur_y));
                }
            }
            'V' => {
                for &y in &nums {
                    cur_y = y;
                    points.push((cur_x, cur_y));
                }
            }
            'C' => {
                for chunk in nums.as_chunks::<6>().0 {
                    cur_x = chunk[4];
                    cur_y = chunk[5];
                    points.push((cur_x, cur_y));
                }
            }
            'Q' => {
                for chunk in nums.as_chunks::<4>().0 {
                    cur_x = chunk[2];
                    cur_y = chunk[3];
                    points.push((cur_x, cur_y));
                }
            }
            'A' => {
                for chunk in nums.as_chunks::<7>().0 {
                    cur_x = chunk[5];
                    cur_y = chunk[6];
                    points.push((cur_x, cur_y));
                }
            }
            other => panic!("unexpected path command {other:?} in {data}"),
        }
    }
    let (tip_x, tip_y) = *points.last().unwrap();
    let (previous_x, previous_y) = points[points.len() - 2];
    assert_eq!(tip_x, previous_x, "{data}");
    assert!(tip_y > previous_y, "{data}");
    let marker_ref = path.attribute("marker-end").unwrap();
    let marker = xml
        .descendants()
        .find(|node| {
            node.has_tag_name("marker")
                && node
                    .attribute("id")
                    .is_some_and(|id| marker_ref == format!("url(#{id})"))
        })
        .unwrap();
    let marker = &svg[marker.range()];
    let width = path.attribute("stroke-width").unwrap_or("1");
    let (left, top) = (tip_x - 12.0, tip_y - 18.0);
    let isolated = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="240" viewBox="{left} {top} 24 24"><defs>{marker}</defs><path d="{data}" fill="none" stroke="black" stroke-width="{width}" marker-end="{marker_ref}"/></svg>"#
    );
    let tree = usvg::Tree::from_str(
        &isolated,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .unwrap();
    let mut pixels = resvg::tiny_skia::Pixmap::new(240, 240).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixels.as_mut(),
    );
    let wing_ink = |range: std::ops::Range<usize>| {
        pixels
            .pixels()
            .as_chunks::<240>()
            .0
            .iter()
            .flat_map(|row| &row[range.clone()])
            .map(|pixel| u32::from(pixel.alpha()))
            .sum::<u32>()
    };
    let left_wing = wing_ink(0..103);
    let right_wing = wing_ink(137..240);
    assert!(
        left_wing.min(right_wing) > 10000,
        "{left_wing}, {right_wing}"
    );
    assert!(
        left_wing.abs_diff(right_wing) < left_wing / 20,
        "{left_wing}, {right_wing}"
    );
    if let Some(path) = std::env::var_os("MERMAN_STATE_ARROW_PNG") {
        pixels.fill(resvg::tiny_skia::Color::WHITE);
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::identity(),
            &mut pixels.as_mut(),
        );
        pixels.save_png(path).unwrap();
    }
}

#[test]
fn compact_graph_families_report_the_theme_css_trust_boundary() {
    let renderer =
        Renderer::new().with_presentation_engine(merman::MermaidEngine::new().with_site_config(
            merman::SourcePresentationConfig::from_value(serde_json::json!({
                "themeCSS": ".node { stroke: red; }"
            })),
        ));
    for (family, body, _) in FAMILIES {
        let source = source(BACKENDS[0], "classic", body);
        for trusted in [false, true] {
            let mut request = DrawListRequest::from(compact());
            request.environment = request.environment.with_trusted_theme_css(trusted);
            let error = renderer
                .render_draw_list_with(&source, request, OperationControl::new())
                .unwrap_err();
            if trusted {
                assert!(
                    matches!(
                        error,
                        RenderError::Svg(merman_render::Error::UnsupportedSvgOutputProfile { .. })
                    ),
                    "{family}: {error}"
                );
            } else {
                assert!(
                    matches!(
                        error,
                        RenderError::Svg(merman_render::Error::UntrustedThemeCss)
                    ),
                    "{family}: {error}"
                );
            }
        }
    }
}

#[cfg(feature = "diagram-er")]
#[test]
fn er_transparent_override_suppresses_preset_texture_and_preserves_ring_cutouts() {
    let source = source(
        BACKENDS[0],
        "classic",
        "erDiagram\nAlpha ||--o{ Beta : owns",
    );
    let request =
        compact().with_native_theme(ThemeSelection::preset(BuiltinPreset::Blueprint, None));
    let renderer = Renderer::new();
    assert!(matches!(
        renderer.render_svg_with(&source, request.clone(), OperationControl::new()),
        Err(RenderError::Svg(
            merman_render::Error::UnsupportedSvgOutputProfile { .. }
        ))
    ));
    let draw = render_scene(&source, "er", request.with_background(Color::TRANSPARENT));
    assert!(items(&draw).any(|item| matches!(item, DrawItem::WindowedPath { window, .. } if !window.circle_cutouts.is_empty())));
}

#[cfg(all(feature = "diagram-state", feature = "layout-shoal"))]
#[test]
fn state_shoal_keeps_composite_transition_layers_and_caption_holes() {
    let body = "stateDiagram-v2\nstate Active {\nA --> B: inside\n}\nOutside --> A: enter\nB --> Exit: leave\nstyle Active fill:#0F172A\n";
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{"schema_version":2,"extends":"monograph","roles":{"canvas":"#EEEEEE","stroke.connector":"#4E5E54"},"form":{"edge_label_bg":"transparent","elevation":"flat"}}"##,
            None,
        )
        .unwrap();
    let draw = render_scene(
        &source("shoal", "classic", body),
        "state",
        compact().with_native_theme(ThemeSelection::compiled(theme)),
    );
    assert!(draw.edge_layers().paths.iter().flatten().any(|layer| {
        draw.edge_layers().clips[layer.clip].is_some() && layer.end_marker.is_some()
    }));
    assert!(items(&draw).any(|item| {
        matches!(item, DrawItem::WindowedPath { window, .. } if !window.cutouts.is_empty())
    }));
}
#[cfg(feature = "diagram-er")]
#[test]
fn er_owns_table_cardinalities_and_transparent_marker_windows() {
    let body = r#"erDiagram
    direction LR
    subgraph Storage [Storage Domain]
        DOCUMENT {
            int identity PK "Primary key"
            string path FK "Location"
        }
        PAGE {
            int number PK
        }
    end
    DOCUMENT ||--o{ PAGE : contains
    PAGE |{..o| REVISION : references
    PAGE ||--o{ PAGE : next
"#;
    let request = compact()
        .with_native_theme(ThemeSelection::preset(BuiltinPreset::Monograph, None))
        .with_background(Color::TRANSPARENT);
    let draw = render_scene(&source(BACKENDS[0], "classic", body), "er", request);
    assert_roles(&draw, &[DrawRole::Cluster, DrawRole::EdgeLabel]);
    for text in [
        "Storage Domain",
        "int",
        "identity",
        "PK",
        "FK",
        "Primary key",
        "references",
        "next",
    ] {
        assert!(has_text(&draw, text), "missing {text:?}");
    }
    assert!(
        draw.markers()
            .iter()
            .filter(|marker| !marker.extra_parts.is_empty())
            .count()
            >= 3
    );
    assert!(items(&draw).any(|item| matches!(item, DrawItem::WindowedPath { window, .. } if !window.circle_cutouts.is_empty())));
    assert!(items(&draw).any(|item| matches!(item, DrawItem::WindowedPath { path, .. } | DrawItem::Path(path) if path.paint.stroke.is_some_and(|stroke| stroke.dash.is_some()))));
}

#[cfg(feature = "diagram-er")]
#[test]
fn er_lr_swimlane_title_uses_group_transform() {
    let body = "erDiagram\ndirection LR\nsubgraph Storage [Storage Domain]\nDOCUMENT\nend\nsubgraph History [History Domain]\nREVISION\nend\nDOCUMENT ||--o{ REVISION : records";
    let draw = render_scene(&source("swimlane", "classic", body), "er", compact());
    assert!(has_text(&draw, "Storage Domain"));
    assert!(draw.groups().iter().any(|group| {
        group.role == DrawRole::Cluster
            && group
                .effects
                .and_then(|effects| effects.transform)
                .is_some_and(|transform| transform.columns[0][1].abs() > 0.99)
    }));
}

#[test]
fn graph_families_compact_theme_css_shares_sentinel_untrusted_and_work_metering() {
    use merman::SvgEnvironment;
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};

    let sentinel_renderer = Renderer::builder()
        .with_site_config(merman::MermaidConfig::from_value(serde_json::json!({
            "themeCSS": merman_model::config::UNBALANCED_CSS_SENTINEL,
        })))
        .build()
        .expect("sentinel site config");
    let authored_renderer = Renderer::builder()
        .with_site_config(merman::MermaidConfig::from_value(serde_json::json!({
            "themeCSS": ".node { fill: #f00; }",
        })))
        .build()
        .expect("authored themeCSS site config");
    let huge_blank_renderer = Renderer::builder()
        .with_site_config(merman::MermaidConfig::from_value(serde_json::json!({
            "themeCSS": " ".repeat(32_768),
        })))
        .build()
        .expect("huge blank themeCSS site config");

    for &(family, body, _) in FAMILIES {
        let diagram = source(BACKENDS[0], "classic", body);
        let untrusted_compact = compact()
            .with_environment(SvgEnvironment::deterministic().with_trusted_theme_css(false));

        let sentinel_svg = sentinel_renderer
            .render_svg_with(&diagram, untrusted_compact.clone(), OperationControl::new())
            .unwrap_or_else(|error| {
                panic!(
                    "{family} Compact must accept UNBALANCED_CSS_SENTINEL even untrusted: {error}"
                )
            });
        assert_eq!(
            sentinel_svg.output_profile(),
            SvgOutputProfile::NativeCompact
        );

        let untrusted_err = authored_renderer
            .render_svg_with(&diagram, untrusted_compact, OperationControl::new())
            .expect_err("Compact must reject untrusted authored themeCSS");
        assert!(
            matches!(
                untrusted_err,
                RenderError::Svg(merman_render::Error::UntrustedThemeCss)
            ),
            "{family} expected UntrustedThemeCss, got {untrusted_err:?}"
        );

        let baseline = Renderer::new()
            .render_svg_with(&diagram, compact(), OperationControl::new())
            .unwrap_or_else(|error| panic!("{family} baseline compact render failed: {error}"));
        let baseline_work = baseline.evidence().layout_work_units();

        let blank_svg = huge_blank_renderer
            .render_svg_with(&diagram, compact(), OperationControl::new())
            .unwrap_or_else(|error| panic!("{family} blank themeCSS render failed: {error}"));
        let expected_charge = 1 + 32_768usize.div_ceil(32);
        assert_eq!(
            blank_svg.evidence().layout_work_units(),
            baseline_work + expected_charge,
            "{family} Compact must charge admit_compact_theme_css exactly once (1 + len.div_ceil(32))"
        );

        let tight_policy = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, baseline_work + 512)
            .unwrap();
        let tight_req = compact()
            .with_environment(SvgEnvironment::deterministic().with_resource_policy(tight_policy));
        let metered_err = huge_blank_renderer
            .render_svg_with(&diagram, tight_req, OperationControl::new())
            .expect_err("32 KiB blank themeCSS must trip MaxLayoutWorkUnits");
        assert!(
            matches!(metered_err, RenderError::ResourceLimitExceeded(_)),
            "{family} expected ResourceLimitExceeded for 32 KiB blank themeCSS, got {metered_err:?}"
        );
    }
}
