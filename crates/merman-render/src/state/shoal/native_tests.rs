use super::StateDiagramLayout;
#[cfg(feature = "parity-svg")]
use crate::ShoalLayoutFrame;
use crate::environment::RenderEnvironment;
use crate::family::{self, FamilyRenderArtifact};
use crate::theme::NativeTheme;
use crate::{LayoutAdaptation, LayoutOptions};
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};
use merman_model::{OperationControl, resources::InputResourcePolicy};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
#[cfg(feature = "parity-svg")]
use std::sync::Arc;

fn parse(config: &str, body: &str) -> PresentationDiagram {
    let source = format!(
        "---\nconfig:\n  layout: shoal\n  look: classic\n{config}---\nstateDiagram-v2\n{body}"
    );
    MermaidEngine::new()
        .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation()
}

fn prepare<'a>(
    parsed: &'a PresentationDiagram,
    options: &LayoutOptions,
    native: bool,
) -> FamilyRenderArtifact<'a> {
    let environment = RenderEnvironment::deterministic();
    let session = if native {
        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap();
        environment.begin_session_with_native_theme(NativeTheme::new(theme))
    } else {
        environment.begin_session()
    }
    .unwrap();
    family::prepare(parsed, options, session).unwrap()
}

fn geometry(artifact: &FamilyRenderArtifact<'_>) -> StateDiagramLayout {
    serde_json::from_value(
        artifact.layout_geometry_json().unwrap()["layout"]["StateDiagramV2"].clone(),
    )
    .unwrap()
}

#[test]
fn native_concurrent_regions_pack_across_the_flow_at_natural_width() {
    let natural = LayoutOptions::headless_svg_defaults();
    let fitted = LayoutOptions::headless_svg_defaults()
        .with_container_size(200.0, 600.0)
        .with_adaptation(LayoutAdaptation::FitWidth);
    for direction in ["TB", "LR"] {
        let parsed = parse(
            "  state: {minNodeWidth: 120}\n",
            &format!("state Panel {{\n  direction {direction}\n  A\n  --\n  B\n  --\n  C\n}}\n"),
        );
        let layout = geometry(&prepare(&parsed, &natural, true));
        let panel = layout
            .clusters
            .iter()
            .find(|group| group.id == "Panel")
            .unwrap();
        let regions: Vec<_> = layout
            .clusters
            .iter()
            .filter(|group| group.id != "Panel")
            .collect();
        assert_eq!(panel.effective_dir, direction);
        assert_eq!(regions.len(), 3);
        assert!(regions.iter().all(|region| region.padding == 8.0));
        for pair in regions.windows(2) {
            let [first, next] = [pair[0], pair[1]];
            if direction == "TB" {
                assert!(first.x + first.width / 2.0 < next.x - next.width / 2.0);
                assert!((first.y - next.y).abs() < 1e-6);
            } else {
                assert!(first.y + first.height / 2.0 < next.y - next.height / 2.0);
                assert!((first.x - next.x).abs() < 1e-6);
            }
        }

        if direction == "TB" {
            // A narrow fit stacks these equal-width regions in one column.
            let fitted_layout = geometry(&prepare(&parsed, &fitted, true));
            let fitted_regions: Vec<_> = fitted_layout
                .clusters
                .iter()
                .filter(|group| group.id != "Panel")
                .collect();
            assert!(
                fitted_regions
                    .windows(2)
                    .all(|pair| { (pair[0].x - pair[1].x).abs() < 1e-6 && pair[0].y < pair[1].y })
            );

            // Classic aspect-targeted skyline packing wraps them onto multiple rows rather than
            // keeping the single cross-flow strip used by native themes (with `regions::stretch`
            // extending the lone second-column region to the container's bottom edge).
            let classic_layout = geometry(&prepare(&parsed, &natural, false));
            let classic_regions: Vec<_> = classic_layout
                .clusters
                .iter()
                .filter(|group| group.id != "Panel")
                .collect();
            assert_eq!(classic_regions.len(), 3);
            let top = |r: &&crate::model::LayoutCluster| r.y - r.height / 2.0;
            let bottom = |r: &&crate::model::LayoutCluster| r.y + r.height / 2.0;
            assert!((top(&classic_regions[0]) - top(&classic_regions[1])).abs() < 1e-6);
            assert!(
                classic_regions[0].x + classic_regions[0].width / 2.0
                    < classic_regions[1].x - classic_regions[1].width / 2.0
            );
            assert!((classic_regions[0].x - classic_regions[2].x).abs() < 1e-6);
            assert!(bottom(&classic_regions[0]) <= top(&classic_regions[2]) + 1e-6);
        }
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn native_concurrent_regions_capture_and_replay_preview_frames() {
    let parsed = parse(
        "  state: {minNodeWidth: 120}\n",
        "state Panel {\n  B --> A\n  --\n  D --> C\n}\n",
    );
    let options = LayoutOptions::headless_svg_defaults().with_shoal_layout_frame(None);
    let render = |options: &LayoutOptions| {
        prepare(&parsed, options, true)
            .render_svg(&Default::default(), &Default::default())
            .unwrap()
    };
    let first = render(&options);
    let frame = first.shoal_layout_frame().unwrap();
    assert_eq!(frame.family, "state");
    assert_eq!(frame.nodes.len(), 4);
    assert_eq!(frame.groups.len(), 3);
    let parent = |id| frame.nodes.get(id).unwrap().parent;
    assert_eq!(parent("A"), parent("B"));
    assert_ne!(parent("A"), parent("C"));
    let json = serde_json::to_string(frame.as_ref()).unwrap();
    let positions = ["A", "B", "C", "D"].map(|id| json.find(&format!("\"{id}\":")).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    let persisted = Arc::new(serde_json::from_str::<ShoalLayoutFrame>(&json).unwrap());
    assert_eq!(persisted, frame);
    for previous in [frame, persisted] {
        let replay = render(&options.clone().with_shoal_layout_frame(Some(previous)));
        assert_eq!(replay.svg(), first.svg());
        assert_eq!(replay.shoal_layout_frame(), first.shoal_layout_frame());
    }
}

#[test]
fn native_composite_insets_respect_config_and_style() {
    for (native, config, style, inset) in [
        (false, "", "", 8.0),
        (true, "", "", 16.0),
        (true, "  state: {padding: 8}\n", "", 8.0),
        (true, "  state: {padding: 24}\n", "", 24.0),
        (
            true,
            "  state: {padding: 24}\n",
            "style Panel padding:20px\n",
            20.0,
        ),
    ] {
        let parsed = parse(config, &format!("state Panel {{\n  A\n}}\n{style}"));
        let layout = geometry(&prepare(
            &parsed,
            &LayoutOptions::headless_svg_defaults(),
            native,
        ));
        let panel = &layout.clusters[0];
        let child = layout.nodes.iter().find(|node| node.id == "A").unwrap();
        let title_bottom = panel.title_label.y + panel.title_label.height / 2.0;
        assert_eq!(panel.padding, inset);
        for gap in [
            (panel.width - child.width) / 2.0,
            panel.title_margin_top,
            child.y - child.height / 2.0 - title_bottom,
            panel.y + panel.height / 2.0 - child.y - child.height / 2.0,
        ] {
            assert!(
                (gap - inset).abs() < 1e-6,
                "expected inset {inset}, got {gap}"
            );
        }
    }

    let parsed = parse("  state: {padding: 24}\n", "A\nnote right of A: note\n");
    let layout = geometry(&prepare(
        &parsed,
        &LayoutOptions::headless_svg_defaults(),
        true,
    ));
    let wrapper = layout
        .clusters
        .iter()
        .find(|group| group.id == "A----parent")
        .unwrap();
    assert_eq!(wrapper.padding, 16.0);
    assert_eq!(wrapper.title_label.height, 0.0);
}

#[test]
fn native_composite_honors_eight_pixel_padding_from_a_direct_model() {
    let parsed = parse("  state: {padding: 24}\n", "state Panel {\n  A\n}\n");
    let options = LayoutOptions::headless_svg_defaults();
    let parsed_layout = geometry(&prepare(&parsed, &options, true));
    assert_eq!(parsed_layout.clusters[0].padding, 24.0);

    let (metadata, mut model, context) = parsed.into_parts();
    let RenderSemanticModel::State(state) = &mut model else {
        panic!("expected State model");
    };
    let panel = state
        .nodes
        .iter_mut()
        .find(|node| node.id == "Panel")
        .unwrap();
    let authored_node = serde_json::to_value(&*panel).unwrap();
    assert_eq!(authored_node["padding"].as_f64(), Some(8.0));
    *panel = serde_json::from_value(authored_node).unwrap();
    let direct = PresentationDiagram::try_from_frozen(
        metadata,
        model,
        context,
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let layout = geometry(&prepare(&direct, &options, true));
    assert_eq!(layout.clusters[0].padding, 8.0);
}

#[test]
fn native_shoal_fit_width_preserves_authored_composite_padding() {
    let fitted = LayoutOptions::headless_svg_defaults()
        .with_container_size(150.0, 600.0)
        .with_adaptation(LayoutAdaptation::FitWidth);
    let body = "state Panel {\n  A --> B\n}\n";
    let styled = parse("", &format!("{body}style Panel padding:50px\n"));
    let configured = parse("  state: {padding: 50}\n", body);
    for parsed in [styled, configured] {
        let layout = geometry(&prepare(&parsed, &fitted, true));
        let panel = layout.clusters.iter().find(|c| c.id == "Panel").unwrap();
        for node in layout.nodes.iter().filter(|n| n.id == "A" || n.id == "B") {
            let gap = (panel.width - node.width) / 2.0 - (node.x - panel.x).abs();
            assert!(gap >= 50.0 - 1e-6, "{} has {gap}px of padding", node.id);
        }
    }
}

#[test]
#[cfg(feature = "parity-svg")]
fn native_shoal_explicit_state_label_floor_sizes_rect_and_note() {
    for floor in [0, 64, 120] {
        let parsed = parse(
            &format!(
                "  htmlLabels: true\n  state: {{minNodeWidth: {floor}}}\n  flowchart: {{minNodeWidth: 200, padding: 8}}\n"
            ),
            "A\nnote right of A: N\n",
        );
        let artifact = prepare(&parsed, &LayoutOptions::headless_svg_defaults(), true);
        let layout = geometry(&artifact);
        let svg = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let svg = crate::xml_dom::Document::parse(svg.svg()).unwrap();
        assert_eq!(
            layout.nodes.iter().filter(|node| !node.is_cluster).count(),
            2
        );
        for node in layout.nodes.iter().filter(|node| !node.is_cluster) {
            let label_width = svg
                .descendants()
                .find(|element| element.attribute("data-id") == Some(node.id.as_str()))
                .unwrap()
                .descendants()
                .find(|element| element.has_tag_name("foreignObject"))
                .unwrap()
                .attribute("width")
                .unwrap()
                .parse::<f64>()
                .unwrap();
            if floor == 0 {
                assert!(label_width > 0.0 && label_width < 64.0);
            } else {
                assert_eq!(label_width, f64::from(floor));
            }
            assert!((node.width - label_width - 16.0).abs() < 1e-6);
        }
    }
}
