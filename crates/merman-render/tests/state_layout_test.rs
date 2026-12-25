#![cfg(feature = "diagram-state")]

use merman_core::{MermaidEngine, ParseOptions};
#[cfg(feature = "layout-dagre")]
use merman_model::families::state::{
    StateDiagramRenderEdge, StateDiagramRenderModel, StateDiagramRenderNode,
};
#[cfg(any(feature = "layout-dagre", feature = "layout-shoal"))]
use merman_model::presentation::RenderSemanticModel;
#[cfg(feature = "layout-dagre")]
use merman_model::presentation::{
    AuthoredPresentationMetadata, PresentationContext, PresentationDiagram,
};
#[cfg(feature = "layout-dagre")]
use merman_model::resources::InputResourcePolicy;
#[cfg(feature = "layout-dagre")]
use merman_model::{MermaidConfig, OperationControl, OperationPhase};
use merman_render::environment::RenderEnvironment;
use merman_render::family;
#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
use merman_render::model::StateDiagramLayout;
#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
use merman_render::resources::RenderResourcePolicy;
#[cfg(feature = "layout-elk")]
use merman_render::text::{DeterministicTextMeasurer, TextMeasurer, TextStyle, WrapMode};
use merman_render::{Error, LayoutOptions, RenderCapability, RenderCapabilityPolicy};
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use std::path::PathBuf;

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
fn rect_from_node(n: &merman_render::model::LayoutNode) -> (f64, f64, f64, f64) {
    let hw = n.width / 2.0;
    let hh = n.height / 2.0;
    (n.x - hw, n.y - hh, n.x + hw, n.y + hh)
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
fn rect_from_cluster(c: &merman_render::model::LayoutCluster) -> (f64, f64, f64, f64) {
    let hw = c.width / 2.0;
    let hh = c.height / 2.0;
    (c.x - hw, c.y - hh, c.x + hw, c.y + hh)
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
fn rect_contains(outer: (f64, f64, f64, f64), inner: (f64, f64, f64, f64), eps: f64) -> bool {
    let (omin_x, omin_y, omax_x, omax_y) = outer;
    let (imin_x, imin_y, imax_x, imax_y) = inner;
    imin_x + eps >= omin_x
        && imax_x <= omax_x + eps
        && imin_y + eps >= omin_y
        && imax_y <= omax_y + eps
}

#[cfg(feature = "rough-svg")]
#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_keeps_choice_departures_distinct_beside_a_return() {
    use merman_render::theme::{Appearance, NativeTheme};
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S95_state_multi_choice_fork_join_handdrawn.mmd"
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let artifact = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)
        .expect("Shoal State layout");
    let geometry = artifact.layout_geometry_json().unwrap();
    let layout: StateDiagramLayout =
        serde_json::from_value(geometry["layout"]["StateDiagramV2"].clone()).unwrap();
    let ports: Vec<_> = layout
        .edges
        .iter()
        .filter_map(|edge| {
            if edge.from == "check_choice" {
                edge.points.first()
            } else if edge.to == "check_choice" {
                edge.points.last()
            } else {
                None
            }
        })
        .collect();
    assert_eq!(ports.len(), 5);
    for (index, port) in ports.iter().enumerate() {
        for peer in &ports[..index] {
            assert!(
                (port.x - peer.x).hypot(port.y - peer.y) >= 4.0 - 1e-6,
                "Choice terminals share a track: {port:?} and {peer:?}"
            );
        }
    }
}

#[test]
fn state_shoal_requires_the_build_and_host_capability() {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  layout: shoal\n---\nstateDiagram-v2\nReady --> Done",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    for (policy, available) in [
        (
            RenderCapabilityPolicy::unrestricted(),
            cfg!(feature = "layout-shoal"),
        ),
        (RenderCapabilityPolicy::deny_all(), false),
    ] {
        let session = RenderEnvironment::deterministic()
            .with_capability_policy(policy)
            .begin_session()
            .unwrap();
        let plan = family::plan_render(&parsed, &session).unwrap();
        assert_eq!(
            plan.required_capabilities(),
            [RenderCapability::LayoutShoal]
        );
        assert_eq!(plan.is_ready(), available);
        let result = family::prepare(&parsed, &LayoutOptions::default(), session);
        if available {
            result.unwrap();
        } else {
            assert!(matches!(
                result,
                Err(Error::MissingCapability {
                    capability: RenderCapability::LayoutShoal,
                    ..
                })
            ));
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_keeps_left_and_right_notes_by_their_declared_hosts() {
    for direction in ["TB", "BT", "LR", "RL"] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n---\nstateDiagram-v2\ndirection {direction}\n\
             state Platform {{\n  state Pipeline {{\n    [*] --> Ingest\n    Ingest --> Done\n  }}\n}}\n\
             Boot --> Ingest\nDone --> Emergency\n\
             note right of Ingest: Entry point\nnote left of Emergency: PagerDuty alert\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::State(model) = parsed.model() else {
            panic!("expected State presentation");
        };
        let ingest = model.nodes.iter().find(|node| node.id == "Ingest").unwrap();
        assert_eq!(ingest.parent_id.as_deref(), Some("Pipeline"));
        let artifact = family::prepare(
            &parsed,
            &LayoutOptions::headless_svg_defaults(),
            RenderEnvironment::deterministic().begin_session().unwrap(),
        )
        .unwrap();
        let layout: StateDiagramLayout = serde_json::from_value(
            artifact.layout_json().unwrap()["layout"]["StateDiagramV2"].clone(),
        )
        .unwrap();
        let pipeline = layout
            .clusters
            .iter()
            .find(|group| group.id == "Pipeline")
            .unwrap();
        for (id, note_side) in [("Ingest", 1.0), ("Emergency", -1.0)] {
            let host = layout.nodes.iter().find(|node| node.id == id).unwrap();
            let note_prefix = format!("{id}----note-");
            let note = layout
                .nodes
                .iter()
                .find(|node| node.id.starts_with(&note_prefix))
                .unwrap();
            if id == "Ingest" {
                for node in [host, note] {
                    assert!(rect_contains(
                        rect_from_cluster(pipeline),
                        rect_from_node(node),
                        1e-6
                    ));
                }
            }
            let gap = note_side * (note.x - host.x) - (note.width + host.width) / 2.0;
            assert!((0.0..120.0).contains(&gap), "{direction} / {id}: gap {gap}");
            let edge = layout
                .edges
                .iter()
                .find(|edge| {
                    (edge.from == host.id && edge.to == note.id)
                        || (edge.to == host.id && edge.from == note.id)
                })
                .unwrap();
            let length = edge
                .points
                .windows(2)
                .map(|pair| (pair[0].x - pair[1].x).hypot(pair[0].y - pair[1].y))
                .sum::<f64>();
            assert!(length < 160.0, "{direction} / {id}: tether length {length}");
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_fit_width_turns_bars_and_preserves_note_sides() {
    use merman_render::LayoutAdaptation;
    use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    const WIDTH: f64 = 520.0;
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let environment = RenderEnvironment::deterministic();
    let natural_options = LayoutOptions::headless_svg_defaults();
    let fitted_options = natural_options
        .clone()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(WIDTH, 900.0);
    for direction in ["LR", "RL"] {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n---\n\
             stateDiagram-v2\ndirection {direction}\n\
             state \"Validate draft request\" as Validate\n\
             state Fan <<fork>>\nstate Combined <<join>>\n\
             state \"Collect supporting documents\" as Collect\n\
             state \"Verify requester account\" as Verify\n\
             state \"Submit final decision\" as Submit\n\
             [*] --> Validate\nValidate --> Fan\nFan --> Collect\nFan --> Verify\n\
             Collect --> Combined\nVerify --> Combined\nCombined --> Submit\nSubmit --> [*]\n\
             note right of Validate: Record the current owner\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let prepare = |options| {
            let session = environment
                .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
                .unwrap();
            family::prepare(&parsed, options, session).unwrap()
        };
        for (fit, options) in [(false, &natural_options), (true, &fitted_options)] {
            let artifact = prepare(options);
            let layout: StateDiagramLayout = serde_json::from_value(
                artifact.layout_json().unwrap()["layout"]["StateDiagramV2"].clone(),
            )
            .unwrap();
            let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
            for id in ["Fan", "Combined"] {
                let bar = node(id);
                assert_eq!(bar.width > bar.height, fit, "{direction}: {id}: {bar:?}");
            }
            let host = node("Validate");
            let note = layout
                .nodes
                .iter()
                .find(|node| node.id.starts_with("Validate----note-"))
                .unwrap();
            if fit {
                let width = artifact.layout_adaptation().unwrap();
                assert!(!width.overflowed(), "{direction}: {width:?}");
                assert!(host.y < node("Submit").y);
                assert!(note.x - note.width / 2.0 > host.x + host.width / 2.0);
                let svg = artifact
                    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                    .unwrap();
                let document = roxmltree::Document::parse(svg.svg()).unwrap();
                let viewport_width = document
                    .root_element()
                    .attribute("viewBox")
                    .unwrap()
                    .split_ascii_whitespace()
                    .nth(2)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                assert!(viewport_width <= WIDTH, "{direction}: {viewport_width}");
            } else {
                assert!(note.y - note.height / 2.0 > host.y + host.height / 2.0);
            }
        }
        let tight = fitted_options.clone().with_container_size(400.0, 900.0);
        let observation = prepare(&tight).layout_adaptation().unwrap();
        assert_eq!(observation.requested_width(), 400.0);
        assert!(observation.overflowed(), "{direction}: {observation:?}");
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_fit_width_turns_classic_bars_inside_note_groups() {
    use kurbo::{BezPath, Shape};
    use merman_render::LayoutAdaptation;

    let natural = LayoutOptions::headless_svg_defaults();
    let fitted = natural
        .clone()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(560.0, 900.0);
    let wide = fitted.clone().with_container_size(1_800.0, 900.0);
    for direction in ["LR", "RL"] {
        let source = format!(
            "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\n\
             stateDiagram-v2\ndirection {direction}\n\
             state \"Validate draft request\" as Validate\n\
             state Fan <<fork>>\nstate Combined <<join>>\n\
             state \"Collect supporting documents\" as Collect\n\
             state \"Verify requester account\" as Verify\n\
             state \"Submit final decision\" as Submit\n\
             [*] --> Validate\nValidate --> Fan\nFan --> Collect\nFan --> Verify\n\
             Collect --> Combined\nVerify --> Combined\nCombined --> Submit\nSubmit --> [*]\n\
             note right of Fan: Split\nnote left of Combined: Merge\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        for (turned, options) in [(false, &natural), (false, &wide), (true, &fitted)] {
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let artifact = family::prepare(parsed.presentation(), options, session).unwrap();
            let layout: StateDiagramLayout = serde_json::from_value(
                artifact.layout_json().unwrap()["layout"]["StateDiagramV2"].clone(),
            )
            .unwrap();
            let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
            if turned {
                assert!(node("Validate").y < node("Submit").y, "{direction}");
                let observation = artifact.layout_adaptation().unwrap();
                assert!(!observation.overflowed(), "{direction}: {observation:?}");
            }
            let svg = artifact
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let document = roxmltree::Document::parse(svg.svg()).unwrap();
            for (id, note_side) in [("Fan", 1.0), ("Combined", -1.0)] {
                let bar = node(id);
                let painted = document
                    .descendants()
                    .find(|element| element.attribute("data-id") == Some(id))
                    .unwrap()
                    .descendants()
                    .find(|element| element.has_tag_name("path"))
                    .unwrap();
                let bounds = BezPath::from_svg(painted.attribute("d").unwrap())
                    .unwrap()
                    .bounding_box();
                assert_eq!(bar.width > bar.height, turned, "{direction}: {bar:?}");
                assert!(
                    (bounds.width() - bar.width).abs() < 1e-6,
                    "{direction}: {id}"
                );
                assert!(
                    (bounds.height() - bar.height).abs() < 1e-6,
                    "{direction}: {id}"
                );
                let note_prefix = format!("{id}----note-");
                let note = layout
                    .nodes
                    .iter()
                    .find(|node| node.id.starts_with(&note_prefix))
                    .unwrap();
                assert!(note_side * (note.x - bar.x) > (note.width + bar.width) / 2.0);
            }
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_preserves_the_inherited_direction_of_a_composite_with_a_note() {
    let layout = layout_state_from_text(
        "---\nconfig:\n  layout: shoal\n---\nstateDiagram-v2\ndirection TB\n\
         state G {\n  state Fork <<fork>>\n  Fork --> A\n  A --> B\n}\n\
         note right of G: Review this stage\n",
    );
    let host = layout
        .clusters
        .iter()
        .find(|group| group.id == "G")
        .unwrap();
    let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
    let (fork, a, b) = (node("Fork"), node("A"), node("B"));
    let note = layout
        .nodes
        .iter()
        .find(|node| node.id.starts_with("G----note-"))
        .unwrap();
    assert_eq!(host.requested_dir, None);
    assert_eq!(host.effective_dir, "TB");
    assert!(fork.y < a.y && a.y < b.y);
    assert!(fork.width > fork.height);
    assert!(note.x - note.width / 2.0 > host.x + host.width / 2.0);
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_state_concurrency_bars_reserve_room_for_the_busy_face() {
    for (outer, inner, horizontal_bar) in [("LR", "TB", true), ("TB", "RL", false)] {
        let source = format!(
            "---\nconfig: {{layout: shoal}}\n---\nstateDiagram-v2\ndirection {outer}\n\
             state Process {{\n direction {inner}\n state Split <<fork>>\n state Join <<join>>\n\
             [*] --> Split\n Split --> A\n Split --> B\n Split --> C\n Split --> D\n\
             A --> Join\n B --> Join\n C --> Join\n D --> Join\n Join --> [*]\n}}\n"
        );
        let layout = layout_state_from_text(&source);
        for (id, outgoing) in [("Split", true), ("Join", false)] {
            let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
            let length = if horizontal_bar {
                node.width
            } else {
                node.height
            };
            let depth = if horizontal_bar {
                node.height
            } else {
                node.width
            };
            assert!(length >= 4.0 * 40.0 + 16.0, "{inner} {node:?}");
            assert_eq!(depth, 10.0);
            let mut contacts: Vec<_> = layout
                .edges
                .iter()
                .filter(|edge| {
                    if outgoing {
                        edge.from == id
                    } else {
                        edge.to == id
                    }
                })
                .map(|edge| {
                    let point = if outgoing {
                        edge.points.first()
                    } else {
                        edge.points.last()
                    }
                    .unwrap();
                    if horizontal_bar { point.x } else { point.y }
                })
                .collect();
            contacts.sort_by(f64::total_cmp);
            assert_eq!(contacts.len(), 4);
            assert!(contacts.windows(2).all(|pair| pair[1] - pair[0] >= 8.0));
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn native_shoal_state_notes_sit_across_horizontal_flow() {
    use merman_render::theme::NativeTheme;
    use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for flow in ["LR", "RL"] {
        let source = format!(
            "---\nconfig: {{layout: shoal}}\n---\nstateDiagram-v2\ndirection {flow}\n\
             Idle --> Active\n Active --> Finished\n\
             note right of Idle: Waiting for input\nnote left of Active: Work in progress\n"
        );
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let layout: StateDiagramLayout = serde_json::from_value(
            artifact.layout_json().unwrap()["layout"]["StateDiagramV2"].clone(),
        )
        .unwrap();
        for (state, side) in [("Idle", 1.0), ("Active", -1.0)] {
            let host = layout.nodes.iter().find(|node| node.id == state).unwrap();
            let prefix = format!("{state}----note-");
            let note = layout
                .nodes
                .iter()
                .find(|node| node.id.starts_with(&prefix))
                .unwrap();
            assert!(
                side * (note.y - host.y) > (note.height + host.height) / 2.0,
                "{flow}, {state}"
            );
            assert!(
                (note.x - host.x).abs() < (note.width + host.width) / 2.0,
                "{flow}, {state}"
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_keeps_region_direction_and_draws_a_native_self_transition() {
    let source = "\
---
config:
  layout: shoal
  htmlLabels: false
---
stateDiagram-v2
  [*] --> Protocol
  state Protocol {
    direction LR
    [*] --> Idle
    Idle --> Working : start
    Working --> Working : retry
    Working --> [*]
    --
    [*] --> Audit
    Audit --> [*]
  }
  Protocol --> [*]
";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let plan = family::plan_render(&parsed, &session).unwrap();
    assert_eq!(
        plan.required_capabilities(),
        [RenderCapability::LayoutShoal]
    );
    let prepared = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("Shoal State layout");
    let layout: StateDiagramLayout =
        serde_json::from_value(prepared.layout_json().unwrap()["layout"]["StateDiagramV2"].clone())
            .unwrap();
    let protocol = layout
        .clusters
        .iter()
        .find(|cluster| cluster.id == "Protocol")
        .unwrap();
    assert_eq!(protocol.requested_dir.as_deref(), Some("LR"));
    assert_eq!(protocol.effective_dir, "LR");
    let regions: Vec<_> = layout
        .clusters
        .iter()
        .filter(|cluster| cluster.id != "Protocol")
        .collect();
    assert_eq!(regions.len(), 2);
    assert!(regions.iter().all(|region| region.effective_dir == "LR"));
    assert!(regions.iter().all(|region| region.requested_dir.is_none()));
    assert!(regions.iter().all(|region| rect_contains(
        rect_from_cluster(protocol),
        rect_from_cluster(region),
        1e-6,
    )));
    let self_transition = layout
        .edges
        .iter()
        .find(|edge| edge.from == "Working" && edge.to == "Working")
        .unwrap();
    assert!(self_transition.points.len() >= 4);
    assert!(self_transition.label.is_some());
    let svg = prepared
        .render_svg(&Default::default(), &Default::default())
        .expect("Shoal State SVG");
    let document = roxmltree::Document::parse(svg.svg()).unwrap();
    for region in regions {
        let frame = document
            .descendants()
            .find(|node| {
                node.attribute("data-et") == Some("divider")
                    && node.attribute("data-id") == Some(region.id.as_str())
            })
            .unwrap()
            .descendants()
            .find(|node| node.has_tag_name("rect"))
            .unwrap();
        let number = |attribute| frame.attribute(attribute).unwrap().parse::<f64>().unwrap();
        assert!((number("width") - region.width).abs() <= 0.001);
        assert!((number("height") - region.height).abs() <= 0.001);
    }
    let arrows = document
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("marker-end").is_some())
        .count();
    assert_eq!(arrows, layout.edges.len());
}

fn deep_state_composite_chain(depth: usize) -> String {
    let mut input = String::from("stateDiagram-v2\n");
    for level in 0..depth {
        input.push_str(&format!("state S{level} {{\n"));
    }
    input.push_str("Leaf\n");
    for _ in 0..depth {
        input.push_str("}\n");
    }
    input
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
fn layout_state_from_text(text: &str) -> StateDiagramLayout {
    layout_state_from_text_with_options_and_policy(
        text,
        ParseOptions::default(),
        RenderResourcePolicy::interactive(),
    )
}

#[cfg(feature = "layout-elk")]
fn layout_state_from_text_with_engine(engine: MermaidEngine, text: &str) -> StateDiagramLayout {
    let parsed = engine
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::default(), session).expect("typed State layout");
    let projection = artifact.layout_json().expect("State layout projection");
    serde_json::from_value(projection["layout"]["StateDiagramV2"].clone()).expect("State layout")
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
fn layout_state_from_text_with_options_and_policy(
    text: &str,
    parse_options: ParseOptions,
    resource_policy: RenderResourcePolicy,
) -> StateDiagramLayout {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(text, parse_options)
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(resource_policy)
        .begin_session()
        .unwrap();
    let artifact =
        family::prepare(&parsed, &LayoutOptions::default(), session).expect("typed State layout");
    let projection = artifact.layout_json().expect("State layout projection");
    serde_json::from_value(projection["layout"]["StateDiagramV2"].clone()).expect("State layout")
}

#[cfg(feature = "layout-dagre")]
fn state_presentation_from_nodes(nodes: serde_json::Value) -> PresentationDiagram {
    let config = MermaidConfig::from_value(serde_json::json!({"layout": "dagre"}));
    let nodes: Vec<StateDiagramRenderNode> = serde_json::from_value(nodes).unwrap();
    PresentationDiagram::try_new(
        AuthoredPresentationMetadata {
            diagram_type: "stateDiagram".to_string(),
            config: config.clone(),
            effective_config: config,
            title: None,
        },
        RenderSemanticModel::State(StateDiagramRenderModel {
            direction: "TB".to_string(),
            nodes,
            ..Default::default()
        }),
        PresentationContext::None,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .expect("construct State presentation")
    .expect("admit State presentation data")
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_direct_model_rejects_parent_cycles_after_layout_id_mapping() {
    for nodes in [
        serde_json::json!([
            {"id": "A", "domId": "shared", "isGroup": true, "shape": "rect"},
            {"id": "B", "domId": "shared", "parentId": "A", "shape": "rect"}
        ]),
        serde_json::json!([
            {"id": "A", "domId": "x", "parentId": "B", "shape": "rect"},
            {"id": "B", "domId": "y", "isGroup": true, "shape": "rect"},
            {"id": "C", "domId": "y", "parentId": "A", "shape": "rect"}
        ]),
    ] {
        let presentation = state_presentation_from_nodes(nodes);
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let error = family::prepare(&presentation, &LayoutOptions::default(), session)
            .err()
            .expect("acyclic semantic IDs must not hide a cyclic layout forest");
        let merman_render::Error::InvalidModel { message } = error else {
            panic!("expected InvalidModel, got {error:?}");
        };
        assert!(message.contains("state layout parent cycle"), "{message}");
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_direct_model_rejects_generated_helper_parent_collision() {
    let presentation = state_presentation_from_nodes(serde_json::json!([
        {"id": "P", "domId": "A---A---1", "isGroup": true, "shape": "rect"},
        {"id": "A", "domId": "state-A", "parentId": "P", "shape": "rect"}
    ]));
    let (metadata, mut model, context) = presentation.into_parts();
    let RenderSemanticModel::State(state) = &mut model else {
        panic!("expected State model");
    };
    state.edges.push(StateDiagramRenderEdge {
        id: "loop".to_string(),
        start: "A".to_string(),
        end: "A".to_string(),
        ..Default::default()
    });
    let presentation = PresentationDiagram::try_from_frozen(
        metadata,
        model,
        context,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let error = family::prepare(&presentation, &LayoutOptions::default(), session)
        .err()
        .expect("generated helper IDs must also belong to an acyclic layout forest");
    let merman_render::Error::InvalidModel { message } = error else {
        panic!("expected InvalidModel, got {error:?}");
    };
    assert!(message.contains("state layout parent cycle"), "{message}");
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_direct_model_preserves_note_group_merges_and_authored_labels() {
    let presentation = state_presentation_from_nodes(serde_json::json!([
        {"id": "Outer", "domId": "outer", "isGroup": true, "shape": "rect"},
        {"id": "A----parent", "domId": "first-group", "isGroup": true,
         "shape": "noteGroup", "parentId": "Outer"},
        {"id": "A----parent-2", "domId": "last-group", "isGroup": true,
         "shape": "noteGroup", "parentId": "Outer"},
        {"id": "A", "domId": "state-A", "shape": "rect", "parentId": "A----parent",
         "label": "Repeated label"},
        {"id": "note-1", "domId": "note-1", "shape": "note", "parentId": "A----parent",
         "label": "Repeated label"},
        {"id": "note-2", "domId": "note-2", "shape": "note", "parentId": "A----parent-2",
         "label": "Repeated label"}
    ]));
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&presentation, &LayoutOptions::default(), session)
        .expect("intentional note-group aliases must remain valid");
    let projection = artifact.layout_json().unwrap();
    let layout: StateDiagramLayout =
        serde_json::from_value(projection["layout"]["StateDiagramV2"].clone()).unwrap();
    let group = layout
        .clusters
        .iter()
        .find(|group| group.id == "A----parent-2")
        .expect("last note group is the physical cluster");
    assert!(
        !layout
            .clusters
            .iter()
            .any(|group| group.id == "A----parent")
    );
    for id in ["A", "note-1", "note-2"] {
        let node = layout.nodes.iter().find(|node| node.id == id).unwrap();
        assert!(rect_contains(
            rect_from_cluster(group),
            rect_from_node(node),
            1e-6
        ));
    }
    let RenderSemanticModel::State(model) = presentation.model() else {
        panic!("expected State model");
    };
    for node in model.nodes.iter().filter(|node| !node.is_group) {
        assert_eq!(node.label.as_ref().unwrap(), "Repeated label");
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_direct_model_parent_admission_preserves_operation_terminals() {
    use merman_render::environment::{
        HostMeasurementResult, HostTextMeasurementRequest, HostTextMeasurer, MeasurementProfileId,
        TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfileIdentity,
    };
    use std::sync::Arc;

    struct CancellingHost;
    impl HostTextMeasurer for CancellingHost {
        fn measure(&self, _request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(None)
        }

        fn measure_with_control(
            &self,
            _request: HostTextMeasurementRequest<'_>,
            control: &OperationControl,
        ) -> HostMeasurementResult {
            control.cancel();
            Ok(None)
        }
    }

    let presentation = state_presentation_from_nodes(serde_json::json!([
        {"id": "A", "domId": "shared", "isGroup": true, "shape": "rect"},
        {"id": "B", "domId": "shared", "parentId": "A", "shape": "rect"}
    ]));
    let control = OperationControl::new();
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.state-parent-cancellation").unwrap(),
        "v1",
    )
    .unwrap();
    let session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::host_display(
            identity,
            Arc::new(CancellingHost),
            TextMeasurementPhase::ALL,
        ))
        .begin_session_with_control(control.clone())
        .unwrap();
    assert!(
        matches!(
            family::prepare(&presentation, &LayoutOptions::default(), session),
            Err(merman_render::Error::Cancelled(_)),
        ),
        "cancellation during node label measurement must precede the cycle error"
    );

    for cancel_first in [true, false] {
        let control = OperationControl::new();
        let policy = RenderResourcePolicy::interactive()
            .with_limit(merman_render::ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session_with_control(control.clone())
            .unwrap();
        if cancel_first {
            control.cancel();
        }
        let error = family::prepare(&presentation, &LayoutOptions::default(), session)
            .err()
            .expect("operation terminal must precede State structural rejection");
        if cancel_first {
            assert!(matches!(error, merman_render::Error::Cancelled(_)));
        } else {
            let merman_render::Error::ResourceLimitExceeded(limit) = error else {
                panic!("expected adapter resource rejection, got {error:?}");
            };
            assert_eq!(limit.limit, "max_layout_work_units");
            assert!(limit.actual > limit.max);
        }
        let terminal = control
            .terminal_checkpoint_at(OperationPhase::Layout)
            .unwrap_err();
        control.cancel();
        assert_eq!(
            control
                .terminal_checkpoint_at(OperationPhase::Layout)
                .unwrap_err(),
            terminal,
            "later cancellation must preserve the first operation terminal",
        );
    }
}

#[test]
fn state_parse_for_render_model_handles_deep_composite_chain() {
    const DEPTH: usize = 1500;
    let text = deep_state_composite_chain(DEPTH);

    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&text, ParseOptions::strict())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();

    assert_eq!(parsed.metadata().diagram_type, "stateDiagram");
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_handles_deep_composite_chain() {
    const DEPTH: usize = 512;
    let text = deep_state_composite_chain(DEPTH);

    let layout = layout_state_from_text_with_options_and_policy(
        &text,
        ParseOptions::strict(),
        RenderResourcePolicy::unbounded_for_trusted_input(),
    );

    assert!(layout.clusters.iter().any(|cluster| cluster.id == "S0"));
    assert!(layout.nodes.iter().any(|node| node.id == "Leaf"));
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_produces_positions_and_routes() {
    let path = workspace_root()
        .join("fixtures")
        .join("state")
        .join("basic.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_state_from_text(&text);

    assert!(layout.nodes.len() >= 3);
    assert!(layout.edges.len() >= 3);

    for n in &layout.nodes {
        assert!(n.width.is_finite() && n.width > 0.0);
        assert!(n.height.is_finite() && n.height > 0.0);
        assert!(n.x.is_finite() && n.y.is_finite());
    }

    for e in &layout.edges {
        assert!(
            e.points.len() >= 2,
            "edge {} should have at least two points",
            e.id
        );
        for p in &e.points {
            assert!(p.x.is_finite() && p.y.is_finite());
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_start_and_end_use_source_defined_nominal_diameter() {
    let text = "stateDiagram-v2\n[*] --> A\nA --> [*]\n";
    let layout = layout_state_from_text(text);

    let mut by_id = std::collections::HashMap::new();
    for n in &layout.nodes {
        by_id.insert(n.id.as_str(), (n.width, n.height));
    }

    let (sw, sh) = by_id["root_start"];
    let (ew, eh) = by_id["root_end"];

    // Mermaid 11.16 `stateStart.ts` and `stateEnd.ts` both normalize their source geometry to a
    // 14px diameter. Browser-specific RoughJS path `getBBox()` floats are a bounded SVG residual,
    // not a stable layout constant.
    const STATE_MARKER_DIAMETER_PX: f64 = 14.0;

    assert!(
        (sw - STATE_MARKER_DIAMETER_PX).abs() < 1e-6
            && (sh - STATE_MARKER_DIAMETER_PX).abs() < 1e-6
    );
    assert!(
        (ew - STATE_MARKER_DIAMETER_PX).abs() < 1e-6
            && (eh - STATE_MARKER_DIAMETER_PX).abs() < 1e-6
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_root_html_labels_override_deprecated_flowchart_html_labels() {
    let label_size = |root: bool, flowchart: bool| {
        let layout = layout_state_from_text(&format!(
            "%%{{init: {config}}}%%\nstateDiagram-v2\nA --> B: owns\n",
            config = serde_json::json!({"htmlLabels":root, "flowchart":{"htmlLabels":flowchart}})
        ));
        let label = layout
            .edges
            .iter()
            .find_map(|edge| edge.label.as_ref())
            .expect("State edge label");
        (label.width, label.height)
    };
    let svg_control = label_size(false, false);
    let html_control = label_size(true, true);

    assert_ne!(
        svg_control, html_control,
        "the controls must distinguish SVG and HTML label geometry"
    );
    assert_eq!(
        label_size(false, true),
        svg_control,
        "root htmlLabels=false must override deprecated flowchart=true"
    );
    assert_eq!(
        label_size(true, false),
        html_control,
        "root htmlLabels=true must override deprecated flowchart=false"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_preserves_html_min_content_width_for_long_labels() {
    let layout = layout_state_from_text(
        r#"%%{init: {"htmlLabels": true, "state": {"wrappingWidth": 200}}}%%
stateDiagram-v2
direction RL
[*] --> ThisIsAReallyLongStateIdentifierWithNumbers123
ThisIsAReallyLongStateIdentifierWithNumbers123 --> Done : another-long-label-with-a-veryveryverylongwordthatforceswrapping
Done --> [*]
"#,
    );

    let long_node = layout
        .nodes
        .iter()
        .find(|node| node.id == "ThisIsAReallyLongStateIdentifierWithNumbers123")
        .expect("long state node");
    let long_edge = layout
        .edges
        .iter()
        .find(|edge| edge.from == "ThisIsAReallyLongStateIdentifierWithNumbers123")
        .and_then(|edge| edge.label.as_ref())
        .expect("long transition label");

    assert!(
        long_node.width > 200.0,
        "an unbreakable HTML label must expand beyond the configured 200px wrapping width: {long_node:?}"
    );
    assert!(
        long_edge.width > 200.0,
        "an unbreakable transition segment must expand the HTML table beyond the configured 200px wrapping width: {long_edge:?}"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_reflows_at_the_expanded_html_min_content_width() {
    let path = workspace_root()
        .join("fixtures")
        .join("state")
        .join("stress_state_font_size_precedence_071.mmd");
    let text = std::fs::read_to_string(path).expect("font-size precedence fixture");
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
            "secure": [
                "secure",
                "securityLevel",
                "startOnLoad",
                "maxTextSize",
                "suppressErrorRendering",
                "maxEdges"
            ]
        })),
    );
    let layout = layout_state_from_text_with_engine(engine, &text);
    let node = layout
        .nodes
        .iter()
        .find(|node| node.id == "A")
        .expect("state A");

    assert!(
        node.width > 120.0,
        "min-content must be allowed to widen the configured 120px table: {node:?}"
    );
    assert_eq!(
        node.height, 232.0,
        "the widened table must be reflowed at its actual min-content width"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_measures_note_markup_as_rendered_html() {
    let literal_markup = "<a href='https://mermaid.js.org/' target='_blank'><code>note about mermaid</code></a><br/> <img src=x onerror=alert(1)>";
    let layout = layout_state_from_text(
        r#"stateDiagram-v2
A
note right of A
  <a href='https://mermaid.js.org/' target='_blank'><code>note about mermaid</code></a><br/>
  <img src=x onerror=alert(1)>
end note
"#,
    );
    let note = layout
        .nodes
        .iter()
        .find(|node| node.id.contains("----note-"))
        .expect("rendered note");
    let literal_metrics = DeterministicTextMeasurer::default().measure_wrapped(
        literal_markup,
        &TextStyle::default(),
        Some(200.0),
        WrapMode::HtmlLike,
    );

    assert!(
        note.width < literal_metrics.width + 16.0,
        "markup must contribute rendered content, not literal tag text: note={note:?}, literal={literal_metrics:?}"
    );
    assert!(
        note.height < literal_metrics.height + 16.0,
        "HTML tags must not be counted as wrapped text lines: note={note:?}, literal={literal_metrics:?}"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_note_groups_contain_notes() {
    let path = workspace_root()
        .join("fixtures")
        .join("state")
        .join("upstream_stateDiagram_v2_note_statements_spec.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_state_from_text(&text);

    let mut node_by_id = std::collections::HashMap::new();
    for n in &layout.nodes {
        node_by_id.insert(n.id.as_str(), n);
    }
    let mut cluster_by_id = std::collections::HashMap::new();
    for c in &layout.clusters {
        cluster_by_id.insert(c.id.as_str(), c);
    }

    let parent = cluster_by_id["Active----parent"];
    let note = node_by_id["Active----note-2"];

    assert!(
        rect_contains(rect_from_cluster(parent), rect_from_node(note), 1e-6),
        "note should be inside its noteGroup cluster"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_layout_composite_and_dividers_contain_children() {
    let path = workspace_root()
        .join("fixtures")
        .join("state")
        .join("upstream_stateDiagram_v2_concurrent_state_spec.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_state_from_text(&text);

    let mut node_by_id = std::collections::HashMap::new();
    for n in &layout.nodes {
        node_by_id.insert(n.id.as_str(), n);
    }
    let mut cluster_by_id = std::collections::HashMap::new();
    for c in &layout.clusters {
        cluster_by_id.insert(c.id.as_str(), c);
    }

    let active = cluster_by_id["Active"];
    let div1 = cluster_by_id["divider-id-1"];
    let div2 = cluster_by_id["divider-id-2"];
    let div3_id = cluster_by_id
        .keys()
        .copied()
        .find(|id| id.starts_with("id-"))
        .expect("expected generated divider id (id-*)");
    let div3 = cluster_by_id[div3_id];

    let active_rect = rect_from_cluster(active);
    let div1_rect = rect_from_cluster(div1);
    let div2_rect = rect_from_cluster(div2);
    let div3_rect = rect_from_cluster(div3);

    assert!(rect_contains(active_rect, div1_rect, 1e-6));
    assert!(rect_contains(active_rect, div2_rect, 1e-6));
    assert!(rect_contains(active_rect, div3_rect, 1e-6));

    let num_lock_off = node_by_id["NumLockOff"];
    let num_lock_on = node_by_id["NumLockOn"];
    assert!(rect_contains(div1_rect, rect_from_node(num_lock_off), 1e-6));
    assert!(rect_contains(div1_rect, rect_from_node(num_lock_on), 1e-6));

    let caps_lock_off = node_by_id["CapsLockOff"];
    let caps_lock_on = node_by_id["CapsLockOn"];
    assert!(rect_contains(
        div2_rect,
        rect_from_node(caps_lock_off),
        1e-6
    ));
    assert!(rect_contains(div2_rect, rect_from_node(caps_lock_on), 1e-6));

    let scroll_lock_off = node_by_id["ScrollLockOff"];
    let scroll_lock_on = node_by_id["ScrollLockOn"];
    assert!(rect_contains(
        div3_rect,
        rect_from_node(scroll_lock_off),
        1e-6
    ));
    assert!(rect_contains(
        div3_rect,
        rect_from_node(scroll_lock_on),
        1e-6
    ));
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_layout_exposes_one_logical_self_loop_edge() {
    let path = workspace_root()
        .join("fixtures")
        .join("state")
        .join("upstream_stateDiagram_v2_composite_self_link_spec.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout =
        layout_state_from_text(&format!("%%{{init: {{\"layout\": \"dagre\"}}}}%%\n{text}"));

    let self_loop = layout
        .edges
        .iter()
        .find(|edge| edge.from == "Active" && edge.to == "Active")
        .expect("logical Active self-loop");

    assert_eq!(self_loop.id, "edge1");
    assert_eq!(self_loop.points.len(), 4);
    assert!(self_loop.label.is_some());

    let ordinary_edge = layout
        .edges
        .iter()
        .find(|edge| edge.id == "edge0")
        .expect("ordinary composite transition");
    assert_eq!(
        ordinary_edge.points.len(),
        4,
        "the self-loop helper key must not perturb the unrelated transition topology"
    );
    assert!(
        layout
            .edges
            .iter()
            .all(|edge| !edge.id.contains("cyclic-special")),
        "cyclic-special segments are internal Dagre helpers, not public layout edges"
    );
    assert!(
        layout
            .nodes
            .iter()
            .any(|node| node.id == "Active---Active---1")
            && layout
                .nodes
                .iter()
                .any(|node| node.id == "Active---Active---2"),
        "Dagre self-loop helper nodes must remain available as layout hints"
    );
}

#[cfg(feature = "layout-elk")]
#[test]
fn state_safe_anchor_avoids_leaf_inside_extractable_sibling_cluster() {
    let layout = layout_state_from_text(
        r#"stateDiagram-v2
state P {
  state I {
    a
  }
  b
}
b --> x
P --> y
"#,
    );

    let node = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing state node {id}"))
    };
    let edge = layout
        .edges
        .iter()
        .find(|edge| edge.from == "P" && edge.to == "y")
        .expect("direct edge from P to y");
    let route_control = edge.points.get(1).expect("first route control point");
    let distance = |id: &str| {
        let node = node(id);
        (route_control.x - node.x).hypot(route_control.y - node.y)
    };

    let distance_to_a = distance("a");
    let distance_to_b = distance("b");
    assert!(
        distance_to_b < distance_to_a,
        "the edge anchor must survive extraction of sibling cluster I: points={:?}, \
         a={:?}, b={:?}, distance_to_a={distance_to_a}, distance_to_b={distance_to_b}",
        edge.points,
        node("a"),
        node("b")
    );
    assert!(
        edge.from_cluster.is_some(),
        "the rebound edge must retain its source-cluster metadata"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_layout_keeps_explicit_direction_composite_with_external_edge_in_parent_graph() {
    let layout = layout_state_from_text(
        r#"%%{init: {"layout": "dagre"}}%%
stateDiagram-v2
state Composite {
  direction LR
  A --> B: internal
}
B --> Outside: external
"#,
    );

    let node = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing state node {id}"))
    };
    let a = node("A");
    let b = node("B");

    assert!(
        (b.y - a.y).abs() > 1e-6,
        "an explicit nested direction must not extract a composite with external edges: A={a:?}, B={b:?}"
    );
    assert!(
        layout
            .edges
            .iter()
            .any(|edge| edge.from == "B" && edge.to == "Outside"),
        "the cross-boundary edge must survive explicit-direction extraction"
    );
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_layout_keeps_implicit_direction_composite_with_external_edge_in_parent_graph() {
    let layout = layout_state_from_text(
        r#"%%{init: {"layout": "dagre"}}%%
stateDiagram-v2
direction LR
state Composite {
  A --> B: internal
}
B --> Outside: external
"#,
    );

    let node = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing state node {id}"))
    };
    let a = node("A");
    let b = node("B");

    assert!(
        b.x > a.x && (b.y - a.y).abs() < 1e-6,
        "an implicit nested direction must not override the LR parent graph when the composite has external edges: A={a:?}, B={b:?}"
    );
}

#[allow(unused_imports)]
use crate::common;
