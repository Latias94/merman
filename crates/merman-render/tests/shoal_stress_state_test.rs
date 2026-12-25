#![cfg(all(feature = "diagram-state", feature = "layout-shoal"))]

use kurbo::{BezPath, ParamCurve, PathEl, Point, Shape};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::{Appearance, Color, NativeTheme};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::Document;

fn render_shoal_state(source: &str, appearance: Appearance, canvas: Option<Color>) -> String {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(appearance))
        .unwrap();
    let theme = NativeTheme::new(theme);
    let theme = match canvas {
        Some(canvas) => theme.with_background(canvas),
        None => theme,
    };
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(theme)
        .unwrap();
    family::prepare(
        parsed.presentation(),
        &LayoutOptions::headless_svg_defaults(),
        session,
    )
    .unwrap()
    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
    .unwrap()
    .svg()
    .to_owned()
}

#[test]
fn shoal_state_renders_late_nested_choice_as_a_diamond() {
    let source = "\
---
config: { layout: shoal, look: neo, htmlLabels: false }
---
stateDiagram-v2
direction BT
[*] --> Root
state Root {
  [*] --> Triage
  state Triage <<choice>>
  Triage --> FastPath : low
  Triage --> MedPath : medium
  Triage --> SlowPath : high
  Triage --> BlockPath : blocked
}
Root --> [*]
";
    let svg = render_shoal_state(source, Appearance::Dark, Some(Color::TRANSPARENT));
    let document = Document::parse(&svg).unwrap();
    let triage = document
        .descendants()
        .find(|node| node.attribute("data-id") == Some("Triage"))
        .expect("Triage state");
    let fill = triage
        .descendants()
        .find(|node| node.has_tag_name("path") && node.attribute("stroke") == Some("none"))
        .expect("Triage diamond fill");
    let path = BezPath::from_svg(fill.attribute("d").unwrap()).unwrap();
    let bounds = path.bounding_box();
    let diagonal_sides = path
        .segments()
        .filter(|segment| {
            let delta = segment.end() - segment.start();
            delta.x.abs() > bounds.width() / 4.0 && delta.y.abs() > bounds.height() / 4.0
        })
        .count();
    assert_eq!(diagonal_sides, 4);
}

#[cfg(feature = "rough-svg")]
#[test]
fn shoal_state_hand_drawn_terminals_and_pseudostates_share_closed_ink() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/S95_state_multi_choice_fork_join_handdrawn.mmd"
    );
    let svg = render_shoal_state(source, Appearance::Light, Some(Color::TRANSPARENT));
    let document = Document::parse(&svg).unwrap();
    for (id, contour_count) in [
        ("root_end", 2),
        ("fork_state", 1),
        ("join_state", 1),
        ("route_choice", 1),
        ("check_choice", 1),
    ] {
        let state = document
            .descendants()
            .find(|element| element.attribute("data-id") == Some(id))
            .unwrap_or_else(|| panic!("missing state {id}"));
        let outlines: Vec<_> = state
            .descendants()
            .filter(|element| element.attribute("class") == Some("merman-rough-outline"))
            .collect();
        assert_eq!(outlines.len(), contour_count, "{id}");
        for (index, outline) in outlines.into_iter().enumerate() {
            let d = outline.attribute("d").unwrap();
            assert_eq!(
                outline.prev_sibling_element().unwrap().attribute("d"),
                Some(d)
            );
            let path = BezPath::from_svg(d).unwrap();
            assert!(matches!(path.elements().last(), Some(PathEl::ClosePath)));
            assert_eq!(
                path.elements()
                    .iter()
                    .filter(|element| matches!(element, PathEl::MoveTo(_)))
                    .count(),
                1
            );
            if id == "root_end" {
                let radius = if index == 0 { 7.0 } else { 2.5 };
                for contact in [
                    Point::new(radius, 0.0),
                    Point::new(-radius, 0.0),
                    Point::new(0.0, radius),
                    Point::new(0.0, -radius),
                ] {
                    assert!(path.segments().any(|seg| seg.start() == contact));
                }
            }
        }
    }
}

#[test]
fn shoal_state_neo_region_dividers_use_the_label_backplate_color() {
    let source = "\
---
config: { layout: shoal, look: neo, htmlLabels: false }
---
stateDiagram-v2
direction LR
[*] --> Operational
state Operational {
  [*] --> Primary
  Primary --> Failover : quorum lost
  --
  [*] --> MetricsIdle
  MetricsIdle --> Scraping : interval tick
  --
  [*] --> CompactionIdle
  CompactionIdle --> Compacting : threshold hit
}
Operational --> [*]
";
    let svg = render_shoal_state(source, Appearance::Light, None);
    let document = Document::parse(&svg).unwrap();
    let regions: Vec<_> = document
        .descendants()
        .filter(|node| node.attribute("data-et") == Some("divider"))
        .collect();
    assert_eq!(regions.len(), 3);
    for region in regions {
        assert_eq!(region.attribute("data-look"), Some("neo"));
        assert!(region.descendants().any(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("divider")
        }));
    }

    let id = document.root_element().attribute("id").unwrap();
    let css = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .unwrap();
    let region_fill = "#EFF4FA";
    assert!(css.contains(&format!(
        r#"#{id} [data-et="divider"][data-look="neo"] rect.divider{{fill:{region_fill};}}"#
    )));
    assert!(document.descendants().any(|node| {
        node.has_tag_name("rect")
            && node.attribute("class") == Some("merman-edge-label-background")
            && node.attribute("fill") == Some(region_fill)
    }));
}
