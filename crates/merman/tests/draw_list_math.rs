#![cfg(all(
    feature = "native-compact",
    feature = "diagram-flowchart",
    feature = "diagram-sequence",
    feature = "layout-dagre"
))]

use merman::svg::SvgOutputProfile;
use merman::{OperationControl, Renderer, SvgRequest};

fn flowchart(body: &str) -> String {
    format!(
        "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\n{body}"
    )
}

fn sequence(body: &str) -> String {
    format!("---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\n{body}")
}

fn compact(renderer: &Renderer, source: &str) -> Result<merman::SvgOutput, merman::RenderError> {
    renderer.render_svg_with(
        source,
        SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact),
        OperationControl::new(),
    )
}

#[cfg(feature = "math")]
#[test]
fn math_is_typed_in_all_supported_labels_and_survives_marker_expansion() {
    use merman::draw_list::{DrawItem, DrawRole};

    let renderer = Renderer::new();
    for (source, roles) in [
        (
            flowchart(concat!(
                "subgraph group[\"$$x^2$$\"]\n",
                "A[\"Area: $$\\color{red}{\\frac{1}{\\sqrt{x}}}$$\"]\n",
                "end\nA -->|$$y^2$$| B[End]",
            )),
            vec![DrawRole::Node, DrawRole::EdgeLabel, DrawRole::Cluster],
        ),
        (
            sequence(concat!(
                "participant A as $$x^2$$\nparticipant B\n",
                "loop $$z^2$$\nA->>B: Area: $$\\color{red}{\\frac{1}{\\sqrt{x}}}$$\n",
                "Note over A,B: $$y^2$$\nend",
            )),
            vec![
                DrawRole::Node,
                DrawRole::EdgeLabel,
                DrawRole::Note,
                DrawRole::Cluster,
            ],
        ),
    ] {
        let output = compact(&renderer, &source).unwrap();
        let svg = output.svg();
        let document = roxmltree::Document::parse(svg).unwrap();
        assert!(
            !svg.contains("foreignObject") && !svg.contains("$$"),
            "{svg}"
        );
        assert!(
            document.descendants().any(|node| node.has_tag_name("text")
                && node.text().is_some_and(|text| text.contains("Area:"))),
            "{svg}"
        );
        assert!(
            document
                .descendants()
                .any(|node| node.has_tag_name("path") && node.attribute("fill") == Some("#FF0000")),
            "missing explicit red glyphs for {source}"
        );
        for expand in [false, true] {
            let request = renderer
                .default_draw_list_request()
                .with_expand_markers(expand);
            let draw = renderer
                .render_draw_list_with(&source, request, OperationControl::new())
                .unwrap();
            assert_eq!(draw.markers().is_empty(), expand);
            for role in &roles {
                assert!(draw.groups().iter().filter(|group| group.role == *role).flat_map(|group| &group.items).any(|item| {
                    matches!(item, DrawItem::Path(path) if path.paint.fill.is_some() && path.commands.len() > 6)
                }), "missing glyph outlines in {role:?} for {source}");
            }
        }
    }
}

#[cfg(feature = "math")]
#[test]
fn fallback_preserves_prose_and_layout_for_declined_formulas() {
    use merman::RenderError;
    use merman::svg::NativeMathFallbackPolicy;
    use merman_render::environment::RenderEnvironment;
    use merman_render::svg::{SvgDebugOptions, SvgGeneration, SvgRenderOptions};

    let renderer = Renderer::new();
    for source in [
        flowchart(r#"A["Before $$\frac{1}{$$ after"] --> B"#),
        sequence(r"A->>B: Before $$\frac{1}{$$ after"),
    ] {
        let strict_svg = compact(&renderer, &source);
        assert!(
            matches!(
                strict_svg,
                Err(RenderError::Svg(
                    merman_render::Error::UnsupportedSvgOutputProfile {
                        reason: "math-label",
                        ..
                    }
                ))
            ),
            "{source}: {strict_svg:?}"
        );
        let draw = |policy| {
            renderer.render_draw_list_with(
                &source,
                renderer
                    .default_draw_list_request()
                    .with_native_math_fallback(policy),
                OperationControl::new(),
            )
        };
        assert!(matches!(
            draw(NativeMathFallbackPolicy::Strict),
            Err(RenderError::Svg(
                merman_render::Error::UnsupportedSvgOutputProfile {
                    reason: "math-label",
                    ..
                }
            ))
        ));
        let fallback = draw(NativeMathFallbackPolicy::FallbackToSourceText).unwrap();
        let dropped = draw(NativeMathFallbackPolicy::Drop).unwrap();
        assert_eq!(fallback.viewport(), dropped.viewport());
        let texts = |draw: &merman::DrawList| {
            draw.groups()
                .iter()
                .flat_map(|group| &group.items)
                .filter_map(|item| match item {
                    merman::draw_list::DrawItem::Text(text) => Some(text.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert!(texts(&fallback).contains(r"$$\frac{1}{$$"));
        let prose = texts(&dropped);
        assert!(
            prose.contains("Before") && prose.contains("after") && !prose.contains("$$"),
            "{prose}"
        );

        let parsed = merman::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, merman::ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let svg = |policy| {
            let session = RenderEnvironment::deterministic()
                .begin_session()
                .unwrap()
                .with_native_math_fallback(policy);
            merman_render::family::prepare(
                &parsed,
                &merman_render::LayoutOptions::default(),
                session,
            )
            .unwrap()
            .render_svg_for_target(
                &SvgRenderOptions::default(),
                &SvgDebugOptions::default(),
                None,
                SvgGeneration::Full,
                SvgOutputProfile::NativeCompact,
            )
            .unwrap()
        };
        let fallback_svg = svg(NativeMathFallbackPolicy::FallbackToSourceText);
        let dropped_svg = svg(NativeMathFallbackPolicy::Drop);
        assert!(fallback_svg.svg().contains(r"$$\frac{1}{$$"));
        assert!(!dropped_svg.svg().contains("$$"));
        assert!(dropped_svg.svg().contains("Before") && dropped_svg.svg().contains("after"));
        let fallback_xml = roxmltree::Document::parse(fallback_svg.svg()).unwrap();
        let dropped_xml = roxmltree::Document::parse(dropped_svg.svg()).unwrap();
        assert_eq!(
            fallback_xml.root_element().attribute("viewBox"),
            dropped_xml.root_element().attribute("viewBox"),
        );
    }
}

#[cfg(all(feature = "math", feature = "layout-shoal"))]
#[test]
fn flowchart_math_caption_keeps_the_transparent_shaft_cutout() {
    use merman::draw_list::DrawItem;
    use merman::theme::{Color, ThemeCompiler, ThemeSelection};

    let source = flowchart(r#"A -->|"Area: $$\frac{1}{x}$$"| B"#).replacen(
        "layout: dagre",
        "layout: shoal",
        1,
    );
    let theme = ThemeSelection::compiled(
        ThemeCompiler::new()
            .compile_json(
                br#"{"schema_version":2,"extends":"monograph","form":{"edge_label_bg":"transparent"}}"#,
                None,
            )
            .unwrap(),
    );
    let renderer = Renderer::new();
    let svg = renderer
        .render_svg_with(
            &source,
            SvgRequest::default()
                .with_output_profile(SvgOutputProfile::NativeCompact)
                .with_native_theme(theme.clone())
                .with_background(Color::TRANSPARENT),
            OperationControl::new(),
        )
        .unwrap();
    assert!(svg.svg().contains("clip-path="));
    let draw = renderer
        .render_draw_list_with(
            &source,
            renderer
                .default_draw_list_request()
                .with_native_theme(theme)
                .with_background(Color::TRANSPARENT)
                .with_expand_markers(true),
            OperationControl::new(),
        )
        .unwrap();
    assert!(
        draw.groups()
            .iter()
            .flat_map(|group| &group.items)
            .any(|item| {
                matches!(item, DrawItem::WindowedPath { window, .. } if !window.cutouts.is_empty())
            })
    );
}

#[cfg(feature = "math")]
#[test]
fn math_obeys_operation_cancellation_and_layout_work_ceiling() {
    use merman::RenderError;
    use merman::svg::{RenderResourcePolicy, ResourceLimitId};

    let renderer = Renderer::new();
    let source = sequence(r"A->>B: Area: $$\sqrt{\frac{123456789}{987654321}}$$");
    let cancelled = OperationControl::new();
    cancelled.cancel();
    assert!(matches!(
        renderer.render_draw_list_with(&source, renderer.default_draw_list_request(), cancelled),
        Err(RenderError::Cancelled(_)),
    ));
    let mut request = renderer.default_draw_list_request();
    request.environment = request.environment.with_resource_policy(
        RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap(),
    );
    assert!(matches!(
        renderer.render_draw_list_with(&source, request, OperationControl::new()),
        Err(RenderError::ResourceLimitExceeded(error)) if error.id == "max_layout_work_units",
    ));
}

#[cfg(feature = "math")]
#[test]
fn parity_keeps_the_original_math_carriers() {
    let renderer = Renderer::new();
    let svg_flow = renderer
        .render_svg(&flowchart(r#"A["Area: $$x^2$$"]"#))
        .unwrap();
    assert!(svg_flow.svg().contains("$$x^2$$"));
    let svg_seq = renderer
        .render_svg(&sequence(r"A->>B: Area: $$x^2$$"))
        .unwrap();
    assert!(svg_seq.svg().contains("foreignObject"));
    assert!(svg_seq.svg().contains("data-merman-prepared-math-native"));
}

#[cfg(not(feature = "math"))]
#[test]
fn math_disabled_still_applies_the_existing_capability_gate() {
    let renderer = Renderer::new();
    for source in [flowchart(r#"A["$$x$$"]"#), sequence(r"A->>B: $$x$$")] {
        let error = compact(&renderer, &source).unwrap_err().to_string();
        assert!(error.to_lowercase().contains("math"), "{error}");
        let error = renderer.render_draw_list(&source).unwrap_err().to_string();
        assert!(error.to_lowercase().contains("math"), "{error}");
    }
}
