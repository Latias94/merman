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
            document.descendants().any(|node| {
                node.has_tag_name("path")
                    && node
                        .ancestors()
                        .find_map(|ancestor| ancestor.attribute("fill"))
                        == Some("#FF0000")
            }),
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
fn fallback_only_replaces_failed_formulas_in_mixed_labels() {
    use merman::RenderError;
    use merman::draw_list::{DrawItem, DrawRole};
    use merman::svg::{NativeMathFallbackPolicy, SvgPipeline};

    let renderer = Renderer::new();
    for (source, role) in [
        (
            flowchart(r#"A["Valid $$x^2$$ and broken $$\frac{1}{$$ end"] --> B"#),
            DrawRole::Node,
        ),
        (
            sequence(r"A->>B: Valid $$x^2$$ and broken $$\frac{1}{$$ end"),
            DrawRole::EdgeLabel,
        ),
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
            prose.contains("Valid")
                && prose.contains("and broken")
                && prose.contains("end")
                && !prose.contains("$$"),
            "{prose}"
        );
        for (draw, policy) in [
            (fallback, NativeMathFallbackPolicy::FallbackToSourceText),
            (dropped, NativeMathFallbackPolicy::Drop),
        ] {
            assert!(draw.groups().iter().filter(|group| group.role == role).flat_map(|group| &group.items)
                .any(|item| matches!(item, DrawItem::Path(path) if path.paint.fill.is_some() && path.commands.len() > 6)));
            for pipeline in [
                SvgPipeline::parity(),
                SvgPipeline::readable(),
                SvgPipeline::resvg_safe(),
            ] {
                let svg = renderer
                    .render_svg_with(
                        &source,
                        SvgRequest::default()
                            .with_output_profile(SvgOutputProfile::NativeCompact)
                            .with_pipeline(pipeline.with_native_math_fallback(policy)),
                        OperationControl::new(),
                    )
                    .unwrap();
                assert_eq!(
                    svg.svg().contains(r"$$\frac{1}{$$"),
                    policy == NativeMathFallbackPolicy::FallbackToSourceText
                );
                assert!(!svg.svg().contains("$$x^2$$"));
                let xml = roxmltree::Document::parse(svg.svg()).unwrap();
                assert!(
                    xml.descendants()
                        .filter(|node| matches!(
                            node.attribute("data-scene-role"),
                            Some("node" | "edge-label")
                        ))
                        .flat_map(|group| group.children())
                        .any(|node| node.has_tag_name("path")
                            && node.attribute("d").is_some_and(|data| data.len() > 80))
                );
            }
        }
    }
}

#[cfg(feature = "math")]
const MATRIX: &str = r"$$\begin{pmatrix} a \\ b \\ c \\ d \end{pmatrix}$$";

#[cfg(feature = "math")]
fn math_ink(items: &[merman::draw_list::DrawItem]) -> Vec<[f64; 2]> {
    use merman::draw_list::{DrawItem, DrawPathCommand};

    items
        .iter()
        .filter_map(|item| match item {
            DrawItem::Path(path) if path.paint.fill.is_some() && path.commands.len() > 6 => {
                Some(path)
            }
            _ => None,
        })
        .flat_map(|path| {
            path.commands.iter().filter_map(|command| match *command {
                DrawPathCommand::MoveTo { end }
                | DrawPathCommand::LineTo { end }
                | DrawPathCommand::QuadTo { end, .. }
                | DrawPathCommand::CubicTo { end, .. }
                | DrawPathCommand::ArcTo { end, .. } => Some(end),
                DrawPathCommand::Close => None,
            })
        })
        .collect()
}

#[cfg(feature = "math")]
#[test]
fn flowchart_tall_math_fits_its_node_box() {
    use merman::draw_list::{DrawItem, DrawRole};

    let renderer = Renderer::new();
    let source = flowchart(&format!(r#"A["{MATRIX}"] --> B[end]"#));
    let draw = renderer.render_draw_list(&source).unwrap();
    let math_group = draw
        .groups()
        .iter()
        .filter(|group| group.role == DrawRole::Node)
        .find(|group| !math_ink(&group.items).is_empty())
        .unwrap();
    let box_bounds = math_group
        .items
        .iter()
        .find_map(|item| match item {
            DrawItem::Rect { bounds, .. } => Some(bounds),
            _ => None,
        })
        .unwrap();
    assert!(box_bounds.height > 60.0, "{box_bounds:?}");
    for [x, y] in math_ink(&math_group.items) {
        assert!(
            x >= box_bounds.x && x <= box_bounds.x + box_bounds.width,
            "{x}: {box_bounds:?}"
        );
        assert!(
            y >= box_bounds.y && y <= box_bounds.y + box_bounds.height,
            "{y}: {box_bounds:?}"
        );
    }
    let svg = compact(&renderer, &source).unwrap();
    let xml = roxmltree::Document::parse(svg.svg()).unwrap();
    assert!(
        xml.descendants()
            .filter(|node| node.attribute("data-scene-role") == Some("node"))
            .flat_map(|group| group.children())
            .any(|node| node.has_tag_name("rect")
                && node
                    .attribute("height")
                    .is_some_and(|height| height.parse::<f64>().unwrap() == box_bounds.height))
    );
}

#[cfg(all(feature = "math", feature = "layout-shoal"))]
#[test]
fn flowchart_tall_math_caption_fits_the_transparent_shaft_cutout() {
    use merman::draw_list::{DrawItem, DrawRole};
    use merman::theme::{Color, ThemeCompiler, ThemeSelection};

    let source = flowchart(&format!(r#"A -->|"Area: {MATRIX}"| B"#)).replacen(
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
    let ink = draw
        .groups()
        .iter()
        .filter(|group| group.role == DrawRole::EdgeLabel)
        .flat_map(|group| math_ink(&group.items))
        .collect::<Vec<_>>();
    assert!(!ink.is_empty());
    let ink_height = ink
        .iter()
        .map(|point| point[1])
        .fold(f64::NEG_INFINITY, f64::max)
        - ink
            .iter()
            .map(|point| point[1])
            .fold(f64::INFINITY, f64::min);
    assert!(ink_height > 50.0, "{ink_height}");
    assert!(draw.groups().iter().flat_map(|group| &group.items).any(|item| {
        matches!(item, DrawItem::WindowedPath { window, .. } if window.cutouts.iter().any(|cutout|
            ink.iter().all(|&[x, y]| x >= cutout.min[0] && x <= cutout.max[0] && y >= cutout.min[1] && y <= cutout.max[1])))
    }));
}

#[cfg(feature = "math")]
#[test]
fn formula_viewport_clips_only_overflowing_ink_in_both_outputs() {
    use merman::draw_list::{DrawItem, DrawRole};

    let renderer = Renderer::new();
    for (formula, clips) in [
        (r"\mathllap{A}x", true),
        (r"x\mathrlap{A}", true),
        (r"\rule{1em}{1em}", false),
    ] {
        let label = format!("$${formula}$$");
        for (source, role) in [
            (flowchart(&format!(r#"A["{label}"]"#)), DrawRole::Node),
            (sequence(&format!("A->>B: {label}")), DrawRole::EdgeLabel),
        ] {
            let draw = renderer.render_draw_list(&source).unwrap();
            let clipped = draw
                .groups()
                .iter()
                .filter(|group| group.role == role)
                .filter_map(|group| {
                    group
                        .effects
                        .and_then(|effects| effects.clip)
                        .map(|clip| (group, clip))
                })
                .collect::<Vec<_>>();
            assert_eq!(clipped.len(), usize::from(clips), "{source}");
            let svg = compact(&renderer, &source).unwrap();
            let xml = roxmltree::Document::parse(svg.svg()).unwrap();
            let svg_clips = xml
                .descendants()
                .filter(|node| node.has_tag_name("clipPath"))
                .collect::<Vec<_>>();
            assert_eq!(svg_clips.len(), usize::from(clips), "{source}");
            if let Some((group, clip)) = clipped.first() {
                assert!(
                    group
                        .items
                        .iter()
                        .any(|item| matches!(item, DrawItem::Path(_)))
                );
                let rect = svg_clips[0].first_element_child().unwrap();
                assert_eq!(
                    ["x", "y", "width", "height"].map(|attr| rect
                        .attribute(attr)
                        .unwrap()
                        .parse::<f64>()
                        .unwrap()),
                    [clip.x, clip.y, clip.width, clip.height]
                );
            }
        }
    }
}

#[cfg(feature = "math")]
#[test]
fn mixed_flowchart_prose_keeps_its_resolved_font_and_paint() {
    use merman::draw_list::{DrawFontFamily, DrawFontStyle, DrawGenericFontFamily, DrawItem};

    let renderer = Renderer::new();
    let source = flowchart(
        r#"A["<span style='font-family:monospace;font-weight:600;font-size:20px;font-style:oblique;color:#123456'>Wide</span> $$x^2$$"]"#,
    );
    let draw = renderer.render_draw_list(&source).unwrap();
    let prose = draw
        .groups()
        .iter()
        .flat_map(|group| &group.items)
        .find_map(|item| match item {
            DrawItem::Text(text) if text.text.trim() == "Wide" => Some(text),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        prose.style.families,
        [DrawFontFamily::Generic(DrawGenericFontFamily::Monospace)]
    );
    assert_eq!(prose.style.style, DrawFontStyle::Oblique);
    assert_eq!(prose.style.size, 20.0);
    assert_eq!(prose.style.weight, Some(600));
    assert_eq!(
        [
            prose.style.fill.red,
            prose.style.fill.green,
            prose.style.fill.blue
        ],
        [18.0, 52.0, 86.0]
    );
    let svg = compact(&renderer, &source).unwrap();
    let xml = roxmltree::Document::parse(svg.svg()).unwrap();
    let text = xml
        .descendants()
        .find(|node| {
            node.has_tag_name("text") && node.text().is_some_and(|text| text.trim() == "Wide")
        })
        .unwrap();
    assert_eq!(text.attribute("font-family"), Some("monospace"));
    assert_eq!(text.attribute("font-style"), Some("oblique"));
    assert_eq!(text.attribute("font-weight"), Some("600"));
    assert_eq!(text.attribute("fill"), Some("#123456"));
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

    let source = flowchart(r#"A["$$x^2$$"]"#).replace("htmlLabels: false", "htmlLabels: true");
    let svg_flow = renderer.render_svg(&source).unwrap();
    assert!(svg_flow.svg().contains("foreignObject"));
    assert!(svg_flow.svg().contains("data-merman-prepared-math-native"));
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
