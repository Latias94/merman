#![cfg(all(feature = "diagram-swimlane", feature = "layout-shoal"))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_model::OperationControl;
use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};
use merman_model::resources::InputResourcePolicy;
use merman_render::environment::RenderEnvironment;
use merman_render::model::{SwimlaneDirection, SwimlaneLayout};
use merman_render::theme::NativeTheme;
use merman_render::{LayoutAdaptation, LayoutAdaptationObservation, LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::Document;

const SINGLE_LANE: &str = "swimlane-beta TB\nsubgraph Lane[L]\nA\nend\n";

fn parse(source: &str) -> PresentationDiagram {
    MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation()
}

fn fit(
    presentation: &PresentationDiagram,
    width: f64,
    theme: Option<NativeTheme>,
) -> (SwimlaneLayout, LayoutAdaptationObservation, String) {
    let environment = RenderEnvironment::deterministic();
    let session = match theme {
        Some(theme) => environment.begin_session_with_native_theme(theme),
        None => environment.begin_session(),
    }
    .unwrap();
    let options = LayoutOptions::headless_svg_defaults()
        .with_adaptation(LayoutAdaptation::FitWidth)
        .with_container_size(width, 700.0);
    let artifact = family::prepare(presentation, &options, session).unwrap();
    let layout = serde_json::from_value(
        artifact.layout_geometry_json().unwrap()["layout"]["SwimlaneDiagram"].clone(),
    )
    .unwrap();
    let observation = artifact.layout_adaptation().unwrap();
    let svg = artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap();
    (layout, observation, svg.svg().to_owned())
}

fn viewport(document: &Document<'_>) -> kurbo::Rect {
    let [left, top, width, height]: [f64; 4] = document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .map(|part| part.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    kurbo::Rect::from_origin_size((left, top), (width, height))
}

fn assert_width(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

#[test]
fn lane_stroke_participates_in_width_candidates_and_svg_bounds() {
    let source = r#"---
config: {layout: shoal, look: classic, htmlLabels: false, flowchart: {diagramPadding: 0, rankSpacing: 60, minNodeWidth: 0}}
---
swimlane-beta LR
subgraph Lane[L]
A --- B --- C --- D
end
"#;
    let plain = parse(source);
    let (layout, observation, _) = fit(&plain, 700.0, None);
    assert_eq!(layout.direction, SwimlaneDirection::Lr);
    let width = observation.actual_width() + 4.0;
    assert!(width < 640.0, "{width}");
    let (plain, _, _) = fit(&plain, width, None);
    assert_eq!(plain.direction, SwimlaneDirection::Lr);

    let wide_pen = parse(&format!("{source}style Lane stroke-width:120px\n"));
    let (layout, observation, svg) = fit(&wide_pen, width, None);
    assert_eq!(layout.direction, SwimlaneDirection::Tb);
    assert!(!observation.overflowed());
    let lane = &layout.lanes[0];
    let viewport = viewport(&Document::parse(&svg).unwrap());
    assert_width(viewport.width(), lane.width + 120.0);
    assert_width(viewport.height(), lane.height + 120.0);
    assert_width(observation.actual_width(), viewport.width());
}

#[test]
fn lane_stroke_fit_width_counts_the_full_ink_with_implicit_padding() {
    let source = format!(
        "---\nconfig: {{layout: shoal, look: classic, htmlLabels: false}}\n---\n{SINGLE_LANE}style Lane stroke:red,stroke-width:200px\n"
    );
    let (layout, observation, svg) = fit(&parse(&source), 700.0, None);
    let lane = &layout.lanes[0];
    let viewport = viewport(&Document::parse(&svg).unwrap());
    assert_width(viewport.width(), lane.width + 200.0);
    assert_width(viewport.height(), lane.height + 200.0);
    assert_width(observation.actual_width(), viewport.width());
}

#[test]
fn restored_pool_header_and_body_include_their_stroke() {
    let parsed = parse(
        r#"---
config: {layout: shoal, look: classic, htmlLabels: false, flowchart: {diagramPadding: 10}}
---
swimlane-beta RL
subgraph Pool[Operations]
  subgraph Lane[L]
    A
  end
end
classDef border stroke-width:96px
class Pool border
"#,
    );
    let (metadata, mut model, context) = parsed.into_parts();
    let RenderSemanticModel::Flowchart(flowchart) = &mut model else {
        panic!("expected Flowchart model");
    };
    flowchart
        .subgraphs
        .iter_mut()
        .find(|group| group.id == "Pool")
        .unwrap()
        .metadata = Some(serde_json::json!({"laneRole": "pool"}));
    let presentation = PresentationDiagram::try_from_frozen(
        metadata,
        model,
        context,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let (layout, observation, svg) = fit(&presentation, 700.0, None);
    let pool = layout.lanes.iter().find(|lane| lane.id == "Pool").unwrap();
    let child = layout.lanes.iter().find(|lane| lane.id == "Lane").unwrap();
    assert_eq!(child.parent_id.as_deref(), Some("Pool"));
    assert!(pool.x + pool.width / 2.0 > child.x + child.width / 2.0);
    let document = Document::parse(&svg).unwrap();
    let outline = document
        .descendants()
        .find(|node| node.attribute("data-id") == Some("Pool"))
        .unwrap();
    assert!(outline.children().any(|node| {
        node.attribute("class") == Some("pool-title swimlane-title")
            && node
                .attribute("style")
                .unwrap()
                .contains("stroke-width:96px")
    }));
    let viewport = viewport(&document);
    assert_width(viewport.width(), pool.width + 96.0);
    assert_width(viewport.height(), pool.height + 96.0);
    assert_width(observation.actual_width(), viewport.width());
}

#[test]
fn classic_fit_width_reserves_explicit_diagram_padding_and_keeps_empty_width_zero() {
    let config = "---\nconfig: {layout: shoal, look: classic, htmlLabels: false, flowchart: {diagramPadding: '45'}}\n---\n";
    let (layout, observation, svg) = fit(&parse(&format!("{config}{SINGLE_LANE}")), 320.0, None);
    let expected = layout.lanes[0].width + 90.0;
    assert_width(observation.actual_width(), expected);
    assert_width(viewport(&Document::parse(&svg).unwrap()).width(), expected);

    let (layout, empty, _) = fit(&parse(&format!("{config}swimlane-beta TB\n")), 320.0, None);
    assert!(layout.nodes.is_empty() && layout.lanes.is_empty());
    assert_eq!(empty.actual_width(), 0.0);
    assert!(!empty.overflowed());
}

#[test]
fn wrapped_diagram_title_contributes_its_svg_width_to_fit_width() {
    let title = "The long control room heading for handoffs between scheduling and operations";
    let make_source = |title: &str| {
        format!(
            "---\n{title}config: {{layout: shoal, look: classic, htmlLabels: false, flowchart: {{diagramPadding: 10, minNodeWidth: 0, titleTopMargin: 33}}}}\n---\n{SINGLE_LANE}"
        )
    };
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    for theme in [None, Some(NativeTheme::new(theme))] {
        let (_, body, _) = fit(&parse(&make_source("")), 300.0, theme.clone());
        let title_header = format!("title: {title}\n");
        let source = make_source(&title_header);
        let (_, observation, svg) = fit(&parse(&source), 300.0, theme);
        let document = Document::parse(&svg).unwrap();
        let heading = document
            .descendants()
            .find(|node| node.attribute("class") == Some("flowchartTitleText"))
            .unwrap();
        let rows = heading
            .children()
            .filter(|node| node.has_tag_name("tspan"))
            .filter_map(|node| node.text())
            .collect::<Vec<_>>();
        assert!(rows.len() > 1);
        assert_eq!(rows.join(" "), title);
        assert!(
            observation.actual_width() > body.actual_width(),
            "actual={} body={} viewport={}",
            observation.actual_width(),
            body.actual_width(),
            viewport(&document).width()
        );
        assert_width(observation.actual_width(), viewport(&document).width());
    }
}
