//! Shared per-output-target contract and independent-baseline verification helpers
//! for `PaintScene` / `DrawList v1` / `NativeCompact` / `DirectPaint` family coverage.

#[allow(unused_imports)]
use merman::svg::{SvgOutputProfile, SvgPipeline};
#[allow(unused_imports)]
use merman::theme::Color;
#[allow(unused_imports)]
use merman::{
    CancelReason, OperationControl, OperationPhase, RenderError, RenderOutput, RenderRequest,
    RenderTarget, Renderer, SvgEnvironment, SvgRequest,
};

#[cfg(feature = "native-compact")]
pub fn assert_standalone_compact_and_auto_supported(
    renderer: &Renderer,
    source: &str,
    request: SvgRequest,
) {
    let explicit = renderer
        .render_svg_with(
            source,
            request
                .clone()
                .with_output_profile(SvgOutputProfile::NativeCompact),
            OperationControl::new(),
        )
        .expect("explicit NativeCompact SVG should succeed");
    assert_eq!(explicit.output_profile(), SvgOutputProfile::NativeCompact);
    assert!(!explicit.svg().contains("<foreignObject"));

    let auto = renderer
        .render_svg_with(
            source,
            request.with_auto_output_profile(),
            OperationControl::new(),
        )
        .expect("Auto SVG should succeed");
    assert_eq!(auto.output_profile(), SvgOutputProfile::NativeCompact);
    assert_eq!(auto.svg(), explicit.svg());
}

pub fn assert_missing_rough(error: RenderError) {
    assert!(
        matches!(
            error,
            RenderError::Svg(merman::svg::RenderError::MissingCapability {
                capability: merman::svg::RenderCapability::RoughSvg,
                ..
            })
        ),
        "expected missing rough-svg, got {error:?}"
    );
}

#[cfg(feature = "native-compact")]
pub fn assert_standalone_explicit_rejects_and_auto_falls_back(
    renderer: &Renderer,
    source: &str,
    request: SvgRequest,
) {
    if !cfg!(feature = "rough-svg") && source.contains("look: handDrawn") {
        for profile in [
            None,
            Some(SvgOutputProfile::NativeCompact),
            Some(SvgOutputProfile::MermaidV12Parity),
        ] {
            let svg = match profile {
                Some(profile) => request.clone().with_output_profile(profile),
                None => request.clone().with_auto_output_profile(),
            };
            assert_missing_rough(
                renderer
                    .render_svg_with(source, svg, OperationControl::new())
                    .unwrap_err(),
            );
        }
        assert_missing_rough(
            renderer
                .render_draw_list_with(source, request.into(), OperationControl::new())
                .unwrap_err(),
        );
        return;
    }
    let err = renderer
        .render_svg_with(
            source,
            request
                .clone()
                .with_output_profile(SvgOutputProfile::NativeCompact),
            OperationControl::new(),
        )
        .expect_err("explicit NativeCompact SVG must reject unsupported feature");
    assert!(
        matches!(
            err,
            RenderError::Svg(merman::svg::RenderError::UnsupportedSvgOutputProfile { .. })
        ),
        "expected UnsupportedSvgOutputProfile, got {err:?}"
    );

    let dl_err = renderer
        .render_draw_list_with(source, request.clone().into(), OperationControl::new())
        .expect_err("DrawList must reject unsupported feature");
    assert!(
        matches!(
            dl_err,
            RenderError::Svg(merman::svg::RenderError::UnsupportedSvgOutputProfile { .. })
        ),
        "expected DrawList UnsupportedSvgOutputProfile, got {dl_err:?}"
    );

    let auto = renderer
        .render_svg_with(
            source,
            request.clone().with_auto_output_profile(),
            OperationControl::new(),
        )
        .expect("Auto SVG must fall back cleanly to MermaidV12Parity");
    assert_eq!(auto.output_profile(), SvgOutputProfile::MermaidV12Parity);

    let parity = renderer
        .render_svg_with(
            source,
            request.with_output_profile(SvgOutputProfile::MermaidV12Parity),
            OperationControl::new(),
        )
        .expect("MermaidV12Parity SVG should succeed");
    assert_eq!(auto.svg(), parity.svg());
}

#[cfg(feature = "native-compact")]
pub fn assert_rendered_document_rejects_explicit_compact(
    renderer: &Renderer,
    source: &str,
    request: SvgRequest,
) {
    let err = renderer
        .render(RenderRequest::document(
            source,
            OperationControl::new(),
            request.with_output_profile(SvgOutputProfile::NativeCompact),
        ))
        .expect_err("RenderedDocument must reject explicit NativeCompact at entry");
    assert!(
        matches!(
            err,
            RenderError::Svg(merman::svg::RenderError::UnsupportedSvgOutputProfile { .. })
        ),
        "expected UnsupportedSvgOutputProfile, got {err:?}"
    );
}

#[cfg(feature = "native-compact")]
pub fn assert_auto_preserves_untrusted_css_and_cancellation(
    renderer: &Renderer,
    source: &str,
    request: SvgRequest,
) {
    let css_renderer = Renderer::builder()
        .with_site_config(merman::MermaidConfig::from_value(serde_json::json!({
            "themeCSS": ".label { fill: red; }",
        })))
        .build()
        .expect("site config with themeCSS should build");
    let untrusted_err = css_renderer
        .render_svg_with(
            source,
            request
                .clone()
                .with_environment(SvgEnvironment::deterministic().with_trusted_theme_css(false))
                .with_auto_output_profile(),
            OperationControl::new(),
        )
        .expect_err("Auto must never swallow UntrustedThemeCss");
    assert!(
        matches!(
            untrusted_err,
            RenderError::Svg(merman::svg::RenderError::UntrustedThemeCss)
        ),
        "expected UntrustedThemeCss, got {untrusted_err:?}"
    );

    let cancelled = OperationControl::new();
    cancelled.cancel();
    let cancel_err = renderer
        .render_svg_with(source, request.with_auto_output_profile(), cancelled)
        .expect_err("Auto must never swallow OperationCancelled");
    assert!(
        matches!(cancel_err, RenderError::Cancelled(_)),
        "expected Cancelled, got {cancel_err:?}"
    );
}

#[cfg(feature = "bundled-fonts")]
pub fn deterministic_bundled_svg_request() -> SvgRequest {
    let control = OperationControl::new();
    let fonts = merman::svg::export::NativeFontContext::from_font_bytes(
        merman::svg::export::bundled_font_data(),
        Default::default(),
        &control,
    )
    .expect("bundled font context should initialize");
    SvgRequest::default().with_environment(
        SvgEnvironment::deterministic()
            .with_native_font_context(fonts)
            .expect("bundled font context should attach to deterministic environment"),
    )
}

#[cfg(all(feature = "native-compact", feature = "png"))]
pub mod png_checks {
    use super::*;
    use merman::PngRequest;
    use merman::svg::export::ExportTreeSource;
    use resvg::tiny_skia::Pixmap;

    pub fn render_png(renderer: &Renderer, source: &str, svg: SvgRequest) -> merman::RasterOutput {
        let output = renderer
            .render(RenderRequest::png(
                source,
                OperationControl::new(),
                PngRequest::default().with_svg(svg),
            ))
            .expect("PNG render should succeed");
        let RenderOutput::Png(Some(output)) = output else {
            panic!("expected PNG output");
        };
        output
    }

    pub fn decode_png(bytes: &[u8]) -> Pixmap {
        Pixmap::decode_png(bytes).expect("valid PNG bytes")
    }

    pub fn assert_independent_parity_png_match(
        renderer: &Renderer,
        source: &str,
        base_svg: SvgRequest,
        max_normalized_rgb_error: f64,
    ) -> (merman::RasterOutput, merman::RasterOutput) {
        let opaque = base_svg.with_background(Color::rgb(255, 255, 255));
        let direct = render_png(
            renderer,
            source,
            opaque
                .clone()
                .with_output_profile(SvgOutputProfile::NativeCompact),
        );
        assert_eq!(
            direct.export_report().tree_source,
            ExportTreeSource::DirectPaint,
            "expected DirectPaint for opaque NativeCompact PNG"
        );

        let parity = render_png(
            renderer,
            source,
            opaque.with_output_profile(SvgOutputProfile::MermaidV12Parity),
        );
        assert_eq!(
            parity.export_report().tree_source,
            ExportTreeSource::SealedSvg,
            "expected SealedSvg for MermaidV12Parity baseline PNG"
        );

        let actual = decode_png(direct.bytes());
        let expected = decode_png(parity.bytes());
        assert_pixmaps_close(&actual, &expected, max_normalized_rgb_error);
        (direct, parity)
    }

    pub fn assert_pixmaps_close(actual: &Pixmap, expected: &Pixmap, max_normalized_rgb_error: f64) {
        assert_eq!(
            (actual.width(), actual.height()),
            (expected.width(), expected.height()),
            "DirectPaint and Parity PNG dimensions must match"
        );
        let ink_pixels = expected
            .pixels()
            .iter()
            .filter(|px| px.alpha() > 0 && (px.red() < 245 || px.green() < 245 || px.blue() < 245))
            .count();
        assert!(
            ink_pixels > 20,
            "expected non-trivial foreground ink in baseline PNG, found only {ink_pixels} pixels"
        );
        let actual_ink = actual
            .pixels()
            .iter()
            .filter(|px| px.alpha() > 0 && (px.red() < 245 || px.green() < 245 || px.blue() < 245))
            .count();
        assert!(
            actual_ink > 20,
            "expected non-trivial foreground ink in DirectPaint PNG, found only {actual_ink} pixels"
        );
        let channel_diff: usize = actual
            .data()
            .iter()
            .zip(expected.data())
            .map(|(&a, &b)| usize::from(a.abs_diff(b)))
            .sum();
        let normalized = channel_diff as f64 / (ink_pixels * 3 * 255) as f64;
        assert!(
            normalized <= max_normalized_rgb_error,
            "DirectPaint vs Parity PNG normalized RGB error {normalized:.4} exceeded budget {max_normalized_rgb_error:.4} over {ink_pixels} ink pixels"
        );
    }

    pub fn assert_png_fallbacks(renderer: &Renderer, source: &str, base_svg: SvgRequest) {
        // Transparent canvas without matte -> SealedSvg fallback (must NOT error).
        let transparent = render_png(
            renderer,
            source,
            base_svg
                .clone()
                .with_output_profile(SvgOutputProfile::NativeCompact),
        );
        assert_eq!(
            transparent.export_report().tree_source,
            ExportTreeSource::SealedSvg,
            "transparent scene without opaque matte must fall back to SealedSvg"
        );

        // Custom pipeline -> SealedSvg fallback (must NOT error).
        let custom_pipeline = render_png(
            renderer,
            source,
            base_svg
                .with_background(Color::rgb(255, 255, 255))
                .with_pipeline(SvgPipeline::resvg_safe())
                .with_output_profile(SvgOutputProfile::NativeCompact),
        );
        assert_eq!(
            custom_pipeline.export_report().tree_source,
            ExportTreeSource::SealedSvg,
            "explicit custom pipeline must fall back to SealedSvg"
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "pdf"))]
pub mod pdf_checks {
    use super::*;
    use merman::PdfRequest;
    use merman::svg::export::ExportTreeSource;

    pub fn render_pdf(renderer: &Renderer, source: &str, svg: SvgRequest) -> merman::PdfOutput {
        let output = renderer
            .render(RenderRequest::pdf(
                source,
                OperationControl::new(),
                PdfRequest::default().with_svg(svg),
            ))
            .expect("PDF render should succeed");
        let RenderOutput::Pdf(Some(output)) = output else {
            panic!("expected PDF output");
        };
        output
    }

    pub fn assert_direct_pdf_and_page_box(
        renderer: &Renderer,
        source: &str,
        base_svg: SvgRequest,
    ) -> merman::PdfOutput {
        let direct = render_pdf(
            renderer,
            source,
            base_svg
                .clone()
                .with_background(Color::rgb(255, 255, 255))
                .with_output_profile(SvgOutputProfile::NativeCompact),
        );
        assert_eq!(
            direct.export_report().tree_source,
            ExportTreeSource::DirectPaint,
            "expected DirectPaint for opaque NativeCompact PDF"
        );
        assert_valid_pdf_structure(direct.bytes());

        // Custom pipeline on PDF -> SealedSvg fallback without failing.
        let fallback = render_pdf(
            renderer,
            source,
            base_svg
                .with_background(Color::rgb(255, 255, 255))
                .with_pipeline(SvgPipeline::resvg_safe())
                .with_output_profile(SvgOutputProfile::NativeCompact),
        );
        assert_eq!(
            fallback.export_report().tree_source,
            ExportTreeSource::SealedSvg,
            "explicit custom pipeline on PDF must fall back to SealedSvg"
        );
        assert_valid_pdf_structure(fallback.bytes());
        direct
    }

    pub fn assert_valid_pdf_structure(bytes: &[u8]) {
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let text = String::from_utf8_lossy(bytes);
        // Verify a /Type /Page (or /Type/Page, distinct from /Pages) dictionary exists
        // with a positive-area /MediaBox [x0 y0 x1 y1].
        let page_pos =
            find_pdf_page_dict(&text).expect("PDF must contain a /Type /Page dictionary");
        let page_window = &text[page_pos..];
        let page_end = page_window.find("endobj").unwrap_or(page_window.len());
        let page_dict = &page_window[..page_end];

        let media_box = parse_pdf_media_box(page_dict)
            .or_else(|| parse_pdf_media_box(&text))
            .expect("PDF must contain a parseable /MediaBox [x0 y0 x1 y1]");
        assert!(
            media_box[2] > media_box[0] && media_box[3] > media_box[1],
            "PDF /MediaBox must have positive area, got {media_box:?}"
        );

        // Verify the page dictionary references a /Contents stream object with positive /Length.
        let contents_obj = parse_pdf_page_contents_obj(page_dict)
            .expect("PDF page must reference a /Contents indirect object");
        let obj_header = format!("{contents_obj} 0 obj");
        let obj_start = text
            .find(&obj_header)
            .unwrap_or_else(|| panic!("PDF missing page /Contents object `{obj_header}`"));
        let obj_slice = &text[obj_start..];
        let obj_end = obj_slice.find("endobj").unwrap_or(obj_slice.len());
        let contents_body = &obj_slice[..obj_end];
        let stream_len = parse_pdf_stream_length(contents_body)
            .expect("PDF page /Contents object must declare numeric /Length");
        assert!(
            stream_len > 0 && contents_body.contains("stream"),
            "PDF page /Contents stream must be non-empty (length={stream_len})"
        );
    }

    fn find_pdf_page_dict(pdf: &str) -> Option<usize> {
        let mut offset = 0;
        while let Some(rel) = pdf[offset..].find("/Type") {
            let start = offset + rel;
            let after_type = pdf[start + "/Type".len()..].trim_start();
            if let Some(after_page) = after_type.strip_prefix("/Page")
                && !after_page
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric())
            {
                return Some(start);
            }
            offset = start + "/Type".len();
        }
        None
    }

    fn parse_pdf_media_box(pdf: &str) -> Option<[f64; 4]> {
        let start = pdf.find("/MediaBox")?;
        let rest = &pdf[start + "/MediaBox".len()..];
        let open = rest.find('[')?;
        let after_open = &rest[open + 1..];
        let close = after_open.find(']')?;
        let nums: Vec<f64> = after_open[..close]
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect();
        nums.try_into().ok()
    }

    fn parse_pdf_page_contents_obj(page_dict: &str) -> Option<u32> {
        let contents_pos = page_dict.find("/Contents")?;
        let rest = page_dict[contents_pos + "/Contents".len()..].trim_start();
        let rest = rest.strip_prefix('[').unwrap_or(rest).trim_start();
        rest.split_whitespace().next()?.parse::<u32>().ok()
    }

    fn parse_pdf_stream_length(obj: &str) -> Option<usize> {
        let pos = obj.find("/Length")?;
        let rest = obj[pos + "/Length".len()..].trim_start();
        let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        digits.parse::<usize>().ok()
    }
}
