use super::*;
use crate::test_fixtures::fixture_raster_options;
use merman_model::{CancelReason, OperationCancelled, OperationPhase};

const COMPOSITED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 13 11">
    <rect x="1" y="1" width="8" height="6" fill="#d72050" fill-opacity="0.5"/>
    <circle cx="9.5" cy="7.5" r="3.5" fill="#126fc9" fill-opacity="0.65"/>
</svg>"##;

fn compatible_svg() -> ResvgCompatibleSvg {
    let session = merman_render::environment::RenderEnvironment::deterministic()
        .begin_session()
        .expect("deterministic render session");
    merman_render::svg::finalize_resvg_svg(COMPOSITED_SVG, &session).expect("sealed SVG")
}

#[test]
fn jpeg_leaf_encodes_a_sealed_svg() {
    let bytes = svg_to_jpeg(&compatible_svg(), &fixture_raster_options())
        .expect("JPEG export should be callable when its leaf is enabled");

    assert!(bytes.starts_with(b"\xff\xd8\xff"));
}

#[test]
fn jpeg_projection_matches_staged_rgb_bytes() {
    let svg = compatible_svg();
    let tree = usvg::Tree::from_str(
        svg.as_str(),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .expect("parsed SVG");
    let (width, height) = (13, 11);
    let mut options = fixture_raster_options();

    for (matte, color) in [
        (None, tiny_skia::Color::WHITE),
        (
            Some("#1753a6"),
            tiny_skia::Color::from_rgba8(23, 83, 166, 255),
        ),
    ] {
        let mut pixmap = tiny_skia::Pixmap::new(width, height).expect("test pixmap");
        pixmap.fill(color);
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
        let rgb: Vec<u8> = pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();

        options.matte = matte.map(str::to_owned);
        for quality in [1, 49, 50, 90, 100] {
            options.jpeg_quality = quality;
            let mut expected = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut expected, quality)
                .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
                .expect("staged RGB encoding");

            let (actual, report) = svg_to_jpeg_with_report(&svg, &options).expect("JPEG encoding");
            assert!(
                actual == expected,
                "JPEG bytes differ for {matte:?} at {quality}"
            );
            let plan = report.raster();
            assert_eq!((plan.width_px, plan.height_px), (width, height));
            assert_eq!(report.matte_defaulted(), matte.is_none());
        }
    }
}

#[test]
fn pre_cancelled_jpeg_returns_no_bytes() {
    let svg = compatible_svg();
    let control = OperationControl::new();
    control.cancel();

    let error = svg_to_jpeg_controlled(&svg, &fixture_raster_options(), control)
        .expect_err("pre-cancelled JPEG encoding must fail");
    assert!(matches!(
        error,
        ExportError::Cancelled(OperationCancelled {
            phase: OperationPhase::Export,
            ..
        })
    ));
    assert!(error.resource_limit_details().is_none());
}

#[test]
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn jpeg_deadline_after_preparation_returns_no_bytes() {
    let control = OperationControl::new();
    let prepared = prepare_raster_controlled(
        &compatible_svg(),
        &fixture_raster_options(),
        control.clone(),
    )
    .expect("prepare JPEG before setting the deadline");
    assert!(control.set_deadline(std::time::Duration::ZERO));

    let error = prepared
        .encode_jpeg_with_report()
        .expect_err("an expired deadline must return no bytes");
    assert!(matches!(
        error,
        ExportError::Cancelled(OperationCancelled {
            phase: OperationPhase::Export,
            reason: CancelReason::DeadlineExceeded,
        })
    ));
}

#[test]
fn jpeg_checks_full_and_partial_chunks_before_releasing_output() {
    let session = merman_render::environment::RenderEnvironment::deterministic()
        .begin_session()
        .expect("deterministic render session");
    let fixed_boundary_checks = if cfg!(target_arch = "wasm32") { 9 } else { 11 };
    // 64 KiB = 16,384 RGBA pixels per checkpoint chunk: 256x64 is exactly 1 chunk, 257x64 is 2.
    for (width, height, chunk_checks) in [(256, 64, 1), (257, 64, 2)] {
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}"><rect width="{width}" height="{height}"/></svg>"#
        );
        let svg = merman_render::svg::finalize_resvg_svg(&source, &session).expect("sealed SVG");
        let encode = |successful_checks| {
            let control = OperationControl::new();
            let prepared =
                prepare_raster_controlled(&svg, &RasterOptions::default(), control.clone())
                    .expect("prepare a fontless JPEG");
            let plan = prepared.plan();
            assert_eq!((plan.width_px, plan.height_px), (width, height));
            control.cancel_after_checkpoints(successful_checks);
            prepared.encode_jpeg_with_report()
        };
        let required_checks = fixed_boundary_checks + chunk_checks;
        let error = encode(required_checks - 1).expect_err("cancellation must withhold the JPEG");
        assert!(matches!(
            error,
            ExportError::Cancelled(OperationCancelled {
                phase: OperationPhase::Export,
                reason: CancelReason::Requested,
            })
        ));
        let (bytes, _) = encode(required_checks).expect("all export checks should pass");
        assert!(bytes.starts_with(b"\xff\xd8\xff"));
    }
}
