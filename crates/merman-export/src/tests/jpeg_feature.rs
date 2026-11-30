use super::*;
use crate::test_fixtures::fixture_raster_options;
use merman_model::{OperationCancelled, OperationPhase};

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
    let tree = usvg::Tree::from_str(svg.as_str(), &usvg::Options::default()).expect("parsed SVG");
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
fn jpeg_pixel_pass_remains_cancellable() {
    let control = OperationControl::new();
    let prepared = prepare_raster_controlled(
        &compatible_svg(),
        &fixture_raster_options(),
        control.clone(),
    )
    .expect("prepared JPEG before scheduling cancellation");
    let plan = prepared.plan();
    // This budget reaches the pixel pass and exceeds the surrounding fixed checkpoints.
    control.cancel_after_checkpoints((plan.width_px * plan.height_px / 2) as usize);

    let error = prepared
        .encode_jpeg_with_report()
        .expect_err("a cancelled pixel pass must return no bytes");
    assert!(matches!(
        error,
        ExportError::Cancelled(OperationCancelled {
            phase: OperationPhase::Export,
            reason: merman_model::CancelReason::Requested,
        })
    ));
}
