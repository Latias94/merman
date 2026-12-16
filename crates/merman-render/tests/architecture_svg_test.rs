#![cfg(feature = "layout-cytoscape")]

type FamilyFixture = (
    merman_model::presentation::PresentationDiagram,
    merman_render::LayoutOptions,
    merman_render::environment::RenderSession,
);

use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::RenderSemanticModel;
use merman_render::environment::{
    HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest, HostTextMeasurer,
    MeasurementProfileId, RenderEnvironment, TextMeasurementOperation, TextMeasurementPhase,
    TextMeasurementPolicy, TextMeasurementProfileIdentity,
};
use merman_render::family;
use merman_render::model::ArchitectureDiagramLayout;
use merman_render::svg::{IconPack, IconRegistry, SvgDebugOptions, SvgRenderOptions};
use merman_render::text::{TextMetrics, TextStyle};
use merman_render::theme::NativeTheme;
use merman_render::{DiagramFamilyId, LayoutOptions};
use merman_theme_contract::v2::ThemeCompiler;
use regex::Regex;
use serde_json::json;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

// Full architecture SVG rendering includes the public family pipeline; keep its platform
// headroom separate from the focused lower-level small-stack traversal tests.
#[cfg(windows)]
const DEEP_ARCHITECTURE_RENDER_STACK_SIZE: usize = 512 * 1024;
#[cfg(not(windows))]
const DEEP_ARCHITECTURE_RENDER_STACK_SIZE: usize = 128 * 1024;

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_architecture_sketch_paints_the_shaft_and_covers_all_caption_rows() {
    let source = r##"---
config:
  layout: shoal
  look: neo
  architecture: {padding: 0}
---
architecture-beta
service api[API]
service worker[Worker]
api:R -[Write Stream<br/>Parquet]-> L:worker
"##;
    let render = |edge_style| {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let theme = ThemeCompiler::new()
            .compile_json(
                json!({"schema_version": 2, "extends": "studio", "roles": {"canvas": "#243648"},
                    "form": {"edge_style": edge_style, "elevation": "flat"}})
                .to_string()
                .as_bytes(),
                None,
            )
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap();
        family::prepare(
            parsed.presentation(),
            &LayoutOptions::headless_svg_defaults(),
            session,
        )
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap()
        .svg()
        .to_owned()
    };

    let straight = render("straight");
    let straight = roxmltree::Document::parse(&straight).unwrap();
    let sketch = render("sketch");
    let sketch = roxmltree::Document::parse(&sketch).unwrap();
    let shaft = |document: &roxmltree::Document<'_>| {
        let path = document
            .descendants()
            .find(|node| node.attribute("data-et") == Some("edge"))
            .unwrap();
        (
            path.attribute("d").unwrap().to_owned(),
            path.attribute("data-points").unwrap().to_owned(),
        )
    };
    let (d, points) = shaft(&sketch);
    let (straight_d, straight_points) = shaft(&straight);
    assert!(d.contains('C'), "sketch must paint cubic strokes: {d}");
    assert_ne!(d, straight_d);
    assert_eq!(points, straight_points);

    let caption = sketch
        .descendants()
        .find(|node| node.attribute("data-et") == Some("edge-label"))
        .unwrap();
    let backplate = caption
        .descendants()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    assert_eq!(backplate.attribute("fill"), Some("#243648"));
    let size = |name| backplate.attribute(name).unwrap().parse::<f64>().unwrap();
    assert!(size("width") > 40.0 && size("height") > 24.0);
    assert_eq!(
        caption
            .descendants()
            .filter(|node| node.attribute("class") == Some("text-outer-tspan row"))
            .count(),
        2
    );

    let root = sketch.root_element();
    let view: svgtypes::ViewBox = root.attribute("viewBox").unwrap().parse().unwrap();
    let view =
        kurbo::Rect::new(view.x, view.y, view.x + view.w, view.y + view.h).inflate(1e-6, 1e-6);
    let origin: svgtypes::Transform = caption.attribute("transform").unwrap().parse().unwrap();
    let (x, y) = (origin.e + size("x"), origin.f + size("y"));
    let plate = kurbo::Rect::new(x, y, x + size("width"), y + size("height"));
    assert_eq!(view.union(plate), view, "{view:?} clips {plate:?}");
    let shaft_ink = kurbo::BezPath::from_svg(&d)
        .unwrap()
        .control_box()
        .inflate(0.75, 0.75);
    assert_eq!(view.union(shaft_ink), view, "{view:?} clips {shaft_ink:?}");

    let scope = root.attribute("id").unwrap();
    for suffix in ["drop-shadow", "drop-shadow-small"] {
        let id = format!("{scope}-{suffix}");
        assert_eq!(
            root.descendants()
                .filter(
                    |node| node.has_tag_name("filter") && node.attribute("id") == Some(id.as_str())
                )
                .count(),
            1,
            "missing {id}"
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_architecture_fan_reserves_room_for_the_straight_spoke_caption() {
    use kurbo::{BezPath, ParamCurveNearest, Point};
    use merman_render::LayoutAdaptation;
    use merman_theme_contract::v2::BuiltinPreset;

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S92_arch_5to1_junction_and_fitwidth_420.mmd"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Blueprint, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let prepared = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(420.0, 600.0),
        session,
    )
    .unwrap();
    let layout: ArchitectureDiagramLayout = serde_json::from_value(
        prepared.layout_geometry_json().unwrap()["layout"]["ArchitectureDiagram"].clone(),
    )
    .unwrap();
    let spine_y = ["s1", "s2", "s3", "s4", "s5"].map(|id| {
        let service = layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing S92 service {id}"));
        service.y + service.height / 2.0
    });
    assert!(
        spine_y.windows(2).all(|pair| pair[0] < pair[1]),
        "S92 B -- T chain s1 through s5 must advance vertically: {spine_y:?}"
    );

    let svg = prepared
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let doc = roxmltree::Document::parse(svg.svg()).unwrap();
    let find = |kind| {
        doc.descendants()
            .find(|n| {
                n.attribute("data-id") == Some("edge-6") && n.attribute("data-et") == Some(kind)
            })
            .unwrap()
    };
    let shaft = BezPath::from_svg(find("edge").attribute("d").unwrap()).unwrap();
    let caption = find("edge-label");
    assert!(
        caption
            .descendants()
            .any(|n| n.is_text() && n.text() == Some("c3"))
    );
    let transform: svgtypes::Transform = caption.attribute("transform").unwrap().parse().unwrap();
    let center = Point::new(transform.e, transform.f);
    assert!(
        shaft
            .segments()
            .any(|segment| segment.nearest(center, 0.01).distance_sq <= 28.0_f64.powi(2))
    );
}

#[test]
fn native_theme_v2_architecture_layers_service_cards_and_owns_edge_color() {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  themeVariables:\n    archEdgeColor: '#123456'\n---\narchitecture-beta\ngroup backend(cloud)[Backend]\nservice api(server)[API] in backend\nservice db[Database] in backend\napi:R --> L:db\n",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,"extends":"studio",
                "roles":{"surface.node":"#DDEEFF","surface.container":"#E0E8F0",
                         "stroke.border":"#405060","stroke.connector":"#244466",
                         "text.title":"#243648"},
                "typography":{"sans":["Architecture Text","sans-serif"],"base_size_px":20},
                "form":{"radius":7,"container_radius":11,"connector_width":3,
                        "edge_style":"orthogonal","marker_style":"open","elevation":"soft"}
            }"##,
            None,
        )
        .unwrap();
    let prepared = family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap(),
    )
    .unwrap();
    let rendered = prepared
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    let nodes: Vec<_> = document.descendants().collect();
    let position = |class| {
        nodes
            .iter()
            .position(|node| node.attribute("class") == Some(class))
            .unwrap()
    };
    let group = position("architecture-group-surfaces");
    let depth = nodes
        .iter()
        .position(|node| node.attribute("data-merman-theme-depth") == Some("node"))
        .unwrap();
    let edges = position("architecture-edges");
    let card = position("architecture-native-service-card");
    assert!(group < depth && depth < edges && edges < card);
    assert!(nodes[group].children().any(|node| {
        node.attribute("rx") == Some("11")
            && node
                .attribute("style")
                .is_some_and(|style| style.contains("fill:#E0E8F0"))
    }));
    assert_eq!(nodes[card].attribute("rx"), Some("7"));
    assert_eq!(nodes[card].attribute("fill"), Some("#DDEEFF"));
    let edge = nodes[position("edge")];
    assert_eq!(edge.attribute("d").unwrap().matches('L').count(), 3);
    let marker = nodes
        .iter()
        .find(|node| node.has_tag_name("marker"))
        .unwrap();
    let marker_id = marker.attribute("id").unwrap();
    let marker_url = format!("url(#{marker_id})");
    let carrier = nodes
        .iter()
        .find(|node| node.attribute("marker-end") == Some(marker_url.as_str()))
        .unwrap();
    let glyph = marker.first_element_child().unwrap();
    assert_eq!(marker.attribute("overflow"), Some("visible"));
    assert_eq!(glyph.attribute("stroke-linecap"), Some("round"));
    assert_eq!(glyph.attribute("stroke-linejoin"), Some("round"));
    let physical_width = glyph
        .attribute("stroke-width")
        .unwrap()
        .parse::<f64>()
        .unwrap()
        * marker
            .attribute("markerWidth")
            .unwrap()
            .parse::<f64>()
            .unwrap()
        / 10.0;
    assert!((physical_width - 3.0).abs() < 1e-9);
    let end = |node: roxmltree::Node<'_, '_>| {
        kurbo::BezPath::from_svg(node.attribute("d").unwrap())
            .unwrap()
            .current_position()
            .unwrap()
    };
    assert!(end(edge).distance(end(*carrier)) < 1e-6);
    let css = nodes
        .iter()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(css.contains("font-family:\"Architecture Text\", sans-serif;font-size:20px;"));
    assert!(css.contains(".edge{stroke-width:3px;stroke:#244466;"));
}

#[test]
fn native_cytoscape_architecture_view_box_contains_depth_and_title_at_zero_padding() {
    use kurbo::{Rect, Vec2};

    let source = "---\ntitle: Incoming traffic\nconfig:\n  layout: cose-bilkent\n  architecture: {padding: 0}\n---\n\
                  architecture-beta\nservice router\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"studio","form":{"elevation":"soft"}}"#,
            None,
        )
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let rendered = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .unwrap()
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    let root = document.root_element();
    let view: svgtypes::ViewBox = root.attribute("viewBox").unwrap().parse().unwrap();
    let viewport = Rect::new(view.x, view.y, view.x + view.w, view.y + view.h).inflate(1e-6, 1e-6);
    let title = root
        .children()
        .find(|node| node.has_tag_name("text"))
        .unwrap();
    assert_eq!(title.text(), Some("Incoming traffic"));
    let title_y = title.attribute("y").unwrap().parse::<f64>().unwrap();
    assert!(viewport.y0 < title_y);

    let mut regions = 0;
    for depth in root
        .descendants()
        .filter(|node| node.attribute("data-merman-theme-depth") == Some("node"))
    {
        let Some(filter) = depth.descendants().find(|node| node.has_tag_name("filter")) else {
            continue;
        };
        let origin: svgtypes::Transform = depth.attribute("transform").unwrap().parse().unwrap();
        let length = |name| filter.attribute(name).unwrap().parse::<f64>().unwrap();
        let (x, y) = (length("x"), length("y"));
        let region = Rect::new(x, y, x + length("width"), y + length("height"))
            + Vec2::new(origin.e, origin.f);
        assert!(title_y < region.y0);
        assert_eq!(
            viewport.union(region),
            viewport,
            "{viewport:?} clips {region:?}"
        );
        regions += 1;
    }
    assert!(regions > 0, "soft elevation must emit a bounded filter");
}

#[derive(Default)]
struct CountingArchitectureHost {
    calls: AtomicUsize,
    operations: Mutex<Vec<TextMeasurementOperation>>,
    styles: Mutex<Vec<TextStyle>>,
    reject_generic_svg_measurement: std::sync::atomic::AtomicBool,
}

impl HostTextMeasurer for CountingArchitectureHost {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.operations
            .lock()
            .expect("Architecture host operations lock")
            .push(request.operation);
        self.styles
            .lock()
            .expect("Architecture host styles lock")
            .push(request.style.clone());
        let width = request.text.chars().count() as f64 * request.style.font_size.max(1.0);
        Ok(Some(match request.operation {
            TextMeasurementOperation::Measure | TextMeasurementOperation::Wrapped => {
                assert!(
                    !self.reject_generic_svg_measurement.load(Ordering::Relaxed),
                    "Architecture SVG must select a source-backed text primitive instead of generic measurement"
                );
                HostTextMeasurement::Metrics(TextMetrics {
                    width,
                    height: request.style.font_size.max(1.0),
                    line_count: 1,
                })
            }
            TextMeasurementOperation::ComputedLength => HostTextMeasurement::Length(width * 0.75),
            TextMeasurementOperation::TspanBBoxWidth => HostTextMeasurement::Length(width + 11.0),
            TextMeasurementOperation::BBoxX => HostTextMeasurement::HorizontalExtents {
                left: width / 2.0,
                right: width / 2.0,
            },
            TextMeasurementOperation::TspanBBoxHeight => HostTextMeasurement::Length(23.0),
            TextMeasurementOperation::CreateTextMiddleBBoxYOffset => {
                HostTextMeasurement::Length(7.0)
            }
            _ => return Ok(None),
        }))
    }
}

fn counting_architecture_environment(host: Arc<CountingArchitectureHost>) -> RenderEnvironment {
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.architecture-host").expect("valid profile id"),
        "1",
    )
    .expect("valid profile identity");
    RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(identity, host, TextMeasurementPhase::ALL),
    )
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn render_architecture_fixture_with_options(
    fixture_name: &str,
    options: &SvgRenderOptions,
) -> String {
    let path = workspace_root()
        .join("fixtures")
        .join("architecture")
        .join(fixture_name);
    let text = std::fs::read_to_string(&path).expect("read fixture");

    render_architecture_text_with_options(&text, options)
}

fn render_architecture_text_with_options(text: &str, options: &SvgRenderOptions) -> String {
    let engine = MermaidEngine::new();
    render_architecture_text_with_engine_and_options(&engine, text, options)
}

fn render_architecture_text_with_engine_and_options(
    engine: &MermaidEngine,
    text: &str,
    options: &SvgRenderOptions,
) -> String {
    let (fixture_parsed_1, fixture_layout_1, fixture_session_1) =
        prepare_architecture_text_with_engine(engine, text);
    family::prepare(&fixture_parsed_1, &fixture_layout_1, fixture_session_1)
        .expect("prepare family fixture")
        .render_svg(options, &SvgDebugOptions::default())
        .expect("render SVG")
        .svg()
        .to_owned()
}

fn prepare_architecture_text_with_engine(engine: &MermaidEngine, text: &str) -> FamilyFixture {
    let parsed = engine
        .parse_diagram_for_render_model_sync(text, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let layout_options = LayoutOptions::headless_svg_defaults();
    let session = RenderEnvironment::deterministic()
        .begin_session()
        .expect("begin render session");
    (parsed, layout_options.clone(), session)
}

fn prepare_architecture_with_environment(
    source: &str,
    engine: MermaidEngine,
    environment: RenderEnvironment,
) -> FamilyFixture {
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse Architecture")
        .expect("detect Architecture")
        .into_presentation();
    let session = environment
        .begin_session()
        .expect("begin Architecture session");
    (parsed, LayoutOptions::headless_svg_defaults(), session)
}

fn render_architecture_fixture(fixture_name: &str) -> String {
    render_architecture_fixture_with_options(
        fixture_name,
        &SvgRenderOptions {
            diagram_id: Some("architecture-crosslinks".to_string()),
            ..Default::default()
        },
    )
}

#[test]
fn architecture_mixed_node_declarations_preserve_svg_order_and_accessibility() {
    let source = r#"architecture-beta
accTitle: Mixed nodes
accDescr: Services and junctions in nested groups
group outer(cloud)[Outer]
junction j2 in outer
service beta(server)[Beta] in outer
group inner(cloud)[Inner] in outer
junction j1 in inner
service alpha(database)[Alpha] in inner
alpha:R -[first]-> L:j1
beta:R -[second]-> L:j2
"#;
    let svg = render_architecture_text_with_options(
        source,
        &SvgRenderOptions {
            diagram_id: Some("architecture-mixed".to_owned()),
            ..Default::default()
        },
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Architecture SVG");
    let root = document.root_element();
    let group = |class| {
        root.children()
            .find(|node| node.attribute("class") == Some(class))
            .expect("Architecture DOM group")
    };
    let services = group("architecture-services");
    let node_ids = services
        .children()
        .filter(roxmltree::Node::is_element)
        .map(|node| {
            node.attribute("id")
                .or_else(|| node.descendants().find_map(|child| child.attribute("id")))
                .expect("service or junction identity")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        node_ids,
        [
            "architecture-mixed-service-beta",
            "architecture-mixed-service-alpha",
            "architecture-mixed-node-j2",
            "architecture-mixed-node-j1",
        ]
    );
    let edge_ids = group("architecture-edges")
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("class") == Some("edge"))
        .filter_map(|node| node.attribute("id"))
        .collect::<Vec<_>>();
    assert_eq!(
        edge_ids,
        [
            "architecture-mixed-L_alpha_j1_0",
            "architecture-mixed-L_beta_j2_0"
        ]
    );
    let layers = root
        .children()
        .filter_map(|node| node.attribute("class"))
        .filter(|class| class.starts_with("architecture-"))
        .collect::<Vec<_>>();
    assert_eq!(
        layers,
        [
            "architecture-edges",
            "architecture-services",
            "architecture-groups"
        ]
    );
    let group_ids = group("architecture-groups")
        .children()
        .filter(|node| node.has_tag_name("rect"))
        .filter_map(|node| node.attribute("id"))
        .collect::<Vec<_>>();
    assert_eq!(
        group_ids,
        [
            "architecture-mixed-group-outer",
            "architecture-mixed-group-inner"
        ]
    );
    assert_eq!(
        root.attribute("aria-labelledby"),
        Some("chart-title-architecture-mixed")
    );
    assert_eq!(
        root.attribute("aria-describedby"),
        Some("chart-desc-architecture-mixed")
    );
    assert!(
        root.children()
            .any(|node| node.has_tag_name("title") && node.text() == Some("Mixed nodes"))
    );
    assert!(root.children().any(|node| node.has_tag_name("desc")
        && node.text() == Some("Services and junctions in nested groups")));
}

#[test]
fn architecture_nested_group_surfaces_keep_connections_services_and_labels_in_front() {
    let source = r#"architecture-beta
group outer(cloud)[Outer]
group inner(database)[Inner] in outer
service api(server)[API] in inner
service worker[Worker] in outer
api:R -[request]-> L:worker
"#;
    for fill in ["#17324D", "#17324D80"] {
        let theme = ThemeCompiler::new().compile_json(
            format!(r##"{{"schema_version":2,"extends":"paper","roles":{{"surface.container":"{fill}"}}}}"##).as_bytes(),
            None,
        ).unwrap();
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap();
        let rendered = family::prepare(
            parsed.presentation(),
            &LayoutOptions::headless_svg_defaults(),
            session,
        )
        .unwrap()
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let root = document.root_element();
        let layers = root
            .children()
            .filter_map(|node| node.attribute("class"))
            .filter(|class| class.starts_with("architecture-"))
            .collect::<Vec<_>>();
        assert_eq!(
            layers,
            [
                "architecture-group-surfaces",
                "architecture-edges",
                "architecture-services",
                "architecture-groups",
            ],
            "{fill}"
        );
        let group = |class| {
            root.children()
                .find(|node| node.attribute("class") == Some(class))
                .unwrap()
        };
        let backgrounds = group("architecture-group-surfaces")
            .children()
            .filter(roxmltree::Node::is_element)
            .collect::<Vec<_>>();
        assert_eq!(backgrounds.len(), 2);
        for (background, id) in backgrounds.iter().zip(["outer", "inner"]) {
            assert!(background.has_tag_name("rect"));
            assert_eq!(
                background.attribute("id"),
                Some(format!("architecture-group-{id}").as_str())
            );
            assert_eq!(
                background.attribute("style"),
                Some(format!("fill:{fill};stroke-dasharray:none;").as_str())
            );
        }
        let foreground = group("architecture-groups");
        assert!(!foreground.children().any(|node| node.has_tag_name("rect")));
        let labels = foreground
            .descendants()
            .filter(roxmltree::Node::is_text)
            .filter_map(|node| node.text())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Outer", "Inner"]);
        assert!(
            foreground
                .descendants()
                .filter(|node| node.has_tag_name("svg"))
                .count()
                >= 2,
            "group icons must stay in the foreground: {fill}"
        );
        let edges = group("architecture-edges");
        assert!(
            edges.descendants().any(|node| {
                node.has_tag_name("path") && node.attribute("class") == Some("edge")
            })
        );
        assert!(
            edges
                .descendants()
                .any(|node| node.is_text() && node.text() == Some("request"))
        );
        let services = group("architecture-services");
        for label in ["API", "Worker"] {
            assert!(
                services
                    .descendants()
                    .any(|node| node.is_text() && node.text() == Some(label))
            );
        }
    }
}

#[test]
fn architecture_public_render_path_uses_the_immutable_icon_registry() {
    let pack = br##"{
        "prefix":"test",
        "icons":{
            "rocket":{
                "body":"<defs><clipPath id=\"clip\"><path id=\"shape\" d=\"M0 0H16V16H0z\"/></clipPath></defs><path data-icon=\"architecture-registry\" clip-path=\"url(#clip)\" d=\"M0 0H16V16H0z\"/><use href=\"#shape\"/>"
            }
        }
    }"##;
    let registry = IconRegistry::from_packs([IconPack::new(pack)]).expect("valid Iconify pack");
    let source = r#"%%{init: {"architecture": {"numIter": 1, "randomize": false}}}%%
architecture-beta
service api(test:rocket)[API]
service worker(test:rocket)[Worker]
"#;
    let engine = MermaidEngine::new();
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse architecture")
        .expect("architecture detected")
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .with_icon_registry(registry)
        .begin_session()
        .expect("begin render session");
    let artifact = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("prepare architecture");
    let svg = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("architecture-registry".to_string()),
                ..Default::default()
            },
            &SvgDebugOptions::default(),
        )
        .expect("render architecture")
        .svg()
        .to_owned();

    assert_eq!(
        svg.matches(r#"data-icon="architecture-registry""#).count(),
        2,
        "{svg}"
    );
    assert!(!svg.contains(r#"id="clip""#), "{svg}");
    assert!(!svg.contains(r#"id="shape""#), "{svg}");
    assert!(!svg.contains("url(#clip)"), "{svg}");
    assert!(!svg.contains(r##"href="#shape""##), "{svg}");

    let scoped_ids = Regex::new(r#"id="(IconifyId[^"]+)""#)
        .unwrap()
        .captures_iter(&svg)
        .map(|capture| capture[1].to_string())
        .collect::<Vec<_>>();
    assert!(scoped_ids.len() >= 4, "{svg}");
    assert_eq!(
        scoped_ids.iter().collect::<HashSet<_>>().len(),
        scoped_ids.len(),
        "each Architecture node must receive an independent icon ID scope: {svg}"
    );
}

fn deep_group_chain_diagram(depth: usize) -> String {
    let mut lines = vec![
        r#"%%{init: {"architecture": {"numIter": 1, "randomize": false}}}%%"#.to_string(),
        "architecture-beta".to_string(),
    ];
    for i in 0..depth {
        let parent = if i > 0 {
            format!(" in g{}", i - 1)
        } else {
            Default::default()
        };
        lines.push(format!("  group g{i}(cloud)[G{i}]{parent}"));
    }
    lines.push(format!("  service leaf(server)[Leaf] in g{}", depth - 1));
    lines.join("\n")
}

fn deep_icon_text_diagram(depth: usize) -> String {
    let mut icon_text = String::new();
    for _ in 0..depth {
        icon_text.push_str("<span>");
    }
    icon_text.push_str("Icon");
    for _ in 0..depth {
        icon_text.push_str("</span>");
    }

    format!("architecture-beta\n  service worker \"{icon_text}\" [Worker]\n")
}

fn arrow_transform_after_edge(svg: &str, edge_id: &str) -> String {
    let pattern = format!(r#"id="{}"[^>]*/><polygon([^>]*)>"#, regex::escape(edge_id));
    let re = Regex::new(&pattern).expect("valid regex");
    let attrs = re
        .captures(svg)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str())
        .unwrap_or_else(|| panic!("missing arrow polygon after edge {edge_id}"));
    assert!(
        attrs.contains(r#"class="arrow""#),
        "expected polygon after edge {edge_id} to be an arrow, got {attrs}"
    );

    let transform_re = Regex::new(r#"\btransform="([^"]+)""#).expect("valid regex");
    transform_re
        .captures(attrs)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|| panic!("missing arrow transform after edge {edge_id}"))
}

fn service_translate(svg: &str, service_id: &str) -> (f64, f64) {
    let pattern = format!(
        r#"id="{}"[^>]*\btransform="translate\(([^,\s]+)[,\s]+([^)]+)\)""#,
        regex::escape(service_id)
    );
    let re = Regex::new(&pattern).expect("valid regex");
    let caps = re
        .captures(svg)
        .unwrap_or_else(|| panic!("missing service transform for {service_id}"));
    let x = caps
        .get(1)
        .and_then(|m| m.as_str().parse::<f64>().ok())
        .unwrap_or_else(|| panic!("invalid service x transform for {service_id}"));
    let y = caps
        .get(2)
        .and_then(|m| m.as_str().parse::<f64>().ok())
        .unwrap_or_else(|| panic!("invalid service y transform for {service_id}"));
    (x, y)
}

fn group_rect(svg: &str, group_id: &str) -> (f64, f64, f64, f64) {
    let pattern = format!(
        r#"id="{}"[^>]*\bx="([^"]+)"[^>]*\by="([^"]+)"[^>]*\bwidth="([^"]+)"[^>]*\bheight="([^"]+)""#,
        regex::escape(group_id)
    );
    let re = Regex::new(&pattern).expect("valid regex");
    let caps = re
        .captures(svg)
        .unwrap_or_else(|| panic!("missing group rect for {group_id}"));
    let parse = |idx: usize, label: &str| {
        caps.get(idx)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or_else(|| panic!("invalid {label} for {group_id}"))
    };
    (
        parse(1, "x"),
        parse(2, "y"),
        parse(3, "width"),
        parse(4, "height"),
    )
}

fn svg_max_width(svg: &str) -> f64 {
    let re = Regex::new(r#"style="max-width:\s*([^;]+)px;"#).expect("valid regex");
    re.captures(svg)
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<f64>().ok())
        .unwrap_or_else(|| panic!("missing max-width in root svg style"))
}

fn icon_text_line_clamp(svg: &str, service_id: &str) -> i64 {
    let pattern = format!(
        r#"id="{}"[\s\S]*?-webkit-line-clamp:\s*([0-9]+);"#,
        regex::escape(service_id)
    );
    let re = Regex::new(&pattern).expect("valid regex");
    re.captures(svg)
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or_else(|| panic!("missing iconText line clamp for {service_id}"))
}

fn architecture_stylesheet(svg: &str) -> String {
    let document = roxmltree::Document::parse(svg).expect("valid Architecture SVG");
    document
        .descendants()
        .filter(|node| node.has_tag_name("style"))
        .filter_map(|node| node.text())
        .collect()
}

fn assert_close(actual: f64, expected: f64, message: &str) {
    let delta = (actual - expected).abs();
    assert!(
        delta <= 1e-6,
        "{message}: expected {expected}, got {actual}, delta {delta}"
    );
}

#[test]
fn architecture_svg_handles_deep_group_chain() {
    const DEPTH: usize = 64;
    let engine = MermaidEngine::new();
    for depth in [1, DEPTH] {
        let source = deep_group_chain_diagram(depth);
        let (fixture_parsed_2, fixture_layout_2, fixture_session_2) =
            prepare_architecture_text_with_engine(&engine, &source);
        let options = SvgRenderOptions {
            diagram_id: Some("architecture-deep-groups".to_string()),
            ..Default::default()
        };
        let artifact = family::prepare(&fixture_parsed_2, &fixture_layout_2, fixture_session_2)
            .expect("prepare family fixture");
        let svg = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("architecture-deep-group-svg".to_string())
                .stack_size(DEEP_ARCHITECTURE_RENDER_STACK_SIZE)
                .spawn_scoped(scope, move || {
                    artifact
                        .render_svg(&options, &SvgDebugOptions::default())
                        .expect("render SVG")
                        .svg()
                        .to_owned()
                })
                .expect("spawn architecture deep group SVG test")
                .join()
                .expect("architecture deep group SVG should finish without stack overflow")
        });

        assert!(
            svg.contains(r#"id="architecture-deep-groups-service-leaf""#),
            "expected deepest service to render"
        );
        assert!(
            svg.contains(&format!(
                r#"id="architecture-deep-groups-group-g{}""#,
                depth - 1
            )),
            "expected deepest group to render"
        );
    }
}

#[test]
fn architecture_svg_handles_deep_icon_text_xhtml_fragment() {
    const DEPTH: usize = 1_200;
    for depth in [1, DEPTH] {
        let source = deep_icon_text_diagram(depth);
        let engine = MermaidEngine::new();
        let handle = std::thread::Builder::new()
            .name("architecture-deep-icon-text-svg".to_string())
            .stack_size(DEEP_ARCHITECTURE_RENDER_STACK_SIZE)
            .spawn(move || {
                render_architecture_text_with_engine_and_options(
                    &engine,
                    &source,
                    &SvgRenderOptions {
                        diagram_id: Some("architecture-deep-icon-text".to_string()),
                        ..Default::default()
                    },
                )
            })
            .expect("spawn architecture deep iconText SVG test");
        let svg = handle
            .join()
            .expect("architecture deep iconText SVG should finish without stack overflow");

        assert!(
            svg.contains(r#"id="architecture-deep-icon-text-service-worker""#),
            "expected iconText service to render"
        );
        assert!(
            svg.contains("Icon"),
            "expected deepest iconText label to render"
        );
    }
}

#[test]
fn architecture_service_icon_text_uses_upstream_string_truthiness() {
    let mut no_icon_body = None;
    for (declaration, icon_text, has_icon_text) in [
        ("service api [API]", None, false),
        (r#"service api "" [API]"#, Some(""), false),
        (r#"service api " " [API]"#, Some(" "), true),
        (r#"service api "X" [API]"#, Some("X"), true),
    ] {
        let source = format!("architecture-beta\n{declaration}\n");
        let (parsed, options, session) =
            prepare_architecture_text_with_engine(&MermaidEngine::new(), &source);
        let RenderSemanticModel::Architecture(model) = parsed.model() else {
            panic!("expected Architecture render model");
        };
        assert_eq!(model.nodes.len(), 1);
        assert_eq!(model.nodes[0].icon_text.as_deref(), icon_text);

        let rendered = family::prepare(&parsed, &options, session)
            .expect("prepare Architecture icon-text fixture")
            .render_svg(
                &SvgRenderOptions {
                    diagram_id: Some("architecture-icon-truthiness".to_owned()),
                    ..Default::default()
                },
                &SvgDebugOptions::default(),
            )
            .expect("render Architecture icon-text fixture");
        let svg = rendered.svg();
        let document = roxmltree::Document::parse(svg).expect("valid Architecture SVG");
        let service = document
            .descendants()
            .find(|node| node.attribute("id") == Some("architecture-icon-truthiness-service-api"))
            .expect("service element");
        let body = service
            .children()
            .rev()
            .find(|node| node.has_tag_name("g"))
            .expect("service body");
        let background = body
            .descendants()
            .find(|node| node.has_tag_name("path") && node.attribute("class") == Some("node-bkg"));
        assert_eq!(background.is_some(), !has_icon_text, "{declaration}");
        assert_eq!(
            body.descendants()
                .filter(|node| node.has_tag_name("foreignObject"))
                .count(),
            usize::from(has_icon_text),
            "{declaration}"
        );
        assert_eq!(
            body.descendants()
                .filter(|node| {
                    node.has_tag_name("rect")
                        && node
                            .attribute("style")
                            .is_some_and(|style| style.contains("fill: #087ebf;"))
                })
                .count(),
            usize::from(has_icon_text),
            "{declaration}"
        );
        if let Some(background) = background {
            assert_eq!(
                background.attribute("id"),
                Some("architecture-icon-truthiness-node-api")
            );
            assert!(background.attribute("style").is_none());
            let body_svg = &svg[body.range()];
            if let Some(expected) = no_icon_body.as_deref() {
                assert_eq!(
                    body_svg, expected,
                    "empty and absent icon bodies must match"
                );
            } else {
                no_icon_body = Some(body_svg.to_owned());
            }
        }
    }
}

#[test]
fn architecture_svg_honors_mermaid_11_15_style_theme_variables() {
    let engine = MermaidEngine::new().with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
        "secure": ["secure", "securityLevel", "startOnLoad", "maxTextSize", "suppressErrorRendering", "maxEdges"]
    })));
    let text = r##"%%{init: {"themeVariables": {"lineColor": "#445566", "primaryBorderColor": "#778899", "archEdgeColor": "#010203", "archEdgeArrowColor": "#040506", "archEdgeWidth": 7, "archGroupBorderColor": "#070809", "archGroupBorderWidth": "6px"}}}%%
architecture-beta
  group core(cloud)[Core]
  service api(server)[API] in core
  service db(database)[DB] in core
  api:R --> L:db
"##;

    let svg = render_architecture_text_with_engine_and_options(
        &engine,
        text,
        &SvgRenderOptions {
            diagram_id: Some("architecture-theme".to_string()),
            ..Default::default()
        },
    );

    assert!(svg.contains(r#"#architecture-theme .edge{stroke-width:7;stroke:#010203;fill:none;}"#));
    assert!(svg.contains(r#"#architecture-theme .arrow{fill:#040506;}"#));
    assert!(svg.contains(
        r#"#architecture-theme .node-bkg{fill:none;stroke:#070809;stroke-width:6px;stroke-dasharray:8;}"#
    ));
    assert!(
        !svg.contains(r#"#architecture-theme .edge{stroke-width:3;stroke:#445566;fill:none;}"#)
    );
    assert!(!svg.contains(r#"#architecture-theme .arrow{fill:#445566;}"#));
    assert!(!svg.contains(
        r#"#architecture-theme .node-bkg{fill:none;stroke:#778899;stroke-width:2px;stroke-dasharray:8;}"#
    ));
}

#[test]
fn architecture_fcose_self_loops_keep_every_segment_outside_the_service() {
    for (edges, source_side, target_side) in [
        ("a:T --> T:a", 'T', 'T'),
        ("a:T --> R:a", 'T', 'R'),
        ("a:L --> R:a", 'L', 'R'),
    ] {
        let svg = render_architecture_text_with_options(
            &format!("architecture-beta\nservice a(server)\n{edges}\n"),
            &SvgRenderOptions {
                diagram_id: Some("fcose-loop".into()),
                ..Default::default()
            },
        );
        let (left, top) = service_translate(&svg, "fcose-loop-service-a");
        let (right, bottom) = (left + 80.0, top + 80.0);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let path = doc
            .descendants()
            .find(|node| node.attribute("id") == Some("fcose-loop-L_a_a_0"))
            .unwrap();
        let points: Vec<_> = svgtypes::PathParser::from(path.attribute("d").unwrap())
            .map(|segment| match segment.unwrap() {
                svgtypes::PathSegment::MoveTo { x, y, .. }
                | svgtypes::PathSegment::LineTo { x, y, .. } => (x, y),
                other => panic!("unexpected self-loop path segment: {other:?}"),
            })
            .collect();
        let on_side = |(x, y), side| match side {
            'T' => y == top && (left..right).contains(&x),
            'L' => x == left && (top..bottom).contains(&y),
            'R' => x == right && (top..bottom).contains(&y),
            _ => unreachable!(),
        };
        assert!(on_side(points[0], source_side), "{edges}: {points:?}");
        assert!(
            on_side(*points.last().unwrap(), target_side),
            "{edges}: {points:?}"
        );
        assert_ne!(points.first(), points.last(), "{edges}: {points:?}");
        let view_box: svgtypes::ViewBox = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .parse()
            .unwrap();
        for &(x, y) in &points {
            assert!((view_box.x..=view_box.x + view_box.w).contains(&x));
            assert!((view_box.y..=view_box.y + view_box.h).contains(&y));
        }
        for segment in points.windows(2) {
            let [(ax, ay), (bx, by)] = [segment[0], segment[1]];
            assert!((ax == bx) ^ (ay == by), "{edges}: {segment:?}");
            assert!(
                ax.max(bx) <= left
                    || ax.min(bx) >= right
                    || ay.max(by) <= top
                    || ay.min(by) >= bottom,
                "{edges}: {segment:?} enters the icon"
            );
        }
    }
}

#[test]
fn architecture_fcose_junction_self_loop_uses_the_same_center_as_other_edges() {
    let svg = render_architecture_text_with_options(
        "architecture-beta\nservice a(server)\njunction j\na:R --> L:j\nj:T --> R:j\n",
        &SvgRenderOptions {
            diagram_id: Some("junction-loop".into()),
            ..Default::default()
        },
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let edge_points = |id| {
        let path = document
            .descendants()
            .find(|node| node.attribute("id") == Some(id))
            .unwrap();
        svgtypes::PathParser::from(path.attribute("d").unwrap())
            .map(|segment| match segment.unwrap() {
                svgtypes::PathSegment::MoveTo { x, y, .. }
                | svgtypes::PathSegment::LineTo { x, y, .. } => (x, y),
                other => panic!("unexpected path segment: {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let incoming = edge_points("junction-loop-L_a_j_0");
    let loop_points = edge_points("junction-loop-L_j_j_0");
    assert_eq!(loop_points.first(), incoming.last());
    assert_eq!(loop_points.last(), incoming.last());
    assert!(loop_points[1].1 < loop_points[0].1);
    assert!(loop_points[loop_points.len() - 2].0 > loop_points[0].0);
}

#[test]
fn architecture_fcose_parallel_self_loops_use_distinct_tracks_and_caption_anchors() {
    let svg = render_architecture_text_with_options(
        "architecture-beta\nservice a(server)\na:T -[once]-> T:a\na:T -[again]-> T:a\n",
        &SvgRenderOptions {
            diagram_id: Some("parallel-loop".into()),
            ..Default::default()
        },
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let [(first_path, first_label), (second_path, second_label)] =
        ["parallel-loop-L_a_a_0", "parallel-loop-L_a_a_1"].map(|id| {
            let path = document
                .descendants()
                .find(|node| node.attribute("id") == Some(id))
                .unwrap();
            let label: svgtypes::Transform = path
                .parent()
                .unwrap()
                .children()
                .find(|node| node.attribute("text-anchor") == Some("middle"))
                .unwrap()
                .attribute("transform")
                .unwrap()
                .parse()
                .unwrap();
            (path.attribute("d").unwrap(), label)
        });
    assert_ne!(first_path, second_path);
    assert!(first_label.f - second_label.f >= 16.0);
}

#[test]
fn architecture_fcose_empty_sibling_groups_have_independent_minimum_frames() {
    for tail in ["", "service live(server) in outer\n"] {
        let svg = render_architecture_text_with_options(
            &format!(
                "%%{{init: {{\"architecture\": {{\"numIter\": 1, \"padding\": 0}}}}}}%%\n\
                 architecture-beta\n\
                 group alpha\n\
                 group beta\n\
                 group outer\n\
                 group inner1 in outer\n\
                 group inner2 in outer\n{tail}"
            ),
            &SvgRenderOptions {
                diagram_id: Some("fcose-empty".into()),
                ..Default::default()
            },
        );
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let view_box: svgtypes::ViewBox = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .parse()
            .unwrap();
        let bounds = |id| {
            let (x, y, width, height) = group_rect(&svg, &format!("fcose-empty-group-{id}"));
            assert!(width >= 80.0 && height >= 80.0);
            assert!(view_box.x <= x && view_box.y <= y);
            assert!(x + width <= view_box.x + view_box.w && y + height <= view_box.y + view_box.h);
            (x, y, x + width, y + height)
        };
        let separate = |first: (f64, f64, f64, f64), second: (f64, f64, f64, f64)| {
            first.2 < second.0 || second.2 < first.0 || first.3 < second.1 || second.3 < first.1
        };
        let (alpha, beta, outer) = (bounds("alpha"), bounds("beta"), bounds("outer"));
        assert!(separate(alpha, beta), "alpha={alpha:?}, beta={beta:?}");
        assert!(
            separate(alpha, outer) && separate(beta, outer),
            "alpha={alpha:?}, beta={beta:?}, outer={outer:?}"
        );
        let (inner1, inner2) = (bounds("inner1"), bounds("inner2"));
        assert!(
            separate(inner1, inner2),
            "inner1={inner1:?}, inner2={inner2:?}"
        );
        for (left, top, right, bottom) in [inner1, inner2] {
            assert!(outer.0 <= left && outer.1 <= top && right <= outer.2 && bottom <= outer.3);
        }
    }
}

#[test]
fn architecture_native_fcose_empty_group_keeps_clear_of_root_service() {
    let source = "---\nconfig:\n  layout: cose-bilkent\n  architecture: {padding: 0}\n---\n\
                  architecture-beta\ngroup empty\nservice live(server)\n";
    let (parsed, options, _) = prepare_architecture_text_with_engine(&MermaidEngine::new(), source);
    let theme = ThemeCompiler::new()
        .compile_preset(merman_render::theme::BuiltinPreset::Studio, None)
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let rendered = family::prepare(&parsed, &options, session)
        .unwrap()
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("root-service".into()),
                ..Default::default()
            },
            &Default::default(),
        )
        .unwrap();
    let svg = rendered.svg();
    let (x, y, width, height) = group_rect(svg, "root-service-group-empty");
    let (left, top) = service_translate(svg, "root-service-service-live");
    let group = kurbo::Rect::from_origin_size((x, y), (width, height));
    let service = kurbo::Rect::from_origin_size((left, top), (80.0, 80.0));
    assert!(
        group.intersect(service).is_zero_area(),
        "{group:?} overlaps {service:?}"
    );
}

#[test]
fn architecture_edge_ids_count_occurrences_per_ordered_pair() {
    let svg = render_architecture_text_with_options(
        "architecture-beta\nservice a(server)\nservice b(server)\n\
         a:R --> L:b\nb:L --> R:a\na:R --> L:b\n",
        &SvgRenderOptions {
            diagram_id: Some("edge-occurrences".into()),
            ..Default::default()
        },
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let ids: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("class") == Some("edge"))
        .map(|node| node.attribute("id").unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "edge-occurrences-L_a_b_0",
            "edge-occurrences-L_b_a_0",
            "edge-occurrences-L_a_b_1"
        ]
    );
}

#[test]
fn architecture_edge_ids_count_occurrences_across_ambiguous_serialized_pairs() {
    let svg = render_architecture_text_with_options(
        "architecture-beta\nservice a_b(server)\nservice c(server)\nservice a(server)\n\
         service b_c(server)\na_b:R --> L:c\na:R --> L:b_c\na_b:R --> L:c\n",
        &SvgRenderOptions {
            diagram_id: Some("architecture".into()),
            ..Default::default()
        },
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let ids: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("class") == Some("edge"))
        .map(|node| node.attribute("id").unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "architecture-L_a_b_c_0",
            "architecture-L_a_b_c_1",
            "architecture-L_a_b_c_2"
        ]
    );
}

#[test]
fn architecture_diagonal_arrows_follow_the_actual_edge_segment() {
    let svg = render_architecture_fixture(
        "stress_architecture_batch5_services_outside_groups_crosslinks_078.mmd",
    );

    let diagonal = arrow_transform_after_edge(&svg, "architecture-crosslinks-L_fe_east_api_0");
    assert!(
        diagonal.contains("rotate("),
        "expected diagonal Architecture edge arrow to rotate with the edge segment, got {diagonal}"
    );

    let vertical = arrow_transform_after_edge(&svg, "architecture-crosslinks-L_fe_west_api_0");
    assert!(
        !vertical.contains("rotate("),
        "axis-aligned Architecture arrows should keep the Mermaid-compatible translate-only DOM, got {vertical}"
    );
}

#[test]
fn architecture_group_alignment_follows_source_endpoint_traversal_order() {
    let svg = render_architecture_fixture_with_options(
        "stress_architecture_deep_nesting_013.mmd",
        &SvgRenderOptions {
            diagram_id: Some("architecture-deep".to_string()),
            ..Default::default()
        },
    );

    let lb = service_translate(&svg, "architecture-deep-service-lb");
    let api = service_translate(&svg, "architecture-deep-service-api");
    let cache = service_translate(&svg, "architecture-deep-service-cache");
    let ext = service_translate(&svg, "architecture-deep-service-ext");

    assert_close(
        lb.1,
        api.1,
        "lb/api should share Mermaid's horizontal alignment",
    );
    assert_close(
        lb.0,
        ext.0,
        "lb/ext should share Mermaid's vertical alignment",
    );
    assert_close(
        api.0,
        cache.0,
        "api/cache should share the final core/data vertical alignment",
    );
}

#[test]
fn architecture_group_rect_uses_configured_padding_for_small_icons() {
    let svg = render_architecture_fixture_with_options(
        "stress_architecture_batch6_init_fontsize_icon_size_wrap_093.mmd",
        &SvgRenderOptions {
            diagram_id: Some("architecture-padding".to_string()),
            ..Default::default()
        },
    );

    let left = group_rect(&svg, "architecture-padding-group-left");
    assert!(
        left.2.is_finite() && left.2 > 40.0,
        "custom architecture.padding should produce a finite compound width above the icon floor, got width {}",
        left.2
    );
}

#[test]
fn architecture_vertical_edge_label_bounds_use_create_text_y_offsets() {
    let svg = render_architecture_fixture_with_options(
        "stress_architecture_batch4_init_small_icons_061.mmd",
        &SvgRenderOptions {
            diagram_id: Some("architecture-small-icons".to_string()),
            ..Default::default()
        },
    );

    let group = group_rect(&svg, "architecture-small-icons-group-g");
    assert!(
        group.2 > 158.5 && group.2 < 158.6,
        "small-icon service/group sizing should remain icon-floor dominated, got group width {}",
        group.2
    );
    assert!(
        group.3 > 171.5 && group.3 < 171.6,
        "compound sizing should union expanded body bounds with node-label margin bounds before the parent phase, got group height {}",
        group.3
    );

    let max_width = svg_max_width(&svg);
    assert!(
        max_width.is_finite() && max_width > group.2,
        "vertical edge label createText bbox should contribute beyond the group width, got root width {max_width} and group width {}",
        group.2
    );
}

#[test]
fn architecture_long_title_group_rect_uses_cytoscape_canvas_font_stack() {
    let svg = render_architecture_fixture_with_options(
        "stress_architecture_batch5_long_titles_and_punct_076.mmd",
        &SvgRenderOptions {
            diagram_id: Some("architecture-batch5-long".to_string()),
            ..Default::default()
        },
    );

    let pipeline = group_rect(&svg, "architecture-batch5-long-group-pipeline");
    assert!(
        pipeline.2.is_finite() && pipeline.2 > 400.0,
        "long-title group width should remain dominated by its title content: {}",
        pipeline.2
    );
}

#[test]
fn architecture_layout_caches_service_child_bounds() {
    let text = r#"architecture-beta
  group app(cloud)[Application]
  service gateway(server)[A very long gateway label for group sizing] in app
  service cache(server)[Cache] in app
  gateway:R -- L:cache
"#;
    let engine = MermaidEngine::new();
    let parsed = engine
        .parse_diagram_for_render_model_sync(text, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .begin_session()
        .expect("begin render session");
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Architecture artifact");
    let layout: ArchitectureDiagramLayout = serde_json::from_value(
        artifact.layout_json().expect("serialize layout")["layout"]["ArchitectureDiagram"].clone(),
    )
    .expect("architecture layout projection");
    assert!(
        !layout.cytoscape_service_bounds.is_empty(),
        "expected layout to expose Architecture service child bounds"
    );
}

#[test]
fn architecture_icon_text_clamp_uses_root_svg_font_size_not_architecture_layout_size() {
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(json!({
            "themeVariables": { "fontSize": "24px" },
            "architecture": { "fontSize": 16 }
        })),
    );
    let svg = render_architecture_text_with_engine_and_options(
        &engine,
        include_str!(
            "../../../fixtures/architecture/upstream_architecture_docs_service_icon_text.mmd"
        ),
        &SvgRenderOptions {
            diagram_id: Some("architecture-icontext".to_string()),
            ..Default::default()
        },
    );

    let clamp = icon_text_line_clamp(&svg, "architecture-icontext-service-with_icon_text");
    assert_eq!(
        clamp, 3,
        "iconText clamp must follow the root SVG fontSize=24 rather than architecture.fontSize=16"
    );
}

#[test]
fn architecture_icon_text_clamp_preserves_upstream_computed_font_digits() {
    let body = "architecture-beta\nservice api \"Text Text Text Text\" [Measured]\n";
    let font_family = "ArchitectureClamp";
    for (size, expected_clamp) in [
        (0.0, "Infinity"),
        (0.25, "3"),
        (0.5, "15"),
        (0.75, "1"),
        (1.0, "78"),
        (16.0, "4"),
        (15.5, "0"),
        (80.0, "0"),
    ] {
        for owner in ["site", "source"] {
            let mut site = json!({
                "architecture": {"fontSize": 16, "numIter": 1, "randomize": false}
            });
            let font_config = json!({"themeVariables": {"fontSize": format!("{size}px"), "fontFamily": font_family}});
            let source = match owner {
                "site" => {
                    site["themeVariables"] = font_config["themeVariables"].clone();
                    body.to_owned()
                }
                "source" => format!("---\nconfig: {font_config}\n---\n{body}"),
                _ => unreachable!(),
            };
            let host = Arc::new(CountingArchitectureHost::default());
            let (parsed, options, session) = prepare_architecture_with_environment(
                &source,
                MermaidEngine::new().with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(site),
                ),
                counting_architecture_environment(Arc::clone(&host)),
            );
            let artifact = family::prepare(&parsed, &options, session).unwrap();
            host.styles.lock().unwrap().clear();
            let rendered = artifact
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            assert!(
                architecture_stylesheet(rendered.svg()).contains(&format!("font-size:{size}px;")),
                "{owner}/{size}: clamp projection must not change the root CSS"
            );
            let document = roxmltree::Document::parse(rendered.svg()).unwrap();
            let clamp = document
                .descendants()
                .filter_map(|node| node.attribute("style"))
                .find(|style| style.starts_with("-webkit-line-clamp:"))
                .expect("Architecture icon-text clamp");
            assert_eq!(
                clamp,
                format!("-webkit-line-clamp: {expected_clamp};"),
                "{owner}/{size}"
            );
            if size > 0.0 {
                // Known-zero glyphs skip measurement; unrelated default-font probes are not
                // measurements of this label. Positive glyphs must use its actual typography.
                let styles = host.styles.lock().unwrap();
                let measured_styles = styles
                    .iter()
                    .filter(|style| style.font_family.as_deref() == Some(font_family))
                    .collect::<Vec<_>>();
                assert!(!measured_styles.is_empty(), "{owner}/{size}");
                assert!(
                    measured_styles.iter().all(|style| style.font_size == size),
                    "{owner}/{size}: glyph measurement must retain the actual size: {measured_styles:?}"
                );
            }
        }
    }
}

#[test]
fn architecture_host_root_sizes_preserve_css() {
    let body = "architecture-beta\nservice api(server)[API]\n";
    for size in [
        "1em",
        "100%",
        "1rem",
        "calc(24px)",
        "var(--audit-size, 24px)",
        "calc(24px);",
        "1em;",
        "100%;",
    ] {
        for from_source in [false, true] {
            if from_source && (size.starts_with("var(") || size.ends_with(';')) {
                // Source admission excludes host substitutions and declaration terminators.
                continue;
            }
            let config = json!({"themeVariables":{"fontSize":size}});
            let (source, mut site) = if from_source {
                (format!("---\nconfig: {config}\n---\n{body}"), json!({}))
            } else {
                (body.to_owned(), config)
            };
            site["architecture"] = json!({"numIter":1, "randomize":false, "fontSize":19});
            let parsed = MermaidEngine::new()
                .with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(site),
                )
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let host = Arc::new(CountingArchitectureHost::default());
            let session = counting_architecture_environment(Arc::clone(&host))
                .begin_session()
                .unwrap();
            let rendered =
                family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
                    .unwrap()
                    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                    .unwrap();
            assert!(
                architecture_stylesheet(rendered.svg()).contains(&format!("font-size:{size};"))
            );
            let styles = host.styles.lock().unwrap();
            assert!(styles.iter().any(|style| {
                style.font_family.as_deref() == Some("Helvetica Neue,Helvetica,sans-serif")
                    && style.font_size == 19.0
            }));
        }
    }
}

#[test]
fn architecture_small_svg_sizes_reach_measurement_and_keep_text_dom() {
    for expected_size in [0.0, 0.5] {
        let prefix = format!(
            "---\nconfig: {{themeVariables: {{fontSize: {expected_size}, fontFamily: ArchitectureSmall}}}}\n---\n"
        );
        let source = format!(
            "{prefix}architecture-beta\ngroup core [Group<br/>Second]\nservice api [API<br/>Second] in core\nservice db\napi:R -[Edge<br/>Second]- L:db\n"
        );
        let host = Arc::new(CountingArchitectureHost::default());
        let (parsed, options, session) = prepare_architecture_with_environment(
            &source,
            MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(
                    json!({"architecture": {"numIter": 1, "randomize": false}}),
                ),
            ),
            counting_architecture_environment(Arc::clone(&host)),
        );
        let artifact = family::prepare(&parsed, &options, session).unwrap();
        host.styles.lock().unwrap().clear();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        assert!(
            architecture_stylesheet(rendered.svg())
                .contains(&format!("font-size:{expected_size}px;"))
        );
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        assert_eq!(
            document
                .descendants()
                .filter(|node| node.has_tag_name("text"))
                .count(),
            3
        );
        for word in ["Group", "API", "Edge"] {
            assert!(
                document
                    .descendants()
                    .any(|node| node.is_text() && node.text() == Some(word))
            );
        }
        let svg_styles = host.styles.lock().unwrap();
        assert!(
            svg_styles
                .iter()
                .filter(|style| style.font_family.as_deref() == Some("ArchitectureSmall"))
                .all(|style| style.font_size == expected_size)
        );
        if expected_size > 0.0 {
            assert!(
                svg_styles
                    .iter()
                    .any(|style| style.font_family.as_deref() == Some("ArchitectureSmall"))
            );
        }
    }
}

#[test]
fn architecture_small_service_text_rows_use_the_emitted_em_step() {
    for (size, expected_delta) in [(0.0, 0.0), (0.5, 0.55)] {
        let render_height = |label: &str| {
            let source = format!(
                "---\nconfig: {{themeVariables: {{fontSize: {size}}}}}\n---\narchitecture-beta\nservice api [{label}]\n"
            );
            let (parsed, options, session) = prepare_architecture_with_environment(
                &source,
                MermaidEngine::new(),
                counting_architecture_environment(Arc::new(CountingArchitectureHost::default())),
            );
            let rendered = family::prepare(&parsed, &options, session)
                .unwrap()
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            roxmltree::Document::parse(rendered.svg())
                .unwrap()
                .root_element()
                .attribute("viewBox")
                .unwrap()
                .split_whitespace()
                .nth(3)
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        assert_close(
            render_height("A<br/>B") - render_height("A"),
            expected_delta,
            "zero text has no glyph extent; 0.5px rows advance by 0.55px",
        );
    }
}

#[test]
fn architecture_svg_uses_the_session_measurement_route() {
    let host = Arc::new(CountingArchitectureHost::default());
    let session = counting_architecture_environment(Arc::clone(&host))
        .begin_session()
        .expect("begin render session");
    let source = r#"architecture-beta
  group app(cloud)[Application platform]
  service api(server)[API service] in app
  service db(database)[Data store] in app
  service outside(server)[Outside service]
  api:R -[request path]- L:db
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let layout_options = LayoutOptions::headless_svg_defaults();
    let artifact =
        family::prepare(&parsed, &layout_options, session).expect("prepare Architecture artifact");
    host.calls.store(0, Ordering::Relaxed);
    host.operations
        .lock()
        .expect("Architecture host operations lock")
        .clear();
    host.reject_generic_svg_measurement
        .store(true, Ordering::Relaxed);

    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Architecture artifact");
    let completion = rendered.into_completion();
    assert_eq!(
        completion.report().family_id(),
        DiagramFamilyId::ARCHITECTURE
    );
    let (host_svg, family_report) = completion.into_output_and_report();

    assert!(
        host.calls.load(Ordering::Relaxed) > 0,
        "Architecture must not bypass the session with a family-local deterministic measurer"
    );
    let operations = host
        .operations
        .lock()
        .expect("Architecture host operations lock");
    assert!(
        operations.contains(&TextMeasurementOperation::ComputedLength),
        "Architecture createText wrapping must request SVG computed text length"
    );
    assert!(
        operations.contains(&TextMeasurementOperation::BBoxX),
        "Architecture root bounds must request the emitted formatted-text bbox extents"
    );
    assert!(
        operations.contains(&TextMeasurementOperation::TspanBBoxHeight),
        "Architecture root bounds must request the rendered tspan height"
    );
    assert!(
        operations.contains(&TextMeasurementOperation::CreateTextMiddleBBoxYOffset),
        "Architecture root bounds must request the inherited middle-baseline bbox y offset"
    );
    drop(operations);
    assert!(
        family_report
            .session_report()
            .measurement()
            .entries()
            .iter()
            .any(|entry| {
                entry.provenance().operation == TextMeasurementOperation::ComputedLength
                    && entry.provenance().phase == TextMeasurementPhase::ComputedLength
                    && entry.provenance().source
                        == merman_render::environment::TextMeasurementSource::Host
            }),
        "Architecture wrap probes must retain computed-length host provenance"
    );
    assert!(
        family_report
            .session_report()
            .measurement()
            .entries()
            .iter()
            .any(|entry| {
                entry.provenance().operation == TextMeasurementOperation::BBoxX
                    && entry.provenance().phase == TextMeasurementPhase::SvgBBox
                    && entry.provenance().source
                        == merman_render::environment::TextMeasurementSource::Host
            }),
        "Architecture SVG bbox measurements must retain the host phase provenance"
    );

    let parity_session = RenderEnvironment::deterministic().begin_session().unwrap();
    let parity_artifact = family::prepare(&parsed, &layout_options, parity_session)
        .expect("prepare parity Architecture artifact");
    let parity_rendered = parity_artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render parity Architecture artifact");
    let parity_completion = parity_rendered.into_completion();
    assert_eq!(
        parity_completion.report().family_id(),
        DiagramFamilyId::ARCHITECTURE
    );
    let parity_svg = parity_completion.into_output_and_report().0;
    assert_ne!(
        host_svg, parity_svg,
        "host metrics must change observable geometry"
    );
}

#[test]
fn classic_architecture_group_and_edge_wrap_enforce_emit_work_budget() {
    use merman_model::{OperationControl, OperationPhase};
    use merman_render::resources::{RenderResourcePolicy, ResourceLimitId};

    struct LongWrapProbe;

    impl HostTextMeasurer for LongWrapProbe {
        fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(
                (request.operation == TextMeasurementOperation::ComputedLength
                    && request.text.starts_with('W'))
                .then_some(HostTextMeasurement::Length(1_000_000.0)),
            )
        }
    }

    for (group_title, edge_title) in [
        ("W".repeat(2048), "edge".to_owned()),
        ("group".to_owned(), "W".repeat(2048)),
    ] {
        let source = format!(
            "%%{{init: {{\"architecture\": {{\"numIter\": 1, \"randomize\": false}}}}}}%%\narchitecture-beta\ngroup grp[{group_title}]\nservice api[API] in grp\nservice db[DB] in grp\napi:R -[{edge_title}]- L:db\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let identity = TextMeasurementProfileIdentity::new(
            MeasurementProfileId::new("test.architecture-emit-wrap-budget").unwrap(),
            "1",
        )
        .unwrap();
        let control = OperationControl::new();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 100_000)
                    .unwrap(),
            )
            .with_text_measurement_policy(TextMeasurementPolicy::host_display(
                identity,
                Arc::new(LongWrapProbe),
                TextMeasurementPhase::ALL,
            ))
            .begin_session_with_control(control.clone())
            .unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
            .expect("classic layout must complete before title wrapping at emit");
        let error = artifact
            .render_svg(&Default::default(), &Default::default())
            .err()
            .expect("prefix probes must exceed the emit work budget");
        assert!(
            matches!(error, merman_render::Error::ResourceLimitExceeded(limit) if limit.limit == "max_layout_work_units")
        );
        assert!(
            matches!(control.terminal_checkpoint_at(OperationPhase::Layout),
            Err(merman_model::OperationLedgerError::ResourceLimitExceeded(limit)) if limit.phase == OperationPhase::Emit)
        );
    }
}

#[test]
fn architecture_zero_seed_consumes_the_operation_stream_without_rerun_reset() {
    fn render_with_seed(source: &str, ambient_seed: u64) -> (ArchitectureDiagramLayout, String) {
        let session = RenderEnvironment::deterministic()
            .with_runtime_policy(
                merman_model::runtime::RuntimePolicy::deterministic().with_fixed_seed(ambient_seed),
            )
            .begin_session()
            .expect("begin render session");
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .expect("parse ok")
            .expect("diagram detected")
            .into_presentation();
        let artifact = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
            .expect("prepare Architecture artifact");
        let layout: ArchitectureDiagramLayout = serde_json::from_value(
            artifact.layout_json().expect("serialize layout")["layout"]["ArchitectureDiagram"]
                .clone(),
        )
        .expect("architecture layout projection");
        let rendered = artifact
            .render_svg(
                &SvgRenderOptions {
                    diagram_id: Some("architecture-session-seed".to_string()),
                    ..Default::default()
                },
                &SvgDebugOptions::default(),
            )
            .expect("render Architecture artifact");
        let completion = rendered.into_completion();
        assert_eq!(
            completion.report().family_id(),
            DiagramFamilyId::ARCHITECTURE
        );
        let svg = completion.into_output_and_report().0;
        (layout, svg)
    }

    let zero = r#"%%{init: {"look": "handDrawn", "handDrawnSeed": 7, "architecture": {"seed": 0}}}%%
architecture-beta
  service api(server)[API]
  service db(database)[Database]
  api:R --> L:db
"#;
    let (zero_layout, zero_svg) = render_with_seed(zero, 77);
    let (repeated_zero_layout, repeated_zero_svg) = render_with_seed(zero, 77);

    assert_eq!(
        serde_json::to_value(zero_layout).unwrap(),
        serde_json::to_value(repeated_zero_layout).unwrap(),
        "a pinned operation stream must remain reproducible across operations"
    );
    assert_eq!(
        zero_svg, repeated_zero_svg,
        "a fixed handDrawnSeed and pinned operation stream must keep SVG reproducible"
    );
}

#[test]
#[ignore = "diagnostic matrix for Architecture root-width experiments"]
fn architecture_root_width_diagnostic_matrix() {
    let fixtures = [
        "stress_architecture_batch5_long_titles_and_punct_076.mmd",
        "stress_architecture_batch4_init_small_icons_061.mmd",
        "stress_architecture_html_titles_and_escapes_041.mmd",
        "stress_architecture_unicode_and_xml_escapes_019.mmd",
        "stress_architecture_long_group_titles_018.mmd",
        "stress_architecture_batch6_long_group_titles_wrapping_extreme_095.mmd",
    ];

    for fixture in fixtures {
        let svg = render_architecture_fixture_with_options(
            fixture,
            &SvgRenderOptions {
                diagram_id: Some("architecture-diagnostic".to_string()),
                ..Default::default()
            },
        );
        let max_width = svg_max_width(&svg);
        println!("{fixture}: max-width={max_width}");
    }
}

#[test]
fn architecture_without_theme_measures_service_titles_only_for_the_viewport() {
    let source = "architecture-beta\nservice api(server)[API]";
    let host = Arc::new(CountingArchitectureHost::default());
    let environment = counting_architecture_environment(Arc::clone(&host));
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::headless_svg_defaults(),
        environment.begin_session().unwrap(),
    )
    .unwrap();
    host.operations.lock().unwrap().clear();
    let rendered = artifact
        .render_svg(
            &SvgRenderOptions {
                diagram_id: Some("unobserved-service".into()),
                ..Default::default()
            },
            &SvgDebugOptions::default(),
        )
        .unwrap();
    let operations = host.operations.lock().unwrap();
    for operation in [
        TextMeasurementOperation::BBoxX,
        TextMeasurementOperation::TspanBBoxHeight,
        TextMeasurementOperation::CreateTextMiddleBBoxYOffset,
    ] {
        assert_eq!(
            operations
                .iter()
                .filter(|actual| **actual == operation)
                .count(),
            1,
            "only the retained viewport planning observes {operation:?}: {operations:?}"
        );
    }
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    assert!(
        document
            .descendants()
            .any(|node| node.has_tag_name("tspan") && node.text() == Some("API"))
    );
}

#[allow(unused_imports)]
use crate::common;

#[test]
fn architecture_svg_preserves_db_accessibility_text() {
    for (title, description, expected_title, expected_description) in [
        (
            "Accessible <!--a11y-->",
            "First\n<!--a11y-->",
            Some("Accessible "),
            Some("First\n"),
        ),
        (
            "<!--a11y-->\u{0085}<!--a11y-->",
            "<!--a11y-->\u{0085}<!--a11y-->",
            Some("\u{0085}"),
            Some("\u{0085}"),
        ),
        ("<!--a11y-->", "<!--a11y-->", None, None),
    ] {
        let source = format!(
            "architecture-beta\naccTitle: {title}\naccDescr {{\n{description}\n}}\nservice app(server)[App]\n"
        );
        let svg = render_architecture_text_with_options(&source, &SvgRenderOptions::default());
        common::assert_svg_accessibility(&svg, expected_title, expected_description);
    }
}
