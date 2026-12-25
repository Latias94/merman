#![cfg(all(
    feature = "outlined-svg",
    feature = "native-fonts",
    feature = "diagram-er",
    feature = "layout-dagre"
))]

use merman::svg::export::{NativeFontContext, OutlinedSvgOptions};
use merman::svg::{
    RenderResourcePolicy, ResourceLimitId, SvgPipeline, SvgPipelinePreset, SvgRenderOptions,
};
use merman::{
    OperationControl, OutlinedSvgRequest, RenderError, RenderOutput, RenderRequest, Renderer,
    SvgEnvironment, SvgRequest, TargetAdmissionReason, TargetAdmissionStatus,
};

const ISSUE_521_ER: &str = include_str!("../../merman-render/tests/fixtures/issue_521_er.mmd");

const COUSINE: &[&[u8]] = &[
    include_bytes!("../../merman-export/assets/fonts/Cousine-Regular.ttf"),
    include_bytes!("../../merman-export/assets/fonts/Cousine-Bold.ttf"),
    include_bytes!("../../merman-export/assets/fonts/Cousine-Italic.ttf"),
];

fn cousine_context(control: &OperationControl) -> NativeFontContext {
    NativeFontContext::from_font_bytes(
        COUSINE.iter().map(|bytes| bytes.to_vec()),
        Default::default(),
        control,
    )
    .unwrap()
}

fn render_svg_with_empty_fontdb(svg: &str) -> resvg::tiny_skia::Pixmap {
    let options = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_str(svg, &options, &resolvers).unwrap();
    let size = tree.size().to_int_size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height()).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    pixmap
}

#[test]
fn outlined_svg_renderer_helpers_use_builder_defaults_and_request_overrides() {
    let control = OperationControl::new();
    let renderer = Renderer::builder()
        .with_default_layout(merman::LayoutBackend::Dagre)
        .with_native_font_context(cousine_context(&control))
        .unwrap()
        .with_svg_pipeline(SvgPipeline::resvg_safe())
        .build()
        .unwrap();
    let output = renderer.render_outlined_svg(ISSUE_521_ER).unwrap();
    assert!(output.admission().status().is_portable());
    assert!(output.svg().contains("<path"));
    assert!(!output.svg().contains("<text"));

    let request = renderer.default_outlined_svg_request();
    assert_eq!(
        request.svg.pipeline.as_ref().unwrap().preset(),
        SvgPipelinePreset::ResvgSafe
    );
    let svg = request.svg.clone().with_options(SvgRenderOptions {
        diagram_id: Some("inventory".into()),
        ..Default::default()
    });
    let request = request.with_svg(svg).with_options(OutlinedSvgOptions {
        matte: Some("#123456".into()),
        ..Default::default()
    });
    let output = renderer
        .render_outlined_svg_with(ISSUE_521_ER, request, control)
        .unwrap();
    assert!(output.admission().status().is_portable());
    let xml = roxmltree::Document::parse(output.svg()).unwrap();
    assert_eq!(xml.root_element().attribute("id"), Some("inventory"));
    assert!(
        xml.root_element()
            .children()
            .any(|node| { node.has_tag_name("rect") && node.attribute("fill") == Some("#123456") })
    );
}

#[test]
fn outlined_er_is_portable_and_renders_with_an_empty_font_database() {
    let control = OperationControl::new();
    let fonts = cousine_context(&control);
    let request = RenderRequest::outlined_svg(
        ISSUE_521_ER,
        control,
        OutlinedSvgRequest {
            options: OutlinedSvgOptions::default().with_font_context(fonts),
            ..Default::default()
        },
    );
    let RenderOutput::OutlinedSvg(Some(output)) = Renderer::new().render(request).unwrap() else {
        panic!("missing outlined SVG output");
    };
    assert_eq!(
        output.admission().artifact_kind(),
        merman::RenderArtifactKind::OutlinedSvg
    );
    assert_eq!(
        output.admission().status(),
        TargetAdmissionStatus::Portable,
        "{:?}",
        output.admission()
    );
    let svg = output.svg();
    let document = roxmltree::Document::parse(svg).unwrap();
    assert!(
        document
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .starts_with("0 0 ")
    );
    assert!(document.descendants().any(|node| node.has_tag_name("path")));
    assert!(!svg.contains("<foreignObject"));
    assert!(!svg.contains("<text"));

    let pixmap = render_svg_with_empty_fontdb(svg);
    assert!(pixmap.pixels().iter().any(|pixel| pixel.alpha() > 0));
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn outlined_text_only_diagram_emits_real_glyph_paths_with_visible_pixels() {
    let source = "flowchart LR\nA[\"Glyph Outlines 521\"]\nstyle A fill:none,stroke:none\n";
    let control = OperationControl::new();
    let fonts = cousine_context(&control);
    let request = RenderRequest::outlined_svg(
        source,
        control,
        OutlinedSvgRequest {
            options: OutlinedSvgOptions::default().with_font_context(fonts),
            ..Default::default()
        },
    );
    let RenderOutput::OutlinedSvg(Some(output)) = Renderer::new().render(request).unwrap() else {
        panic!("missing outlined SVG output");
    };
    let svg = output.svg();
    let document = roxmltree::Document::parse(svg).unwrap();
    let glyph_paths: Vec<&str> = document
        .descendants()
        .filter(|node| node.has_tag_name("path"))
        .filter_map(|node| node.attribute("d"))
        .filter(|d| d.contains('M') && (d.contains('Q') || d.contains('C')))
        .collect();
    let glyph_subpaths: usize = glyph_paths
        .iter()
        .map(|d| d.split_whitespace().filter(|tok| *tok == "M").count())
        .sum();
    assert!(
        !glyph_paths.is_empty() && glyph_subpaths >= 15,
        "expected outlined glyph path subpaths for every visible character, found {} paths / {} subpaths: {svg}",
        glyph_paths.len(),
        glyph_subpaths
    );
    assert!(!svg.contains("<text"));
    assert!(!svg.contains("<foreignObject"));

    let pixmap = render_svg_with_empty_fontdb(svg);
    let visible_pixels = pixmap.pixels().iter().filter(|p| p.alpha() > 0).count();
    assert!(
        visible_pixels > 50,
        "expected non-transparent glyph pixels from outlined text-only diagram, got {visible_pixels}"
    );
}

#[test]
fn outlined_svg_enforces_document_max_svg_bytes_cap() {
    let control = OperationControl::new();
    let fonts = cousine_context(&control);
    let RenderOutput::Document(Some(document)) = Renderer::new()
        .render(RenderRequest::document(
            ISSUE_521_ER,
            control.clone(),
            SvgRequest {
                environment: SvgEnvironment::deterministic()
                    .with_native_font_context(fonts.clone())
                    .unwrap(),
                ..Default::default()
            },
        ))
        .unwrap()
    else {
        panic!("missing rendered document");
    };
    let sealed_len = document.svg().len();
    let full = document
        .export_outlined_svg(&OutlinedSvgOptions::default(), control.clone())
        .unwrap();
    let outlined_len = full.svg().len();
    assert!(
        outlined_len > sealed_len,
        "outlining should expand ER SVG ({sealed_len} -> {outlined_len})"
    );

    let cap = sealed_len + (outlined_len - sealed_len) / 2;
    let capped_control = OperationControl::new();
    let capped_fonts = cousine_context(&capped_control);
    let request = RenderRequest::outlined_svg(
        ISSUE_521_ER,
        capped_control,
        OutlinedSvgRequest {
            svg: SvgRequest {
                environment: SvgEnvironment::deterministic()
                    .with_resource_policy(
                        RenderResourcePolicy::interactive()
                            .with_limit(ResourceLimitId::MaxSvgBytes, cap)
                            .unwrap(),
                    )
                    .with_native_font_context(capped_fonts)
                    .unwrap(),
                ..Default::default()
            },
            options: OutlinedSvgOptions::default(),
        },
    );
    let err = Renderer::new()
        .render(request)
        .expect_err("outlined SVG exceeding document MaxSvgBytes must be rejected");
    assert!(
        matches!(err, RenderError::ResourceLimitExceeded(ref details) if details.maximum == cap as u64),
        "expected ResourceLimitExceeded(max={cap}), got {err:?}"
    );
}

#[test]
fn outlined_svg_admission_is_monotonic_with_document_portability() {
    let control = OperationControl::new();
    let fonts = cousine_context(&control);
    let RenderOutput::Document(Some(explicit_doc)) = Renderer::new()
        .render(RenderRequest::document(
            ISSUE_521_ER,
            control.clone(),
            SvgRequest {
                environment: SvgEnvironment::deterministic()
                    .with_native_font_context(fonts)
                    .unwrap(),
                ..Default::default()
            },
        ))
        .unwrap()
    else {
        panic!("missing rendered document");
    };
    assert!(
        !explicit_doc.portability().is_host_dependent(),
        "explicit fixed font bytes must not mark document portability host-dependent: {:?}",
        explicit_doc.portability()
    );
    assert!(
        !explicit_doc
            .portability()
            .reasons()
            .contains(&TargetAdmissionReason::HostDependentTextLayout)
    );
    let explicit_out = explicit_doc
        .export_outlined_svg(&OutlinedSvgOptions::default(), control)
        .unwrap();
    assert_eq!(
        explicit_out.admission().status(),
        TargetAdmissionStatus::Portable
    );

    #[cfg(feature = "system-fonts")]
    {
        use merman::svg::export::NativeFontOptions;
        let sys_control = OperationControl::new();
        let sys_fonts = NativeFontOptions::default()
            .with_system_fonts(true)
            .load(&sys_control)
            .unwrap();
        let RenderOutput::Document(Some(sys_doc)) = Renderer::new()
            .render(RenderRequest::document(
                ISSUE_521_ER,
                sys_control.clone(),
                SvgRequest {
                    environment: SvgEnvironment::deterministic()
                        .with_native_font_context(sys_fonts)
                        .unwrap(),
                    ..Default::default()
                },
            ))
            .unwrap()
        else {
            panic!("missing system-font document");
        };
        assert!(sys_doc.portability().is_host_dependent());
        assert!(
            sys_doc
                .portability()
                .reasons()
                .contains(&TargetAdmissionReason::HostDependentTextLayout)
        );
        let sys_out = sys_doc
            .export_outlined_svg(&OutlinedSvgOptions::default(), sys_control)
            .unwrap();
        assert_eq!(
            sys_out.admission().status(),
            TargetAdmissionStatus::HostDependent
        );
        assert!(
            sys_out
                .admission()
                .reasons()
                .contains(&TargetAdmissionReason::HostDependentTextLayout),
            "target admission must never erase document HostDependentTextLayout: {:?}",
            sys_out.admission()
        );
    }
}
