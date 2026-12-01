use super::StateDiagramLayout;
use crate::environment::RenderEnvironment;
use crate::family::{self, FamilyRenderArtifact};
use crate::theme::NativeTheme;
use crate::{LayoutAdaptation, LayoutOptions};
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::PresentationDiagram;
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};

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
            // A narrow fit and the classic aspect packing put these equal-width regions on rows.
            for layout in [
                geometry(&prepare(&parsed, &fitted, true)),
                geometry(&prepare(&parsed, &natural, false)),
            ] {
                let regions: Vec<_> = layout
                    .clusters
                    .iter()
                    .filter(|group| group.id != "Panel")
                    .collect();
                assert!(
                    regions.windows(2).all(|pair| {
                        (pair[0].x - pair[1].x).abs() < 1e-6 && pair[0].y < pair[1].y
                    })
                );
            }
        }
    }
}

#[test]
fn native_concurrent_regions_capture_and_replay_preview_frames() {
    let parsed = parse(
        "  state: {minNodeWidth: 120}\n",
        "state Panel {\n  A --> B\n  --\n  C --> D\n}\n",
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
    assert_eq!(frame.nodes["A"].parent, frame.nodes["B"].parent);
    assert_ne!(frame.nodes["A"].parent, frame.nodes["C"].parent);
    let replay = render(&options.with_shoal_layout_frame(Some(frame)));
    assert_eq!(replay.svg(), first.svg());
    assert_eq!(replay.shoal_layout_frame(), first.shoal_layout_frame());
}

#[test]
fn native_composite_insets_respect_config_and_style() {
    for (native, config, style, inset) in [
        (false, "", "", 8.0),
        (true, "", "", 16.0),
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
