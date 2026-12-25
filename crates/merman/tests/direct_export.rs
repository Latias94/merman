#![cfg(all(
    feature = "diagram-flowchart",
    feature = "diagram-sequence",
    feature = "layout-dagre",
    feature = "native-compact",
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    feature = "system-fonts"
))]

use merman::svg::SvgOutputProfile;
use merman::svg::export::{ExportTreeSource, RasterOptions, svg_to_png_with_report};
use merman::theme::Color;
use merman::{
    ExportPreparationStage, JpegRequest, OperationControl, OutlinedSvgRequest, PdfRequest,
    PngRequest, RasterOutput, RenderError, RenderOutput, RenderRequest, RenderTarget, Renderer,
    SvgEnvironment, SvgRequest,
};
use resvg::tiny_skia::Pixmap;

const FLOWCHART: &str = "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\n A[Alpha] --> B[Beta]\n";
const SEQUENCE: &str = "---\nconfig:\n  look: classic\n  theme: default\n  sequence:\n    diagramMarginX: 0\n    diagramMarginY: 0\n    mirrorActors: true\n---\nsequenceDiagram\n participant Client\n participant Server\n Client->>Server: Send request\n Note over Server: Plain note";

fn compact() -> SvgRequest {
    SvgRequest::default()
        .with_output_profile(SvgOutputProfile::NativeCompact)
        .with_background(Color::rgb(255, 255, 255))
}

fn png(renderer: &Renderer, source: &str, svg: SvgRequest) -> RasterOutput {
    let output = renderer
        .render(RenderRequest::png(
            source,
            OperationControl::new(),
            PngRequest::default().with_svg(svg),
        ))
        .unwrap();
    let RenderOutput::Png(Some(output)) = output else {
        panic!("expected PNG")
    };
    output
}

fn assert_pixels_match(actual: &Pixmap, expected: &Pixmap) {
    assert_eq!(
        (actual.width(), actual.height()),
        (expected.width(), expected.height())
    );
    let ink = expected
        .pixels()
        .iter()
        .filter(|pixel| pixel.red() < 230)
        .count();
    assert!(ink > 50);
    let error: usize = actual
        .data()
        .iter()
        .zip(expected.data())
        .map(|(&a, &b)| usize::from(a.abs_diff(b)))
        .sum();
    let normalized_error = error as f64 / (ink * 3 * 255) as f64;
    assert!(
        normalized_error < 0.035,
        "normalized RGB error {normalized_error} over {ink} ink pixels"
    );
}

fn assert_direct_exports(source: &str) {
    let renderer = Renderer::new();
    let png = png(&renderer, source, compact());
    assert_eq!(
        png.export_report().tree_source,
        ExportTreeSource::DirectPaint
    );
    let painted = Pixmap::decode_png(png.bytes()).unwrap();

    // Force the same scene through the public compact SVG producer and legacy terminal parser.
    let svg = renderer
        .render_svg_with(source, compact(), OperationControl::new())
        .unwrap();
    let environment = merman_render::environment::RenderEnvironment::deterministic();
    let session = environment.begin_session().unwrap();
    let sealed = merman_render::svg::finalize_resvg_svg(svg.svg(), &session).unwrap();
    let (legacy, legacy_report) =
        svg_to_png_with_report(&sealed, &RasterOptions::default()).unwrap();
    assert_eq!(legacy_report.tree_source, ExportTreeSource::SealedSvg);
    assert_pixels_match(&painted, &Pixmap::decode_png(&legacy).unwrap());

    let jpeg = renderer
        .render_jpeg_with(
            source,
            JpegRequest::default().with_svg(compact()),
            OperationControl::new(),
        )
        .unwrap();
    assert_eq!(
        jpeg.export_report().tree_source,
        ExportTreeSource::DirectPaint
    );
    assert!(jpeg.bytes().starts_with(b"\xff\xd8"));
    assert_eq!(jpeg.plan().width_px, png.plan().width_px);
    assert_eq!(jpeg.plan().height_px, png.plan().height_px);

    let pdf = renderer
        .render_pdf_with(
            source,
            PdfRequest::default().with_svg(compact()),
            OperationControl::new(),
        )
        .unwrap();
    assert_eq!(
        pdf.export_report().tree_source,
        ExportTreeSource::DirectPaint
    );
    assert!(pdf.bytes().starts_with(b"%PDF-"));
    assert!(
        pdf.bytes()
            .windows(b"/ToUnicode".len())
            .any(|window| window == b"/ToUnicode")
    );
    assert!(
        pdf.bytes()
            .windows(b"stream\n".len())
            .any(|window| window == b"stream\n")
    );

    let outlined = renderer
        .render_outlined_svg_with(
            source,
            OutlinedSvgRequest::default().with_svg(compact()),
            OperationControl::new(),
        )
        .unwrap();
    assert_eq!(
        outlined.export_report().tree_source,
        ExportTreeSource::DirectPaint
    );
    let xml = roxmltree::Document::parse(outlined.svg()).unwrap();
    assert!(xml.descendants().any(|node| node.has_tag_name("path")));
    assert!(!xml.descendants().any(|node| node.has_tag_name("text")));
    let tree = resvg::usvg::Tree::from_str(
        outlined.svg(),
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .unwrap();
    let mut pixmap = Pixmap::new(painted.width(), painted.height()).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    assert_pixels_match(&pixmap, &painted);
}

#[test]
fn direct_export_flowchart_facade() {
    assert_direct_exports(FLOWCHART);
}

#[test]
fn direct_export_sequence_facade() {
    assert_direct_exports(SEQUENCE);
}

#[test]
fn fast_defaults_reach_all_four_encoders() {
    let renderer = Renderer::builder()
        .fast_defaults()
        .with_background(Color::rgb(255, 255, 255))
        .build()
        .unwrap();
    for source in [
        "flowchart LR\nA[Alpha] --> B[Beta]",
        "sequenceDiagram\nA->>B: Hello",
    ] {
        assert_eq!(
            renderer
                .render_png(source)
                .unwrap()
                .export_report()
                .tree_source,
            ExportTreeSource::DirectPaint
        );
        assert_eq!(
            renderer
                .render_jpeg(source)
                .unwrap()
                .export_report()
                .tree_source,
            ExportTreeSource::DirectPaint
        );
        assert_eq!(
            renderer
                .render_pdf(source)
                .unwrap()
                .export_report()
                .tree_source,
            ExportTreeSource::DirectPaint
        );
        assert_eq!(
            renderer
                .render_outlined_svg(source)
                .unwrap()
                .export_report()
                .tree_source,
            ExportTreeSource::DirectPaint
        );
    }
}

#[test]
fn export_admission_observes_both_phases_and_can_cancel_before_encoding() {
    let renderer = Renderer::new();
    for (request, source) in [
        (compact(), ExportTreeSource::DirectPaint),
        (SvgRequest::default(), ExportTreeSource::SealedSvg),
    ] {
        let control = OperationControl::new();
        let artifact = renderer
            .prepare_presentation(FLOWCHART, control.clone())
            .unwrap()
            .unwrap();
        let mut stages = 0;
        let result: Result<_, RenderError> = artifact.render_encoded_with_admission(
            RenderTarget::Png(PngRequest::default().with_svg(request)),
            None,
            |stage| {
                stages += 1;
                match (stages, stage) {
                    (1, ExportPreparationStage::DirectPaint { scene_bytes, .. }) => {
                        assert_eq!(source, ExportTreeSource::DirectPaint);
                        assert!(scene_bytes > 0);
                    }
                    (1, ExportPreparationStage::SealedSvg(document)) => {
                        assert_eq!(source, ExportTreeSource::SealedSvg);
                        assert!(document.svg().starts_with("<svg"));
                    }
                    (2, ExportPreparationStage::Raster(report)) => {
                        assert_eq!(report.tree_source, source);
                        assert!(report.raster().width_px > 0);
                        control.cancel();
                    }
                    _ => panic!("unexpected export stage"),
                }
                Ok(())
            },
        );
        assert_eq!(stages, 2);
        assert!(
            matches!(result, Err(RenderError::Cancelled(cancelled)) if cancelled.reason == merman::CancelReason::Requested)
        );
    }
}

#[test]
fn direct_export_falls_back_for_trusted_theme_css_and_roughjs() {
    let css_renderer =
        Renderer::new().with_presentation_engine(merman::MermaidEngine::new().with_site_config(
            merman::SourcePresentationConfig::from_value(serde_json::json!({
                "themeCSS": ".node rect { fill: #ff0000 !important; }",
            })),
        ));
    let renderer = Renderer::new();
    let rough = FLOWCHART.replace("look: classic", "look: handDrawn");
    let compact = compact()
        .with_environment(SvgEnvironment::deterministic().with_trusted_theme_css(true))
        .with_background(Color::rgb(255, 255, 255));
    for (renderer, source) in [(&css_renderer, FLOWCHART), (&renderer, rough.as_str())] {
        let requested = png(renderer, source, compact.clone());
        assert_eq!(
            requested.export_report().tree_source,
            ExportTreeSource::SealedSvg
        );
        let parity = png(
            renderer,
            source,
            compact
                .clone()
                .with_output_profile(SvgOutputProfile::MermaidV12Parity),
        );
        assert_eq!(requested.bytes(), parity.bytes());
    }
}

#[cfg(feature = "diagram-sankey")]
#[test]
fn direct_export_falls_back_for_unadmitted_sankey_gradient() {
    let sankey =
        "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nA,B,10\nB,C,6\n";
    let renderer = Renderer::new();
    let requested = png(&renderer, sankey, compact());
    assert_eq!(
        requested.export_report().tree_source,
        ExportTreeSource::SealedSvg
    );
    let parity = png(
        &renderer,
        sankey,
        compact().with_output_profile(SvgOutputProfile::MermaidV12Parity),
    );
    assert_eq!(requested.bytes(), parity.bytes());
}

#[cfg(feature = "diagram-gantt")]
#[test]
fn direct_export_falls_back_for_gantt_unsupported_today_marker() {
    let gantt = "gantt\n dateFormat YYYY-MM-DD\n todayMarker stroke-dasharray:1 2 3\n section Work\n Alpha :a, 2026-01-01, 2d";
    let renderer = Renderer::new();
    let requested = png(&renderer, gantt, compact());
    assert_eq!(
        requested.export_report().tree_source,
        ExportTreeSource::SealedSvg
    );
    let parity = png(
        &renderer,
        gantt,
        compact().with_output_profile(SvgOutputProfile::MermaidV12Parity),
    );
    assert_eq!(requested.bytes(), parity.bytes());
}
