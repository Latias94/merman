use super::*;

#[test]
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn export_limits_interrupt_usvg_glyph_outlining_after_font_setup() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    let start = Instant::now();
    let timeout = Duration::from_secs(1);
    let outlining = Arc::new(AtomicBool::new(false));
    let checkpoints = Arc::new(AtomicUsize::new(0));
    let control = OperationControl::with_test_clock(Arc::new({
        let outlining = Arc::clone(&outlining);
        let checkpoints = Arc::clone(&checkpoints);
        move || {
            if outlining.load(Ordering::Relaxed) && checkpoints.fetch_add(1, Ordering::Relaxed) >= 8
            {
                start + timeout
            } else {
                start
            }
        }
    }))
    .with_deadline(timeout);
    let source = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><text x="0" y="16" font-family="Cousine">{}</text></svg>"#,
        "A".repeat(100)
    );
    let parse = |control: &OperationControl| {
        usvg::Tree::try_from_str_with_text_fonts_and_limits(
            &source,
            &usvg::Options::default(),
            &usvg::Resolvers::default(),
            usvg::ImageHrefPolicy::DataOnly,
            &svg_usvg_limits(crate::EmbeddedImageLimit::default_safe(), control),
            |_options| {
                outlining.store(true, Ordering::Relaxed);
                Some(Box::new(usvg::FontdbResolver::new(|| {
                    let mut db = usvg::fontdb::Database::new();
                    db.load_font_data(
                        include_bytes!("../../tests/fonts/Cousine-Regular.ttf").to_vec(),
                    );
                    db
                })) as Box<dyn usvg::FontResolver>)
            },
        )
    };
    assert!(matches!(
        parse(&control),
        Err(usvg::Error::ElementsLimitReached)
    ));
    assert!(matches!(
        export_checkpoint(&control),
        Err(ExportError::Cancelled(merman_model::OperationCancelled {
            phase: merman_model::OperationPhase::Export,
            reason: merman_model::CancelReason::DeadlineExceeded,
        }))
    ));
    let active = parse(&OperationControl::new()).unwrap().unwrap();
    assert!(!active.root().children().is_empty());
}

#[test]
fn metadata_reads_only_the_root_svg_attributes() {
    let metadata = parse_root_svg_metadata(
            r#"<svg xmlns="http://www.w3.org/2000/svg" style="content: 'max-width: 9000px'; max-width: 400px"><g viewBox="0 0 9000 9000"/><text>viewBox=&quot;0 0 8000 8000&quot;</text></svg>"#,
            &OperationControl::new(),
        )
        .expect("root SVG metadata");

    assert!(!metadata.has_view_box);
    assert_eq!(metadata.max_width_px, Some(400.0));
}

#[test]
fn metadata_uses_svg_number_and_css_token_grammar() {
    let metadata = parse_root_svg_metadata(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-1.5-2,41.5,120 trailing" style="max-width: 400px nonsense"/>"#,
            &OperationControl::new(),
        )
        .expect("root SVG metadata");

    assert!(metadata.has_view_box);
    assert_eq!(metadata.max_width_px, None);
}

#[test]
fn metadata_ignores_unknown_namespaces_and_uses_first_usvg_projection() {
    let metadata = parse_root_svg_metadata(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:i="urn:ignored" xmlns:s="http://www.w3.org/2000/svg" i:viewBox="0 0 9000 9000" s:viewBox="invalid" viewBox="0 0 20 10" i:style="max-width: 9000px" s:style="max-width: 200px" style="max-width: 400px"/>"#,
            &OperationControl::new(),
        )
        .expect("root SVG metadata");

    assert!(
        !metadata.has_view_box,
        "the first usvg-projected viewBox is invalid, so a later alias must not replace it"
    );
    assert_eq!(
        metadata.max_width_px,
        Some(400.0),
        "usvg consumes only the unbound style declaration list"
    );
}

#[cfg(any(feature = "png", feature = "jpeg"))]
#[test]
fn high_aspect_ratio_geometries_never_violate_max_pixels_or_fail_huge_fits() {
    let control = OperationControl::new();

    let cases = [
        (
            "4096x1 capped at 100 pixels",
            4096.0_f32,
            1.0_f32,
            RasterSizeLimit::new(Some(4096), Some(4096), Some(100)),
            100_u64,
        ),
        (
            "1x4096 capped at 100 pixels",
            1.0_f32,
            4096.0_f32,
            RasterSizeLimit::new(Some(4096), Some(4096), Some(100)),
            100_u64,
        ),
        (
            "4096x2 ceil plateau capped at 4096 pixels",
            4096.0_f32,
            2.0_f32,
            RasterSizeLimit::new(Some(4096), Some(4096), Some(4096)),
            4096_u64,
        ),
        (
            "100_000_000x1 capped at 16_777_216 pixels",
            100_000_000.0_f32,
            1.0_f32,
            RasterSizeLimit::new(None, None, Some(16_777_216)),
            16_777_216_u64,
        ),
        (
            "1e13x1 capped at 16_777_216 pixels",
            1e13_f32,
            1.0_f32,
            RasterSizeLimit::new(None, None, Some(16_777_216)),
            16_777_216_u64,
        ),
        (
            "1x1e13 capped at 16_777_216 pixels",
            1.0_f32,
            1e13_f32,
            RasterSizeLimit::new(None, None, Some(16_777_216)),
            16_777_216_u64,
        ),
    ];

    for (label, width, height, limit, max_pixels) in cases {
        let options = RasterOptions::default().with_size_limit(limit);
        let geo = RasterGeometry {
            min_x: 0.0,
            min_y: 0.0,
            width,
            height,
        };
        let plan = raster_plan_for_geometry(geo, &options, &control)
            .unwrap_or_else(|err| panic!("{label}: unexpected error {err}"));
        let pixels = u64::from(plan.width_px) * u64::from(plan.height_px);
        assert!(
            pixels <= max_pixels,
            "{label}: produced {}x{} = {pixels} > {max_pixels}",
            plan.width_px,
            plan.height_px
        );
        if height == 1.0 {
            assert_eq!(plan.height_px, 1, "{label}: {plan:?}");
        } else if width == 1.0 {
            assert_eq!(plan.width_px, 1, "{label}: {plan:?}");
        }
        assert!(plan.limited, "{label}: {plan:?}");
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
#[test]
fn monotonic_binary_search_admits_exact_pixel_boundaries_and_extreme_ratios() {
    let control = OperationControl::new();
    let default_safe = RasterSizeLimit::default_safe();

    let cases = [
        (
            "1032x16257 under default_safe",
            1032.0_f32,
            16257.0_f32,
            default_safe,
        ),
        (
            "1122x14953 under default_safe",
            1122.0_f32,
            14953.0_f32,
            default_safe,
        ),
        (
            "17x17 under max_pixels=288",
            17.0_f32,
            17.0_f32,
            RasterSizeLimit::new(None, None, Some(288)),
        ),
        (
            "100x100 under max_pixels=9999",
            100.0_f32,
            100.0_f32,
            RasterSizeLimit::new(None, None, Some(9999)),
        ),
        (
            "4096x4096 under max_pixels=16_777_215",
            4096.0_f32,
            4096.0_f32,
            RasterSizeLimit::new(None, None, Some(16_777_215)),
        ),
        (
            "1e12x2 under max_pixels=10_000_000_000",
            1e12_f32,
            2.0_f32,
            RasterSizeLimit::new(None, None, Some(10_000_000_000)),
        ),
        (
            "1e12x1e12 under max_pixels=u64::MAX",
            1e12_f32,
            1e12_f32,
            RasterSizeLimit::new(None, None, Some(u64::MAX)),
        ),
    ];

    for (label, width, height, limit) in cases {
        let options = RasterOptions::default().with_size_limit(limit);
        let geo = RasterGeometry {
            min_x: 0.0,
            min_y: 0.0,
            width,
            height,
        };
        let plan = raster_plan_for_geometry(geo, &options, &control)
            .unwrap_or_else(|err| panic!("{label}: unexpected error {err}"));
        let max_pixels = limit.max_pixels.expect("max_pixels set");
        let pixels = u64::from(plan.width_px) * u64::from(plan.height_px);
        assert!(
            pixels <= max_pixels,
            "{label}: {}x{} = {pixels} > {max_pixels}",
            plan.width_px,
            plan.height_px
        );
        if let Some(max_w) = limit.max_width {
            assert!(plan.width_px <= max_w, "{label}: {plan:?}");
        }
        if let Some(max_h) = limit.max_height {
            assert!(plan.height_px <= max_h, "{label}: {plan:?}");
        }
        assert!(plan.limited, "{label}: {plan:?}");
    }

    // Sweep integer pairs right above 16_777_216 pixels under default_safe to ensure zero
    // spurious InvalidSizing rejections.
    let safe_options = RasterOptions::default().with_size_limit(default_safe);
    for width in (1024_u32..=1200_u32).step_by(7) {
        let height = (16_777_216_u32 / width) + 1;
        let geo = RasterGeometry {
            min_x: 0.0,
            min_y: 0.0,
            width: width as f32,
            height: height as f32,
        };
        let plan = raster_plan_for_geometry(geo, &safe_options, &control)
            .unwrap_or_else(|err| panic!("{width}x{height} under default_safe failed: {err}"));
        assert!(
            u64::from(plan.width_px) * u64::from(plan.height_px) <= 16_777_216,
            "{width}x{height} produced {plan:?}"
        );
    }
}
