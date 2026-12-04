use super::*;
use std::io::Cursor;
use usvg::merman_builder::{
    BuildError, Builder, Command, GroupSpec, Limits, Marker, MarkerOrient, MarkerPart, PathPaint,
    Shape, SolidFill, SolidStroke, TextRun, TextStyle, Viewport,
};
use usvg::{Color, FillRule, Opacity, Rect};

const SVG: &str = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" id="example" width="120" height="64" viewBox="-10 -8 120 64">"#,
    r#"<title>Direct tree</title><rect x="-10" y="-8" width="120" height="64" fill="white"/>"#,
    r#"<defs><clipPath id="window"><rect x="0" y="0" width="36" height="16"/></clipPath>"#,
    r#"<marker id="arrow" markerWidth="12" markerHeight="12" refX="5" refY="0" orient="auto-start-reverse" markerUnits="strokeWidth" overflow="visible">"#,
    r#"<path d="M0 -2 L5 0 L0 2 Z" fill="black"/></marker></defs>"#,
    r##"<g clip-path="url(#window)"><rect x="-6" y="4" width="50" height="7" fill="black"/></g>"##,
    r##"<path d="M12 25 Q45 15 78 25" fill="none" stroke="black" stroke-width="2" marker-start="url(#arrow)" marker-end="url(#arrow)"/>"##,
    r#"<text x="39" y="44" dy="2" font-family="Cousine" font-size="13px" font-style="normal" text-anchor="middle" dominant-baseline="alphabetic" alignment-baseline="alphabetic" textLength="62" lengthAdjust="spacingAndGlyphs">Alpha &amp; Beta</text></svg>"#,
);

fn solid(color: Color) -> SolidFill {
    SolidFill {
        color,
        opacity: Opacity::ONE,
        rule: FillRule::NonZero,
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::from_xywh(x, y, width, height).unwrap()
}

fn paint(builder: &mut Builder<'_>) -> std::result::Result<(), BuildError> {
    let black = solid(Color::black());
    let fill = PathPaint {
        fill: Some(black),
        stroke: None,
    };
    builder.group(
        GroupSpec {
            clip: Some(rect(0.0, 0.0, 36.0, 16.0)),
            ..GroupSpec::default()
        },
        |builder| {
            builder.shape(
                Shape::Rect {
                    bounds: rect(-6.0, 4.0, 50.0, 7.0),
                    radii: [0.0; 2],
                },
                fill,
            )
        },
    )?;
    let parts = [MarkerPart {
        shape: Shape::Path(&[
            Command::MoveTo([0.0, -2.0]),
            Command::LineTo([5.0, 0.0]),
            Command::LineTo([0.0, 2.0]),
            Command::Close,
        ]),
        paint: fill,
    }];
    let marker = Marker {
        size: usvg::Size::from_wh(12.0, 12.0).unwrap(),
        view_box: None,
        reference: [5.0, 0.0],
        scale_with_stroke: true,
        orient: MarkerOrient::AutoStartReverse,
        overflow_visible: true,
        parts: &parts,
    };
    builder.path(
        &[
            Command::MoveTo([12.0, 25.0]),
            Command::QuadTo([45.0, 15.0], [78.0, 25.0]),
        ],
        PathPaint {
            fill: None,
            stroke: Some(SolidStroke {
                color: Color::black(),
                opacity: Opacity::ONE,
                width: usvg::StrokeWidth::new(2.0).unwrap(),
                cap: usvg::LineCap::Butt,
                join: usvg::LineJoin::Miter,
                miter_limit: usvg::StrokeMiterlimit::default(),
                dashes: &[],
                dash_offset: 0.0,
            }),
        },
        2.0,
        Some(marker),
        Some(marker),
    )?;
    builder.text(
        TextStyle {
            families: &[usvg::FontFamily::Named("Cousine".to_owned())],
            size: 13.0,
            weight: None,
            style: usvg::FontStyle::Normal,
            anchor: usvg::TextAnchor::Middle,
            baseline: usvg::DominantBaseline::Alphabetic,
            alignment: usvg::AlignmentBaseline::Alphabetic,
            fill: black,
            text_length: Some(62.0),
        },
        [TextRun {
            text: "Alpha & Beta",
            position: [39.0, 44.0],
            dy: 2.0,
        }],
    )
}

fn scene(svg: &ResvgCompatibleSvg) -> DirectPaintScene<'_> {
    DirectPaintScene {
        viewport: Viewport {
            size: usvg::Size::from_wh(120.0, 64.0).unwrap(),
            view_box: rect(-10.0, -8.0, 120.0, 64.0).to_non_zero_rect().unwrap(),
            canvas: Some(solid(Color::new_rgb(255, 255, 255))),
        },
        root_id: Some("example"),
        title: Some("Direct tree"),
        description: None,
        has_text: true,
        font_catalog: svg.font_catalog(),
        font_source_policy: svg.font_source_policy(),
        limits: Limits::default(),
    }
}

fn seal(source: &str) -> ResvgCompatibleSvg {
    let environment = merman_render::environment::RenderEnvironment::deterministic();
    let session = environment.begin_session().unwrap();
    merman_render::svg::finalize_resvg_svg(source, &session).unwrap()
}

fn fonts() -> NativeFontContext {
    NativeFontContext::from_font_bytes(
        [include_bytes!("../../tests/fonts/Cousine-Regular.ttf").to_vec()],
        NativeFontLimits::default(),
        &OperationControl::new(),
    )
    .unwrap()
}

fn decode_png(bytes: &[u8]) -> (png::OutputInfo, Vec<u8>) {
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    (info, pixels)
}

#[test]
fn direct_export_png_matches_sealed_svg_with_clip_and_endpoint_markers() {
    let svg = seal(SVG);
    let options = RasterOptions::default().with_font_context(fonts());
    let (direct, report) =
        prepare_direct_raster_controlled(&scene(&svg), &options, OperationControl::new(), paint)
            .unwrap()
            .encode_png_with_report()
            .unwrap();
    let (legacy, legacy_report) = prepare_raster(&svg, &options)
        .unwrap()
        .encode_png_with_report()
        .unwrap();
    assert_eq!(report.tree_source, ExportTreeSource::DirectPaint);
    assert_eq!(legacy_report.tree_source, ExportTreeSource::SealedSvg);
    let (info, pixels) = decode_png(&direct);
    assert_eq!((info.width, info.height), (120, 64));
    assert_eq!(pixels, decode_png(&legacy).1);
    let red = |x: usize, y: usize| pixels[(y * 120 + x) * 4];
    assert_eq!(red(5, 15), 255, "clipped ink must not escape the window");
    assert_eq!(red(15, 15), 0, "ink inside the clip must survive");
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] == 0)
            .count()
            > 300
    );
}

#[test]
fn direct_export_pdf_keeps_selectable_text() {
    let svg = seal(SVG);
    let options = PdfOptions::default().with_font_context(fonts());
    let (bytes, report) =
        prepare_direct_pdf_controlled(&scene(&svg), &options, OperationControl::new(), paint)
            .unwrap()
            .encode_with_report()
            .unwrap();
    assert_eq!(report.tree_source, ExportTreeSource::DirectPaint);
    assert_eq!(
        prepare_pdf(&svg, &options).unwrap().report().tree_source,
        ExportTreeSource::SealedSvg
    );
    assert!(bytes.starts_with(b"%PDF-"));
    for token in [b"/ToUnicode".as_slice(), b"/Font", b"/Contents", b"stream"] {
        assert!(bytes.windows(token.len()).any(|window| window == token));
    }
}

#[test]
fn direct_export_outlined_svg_keeps_clips_marker_geometry_and_no_text() {
    let svg = seal(SVG);
    let font_context = fonts();
    let options = OutlinedSvgOptions::default().with_font_context(font_context.clone());
    let (direct, report) = prepare_direct_outlined_svg_controlled(
        &scene(&svg),
        &options,
        None,
        OperationControl::new(),
        paint,
    )
    .unwrap()
    .encode_with_report()
    .unwrap();
    let (legacy, legacy_report) =
        prepare_outlined_svg_controlled(&svg, &options, OperationControl::new())
            .unwrap()
            .encode_with_report()
            .unwrap();
    assert_eq!(report.tree_source, ExportTreeSource::DirectPaint);
    assert_eq!(legacy_report.tree_source, ExportTreeSource::SealedSvg);
    let doc = usvg::roxmltree::Document::parse(&direct).unwrap();
    assert_eq!(doc.root_element().attribute("id"), Some("example"));
    assert!(!doc.descendants().any(|node| node.has_tag_name("text")));
    assert!(
        doc.descendants()
            .any(|node| node.has_tag_name(("http://www.w3.org/2000/svg", "clipPath")))
    );
    assert_eq!(
        doc.descendants()
            .filter(|node| node.tag_name().name() == "path")
            .count(),
        7,
        "canvas, clip, clipped paint, shaft, two markers and one glyph outline",
    );
    let raster_options = RasterOptions::default().with_font_context(font_context);
    let direct_png = svg_to_png(&seal(&direct), &raster_options).unwrap();
    let legacy_png = svg_to_png(&seal(&legacy), &raster_options).unwrap();
    assert_eq!(decode_png(&direct_png).1, decode_png(&legacy_png).1);
}

#[cfg(feature = "jpeg")]
#[test]
fn direct_export_jpeg_uses_the_same_painter() {
    let svg = seal(SVG);
    let options = RasterOptions::default().with_font_context(fonts());
    let (bytes, report) =
        prepare_direct_raster_controlled(&scene(&svg), &options, OperationControl::new(), paint)
            .unwrap()
            .encode_jpeg_with_report()
            .unwrap();
    assert_eq!(report.tree_source, ExportTreeSource::DirectPaint);
    assert!(bytes.starts_with(&[0xff, 0xd8]));
    assert_eq!(bytes, svg_to_jpeg(&svg, &options).unwrap());
}

#[test]
fn direct_export_limit_and_cancellation_fail_without_falling_back() {
    let svg = seal(SVG);
    let mut scene = scene(&svg);
    scene.limits.max_path_segments = 5;
    let options = RasterOptions::default().with_font_context(fonts());
    assert!(matches!(
        prepare_direct_raster_controlled(&scene, &options, OperationControl::new(), paint),
        Err(ExportError::SvgParse(message)) if message.contains("construction limit")
    ));
    let control = OperationControl::new();
    let cancel = control.clone();
    assert!(matches!(
        prepare_direct_raster_controlled(&scene, &options, control, move |builder| {
            cancel.cancel();
            paint(builder)
        }),
        Err(ExportError::Cancelled(_))
    ));
}
