#![cfg(feature = "parity-svg")]
#![cfg(all(feature = "svg", feature = "diagram-flowchart"))]

use merman::svg::SvgOutputProfile;
use merman::theme::{BuiltinPreset, Color, ThemeCompiler, ThemeSelection};
use merman::{OperationControl, RenderRequest, Renderer, SvgRequest};

#[test]
#[cfg(feature = "parity-svg")]
fn editable_preset_reproduces_the_canvas_and_honors_background_overrides() {
    let renderer = Renderer::new();
    let source = "flowchart LR\nA[Explore] --> B[Record]";
    let preset = BuiltinPreset::Blueprint;
    let imported = ThemeSelection::compiled(
        ThemeCompiler::new()
            .compile_json(preset.json().as_bytes(), None)
            .unwrap(),
    );
    let render = |request| {
        renderer
            .render_svg_data(RenderRequest::svg(source, OperationControl::new(), request))
            .unwrap()
            .unwrap()
    };
    let direct =
        render(SvgRequest::default().with_native_theme(ThemeSelection::preset(preset, None)));
    let request = SvgRequest::default().with_native_theme(imported);
    assert_eq!(render(request.clone()), direct);

    for (override_color, fill) in [
        (None, Some("#0E3558")),
        (Some(Color::rgb(18, 52, 86)), Some("#123456")),
        (Some(Color::TRANSPARENT), None),
    ] {
        let options = match override_color {
            Some(color) => request.clone().with_background(color),
            None => request.clone(),
        };
        let svg = render(options);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let canvas = document
            .descendants()
            .find(|node| node.attribute("class") == Some("merman-theme-canvas"));
        if let Some(expected_fill) = fill {
            let canvas = canvas.expect("native canvas group");
            assert_eq!(
                canvas
                    .first_element_child()
                    .filter(|node| node.has_tag_name("rect"))
                    .and_then(|node| node.attribute("fill")),
                Some(expected_fill)
            );
            assert!(
                canvas
                    .descendants()
                    .any(|node| node.has_tag_name("pattern"))
            );
        } else {
            // Transparent overrides suppress textures, allowing Blueprint's stepAfter edges to
            // stay on NativeCompact without emitting an empty canvas wrapper group.
            assert!(
                !document
                    .descendants()
                    .any(|node| node.has_tag_name("pattern"))
            );
            assert!(
                !document
                    .descendants()
                    .any(|node| node.has_tag_name("rect")
                        && node.attribute("fill") == Some("#0E3558"))
            );
            if let Some(canvas) = canvas {
                assert!(
                    canvas
                        .first_element_child()
                        .filter(|node| node.has_tag_name("rect"))
                        .is_none()
                );
            }
        }
    }

    // Explicit MermaidV12Parity still emits the empty merman-theme-canvas wrapper when transparent.
    let parity_transparent = render(
        request
            .with_output_profile(SvgOutputProfile::MermaidV12Parity)
            .with_background(Color::TRANSPARENT),
    );
    let parity_doc = roxmltree::Document::parse(&parity_transparent).unwrap();
    let parity_canvas = parity_doc
        .descendants()
        .find(|node| node.attribute("class") == Some("merman-theme-canvas"))
        .expect("parity transparent canvas group");
    assert!(
        parity_canvas
            .first_element_child()
            .filter(|node| node.has_tag_name("rect"))
            .is_none()
    );
    assert!(
        !parity_canvas
            .descendants()
            .any(|node| node.has_tag_name("pattern"))
    );
}

#[test]
#[cfg(feature = "parity-svg")]
fn canvas_texture_guide_combines_its_alpha_with_texture_opacity() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2,
                "extends": "studio",
                "roles": { "stroke.guide": "#12345666" },
                "appearances": { "light": { "canvas": {
                    "textures": [{ "kind": "dots", "step_px": 12, "radius_px": 1, "opacity": 0.5 }]
                } } }
            }"##,
            None,
        )
        .unwrap();
    let request = SvgRequest::default().with_native_theme(ThemeSelection::compiled(theme));
    let svg = Renderer::new()
        .render_svg_data(RenderRequest::svg(
            "flowchart LR\nA --> B",
            OperationControl::new(),
            request,
        ))
        .unwrap()
        .unwrap();
    let document = roxmltree::Document::parse(&svg).unwrap();
    let dot = document
        .descendants()
        .find(|node| {
            node.has_tag_name("circle")
                && node
                    .parent_element()
                    .is_some_and(|parent| parent.has_tag_name("pattern"))
        })
        .expect("painted canvas dot");
    assert_eq!(dot.attribute("fill"), Some("#123456"));
    assert_eq!(dot.attribute("fill-opacity"), Some("0.2"));
}
