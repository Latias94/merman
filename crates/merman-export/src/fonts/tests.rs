use super::*;
use merman_render::environment::TextMeasurementPhase;
use merman_render::text::{TextStyle, WrapMode};
use std::path::Path;

pub(super) fn face_post_script_name(tree: &usvg::Tree, key: usvg::FontKey) -> String {
    let data = tree.font(key).expect("used font data");
    let face = skrifa::FontRef::from_index(data.as_bytes(), data.index).expect("valid font");
    skrifa::MetadataProvider::localized_strings(&face, skrifa::string::StringId::POSTSCRIPT_NAME)
        .next()
        .map(|s| s.to_string())
        .unwrap_or_default()
}

#[test]
fn acquisition_requires_an_explicit_nonempty_font_set() {
    assert!(matches!(
        NativeFontOptions::default().load(&OperationControl::new()),
        Err(NativeFontError::EmptyFontSet)
    ));
}

#[test]
fn one_shape_preserves_two_anchor_rounding_and_bounds() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts");
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(root.join("NotoSans-Latin-subset.ttf"))
        .with_font_file(root.join("Cousine-Regular.ttf"))
        .with_font_file(root.join("NotoSansSC-subset.ttf"))
        .load(&control)
        .unwrap()
        .with_strict_glyph_coverage(true);
    let mut options = usvg::Options::default();
    let font_resolver = context.apply_to_usvg_options(&mut options);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    for (family, text, preserve, tspan) in [
        ("Noto Sans", "AVA fi", false, false),
        ("Noto Sans", "  AV\u{a0}  ", true, false),
        ("Noto Sans", " \u{a0} ", true, true),
        ("Cousine", "אבגד", false, false),
        ("Cousine", "A中V", false, false),
    ] {
        let style = TextStyle {
            font_family: Some(family.to_owned()),
            font_size: 31.125,
            ..Default::default()
        };
        let actual = context
            .shape_probe(text, &style, &control, preserve, tspan, None)
            .unwrap();
        let whitespace = text.chars().all(char::is_whitespace);
        let space = if preserve && !tspan {
            "preserve"
        } else {
            "default"
        };
        let decoration = if whitespace { "underline" } else { "none" };
        let payload = if tspan {
            format!(r#"<tspan xml:space="preserve">{text}</tspan>"#)
        } else {
            text.to_owned()
        };
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><g font-family="{family}" font-size="31.125" font-weight="400" font-style="normal" xml:space="{space}" text-decoration="{decoration}"><text id="start" x="0" y="0" text-anchor="start">{payload}</text><text id="end" x="0" y="0" text-anchor="end">{payload}</text></g></svg>"#,
        );
        let tree = usvg::Tree::from_str(&source, &options, &resolvers).unwrap();
        let (Some(usvg::Node::Text(start)), Some(usvg::Node::Text(end))) =
            (tree.node_by_id("start"), tree.node_by_id("end"))
        else {
            panic!("expected both reference anchors for {text:?}");
        };
        let metric = start.bounding_box();
        let ink = if whitespace {
            metric
        } else {
            start.flattened().bounding_box().unwrap()
        };
        assert_eq!(
            [
                actual.advance,
                actual.width,
                actual.height,
                actual.x,
                actual.ink_x,
                actual.ink_right,
                actual.raw_y
            ]
            .map(f64::to_bits),
            [
                (metric.x() - end.bounding_box().x()).abs(),
                metric.width(),
                metric.height(),
                metric.x(),
                ink.x(),
                ink.right(),
                metric.y(),
            ]
            .map(|value| f64::from(value).to_bits()),
            "{text:?}"
        );
    }
}

#[test]
fn partial_fallback_with_different_ligatures_resolves_matching_clusters() {
    let base = include_bytes!("../../tests/fonts/MermanProbeBase.ttf");
    let partial = include_bytes!("../../tests/fonts/MermanProbePartial.ttf");
    let full = include_bytes!("../../tests/fonts/MermanProbeFull.ttf");
    for (text, expected) in [
        (
            "fi✓\u{e000}",
            ["MermanProbeBase", "MermanProbePartial", "MermanProbeBase"],
        ),
        (
            "fi✓中",
            ["MermanProbeBase", "MermanProbePartial", "MermanProbeFull"],
        ),
    ] {
        let control = OperationControl::new();
        let context = NativeFontContext::from_font_bytes(
            [base.to_vec(), partial.to_vec(), full.to_vec()],
            NativeFontLimits::default(),
            &control,
        )
        .unwrap()
        .with_strict_glyph_coverage(true);
        let style = TextStyle {
            font_family: Some("MermanProbeBase".to_owned()),
            font_size: 28.0,
            ..Default::default()
        };
        let measured = context.measure(HostTextMeasurementRequest {
            operation: TextMeasurementOperation::CanvasMeasureTextWidth,
            phase: TextMeasurementPhase::ComputedLength,
            text,
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::HtmlLike,
        });
        let Some(HostTextMeasurement::Length(width)) = measured.unwrap() else {
            panic!("expected complete native measurement");
        };
        assert_eq!(width, 42.0);

        let mut options = usvg::Options::default();
        let (font_resolver, observer) =
            context.apply_to_usvg_options_for_export(&mut options, &control);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text id="probe" x="0" y="40" font-family="MermanProbeBase" font-size="28">{text}</text></svg>"#
        );
        let tree = usvg::Tree::from_str(&source, &options, &resolvers).unwrap();
        let Some(usvg::Node::Text(text)) = tree.node_by_id("probe") else {
            panic!("expected a laid-out text node");
        };
        let faces: Vec<_> = text
            .layouted()
            .iter()
            .flat_map(|span| &span.positioned_glyphs)
            .map(|glyph| {
                assert_ne!(glyph.id.0, 0);
                face_post_script_name(&tree, glyph.font)
            })
            .collect();
        assert_eq!(
            faces.iter().map(String::as_str).collect::<Vec<_>>(),
            expected
        );
        assert!(observer.glyph_fallback_used());
        context.check().unwrap();
    }
}

#[test]
fn native_export_glyph_fallback_filters_symbols_and_records_the_outcome() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts");
    for fixture in ["MermanSymbolicTest.ttf", "MermanPictorialTest.ttf"] {
        for include_text_fallback in [false, true] {
            let mut fonts = NativeFontOptions::default()
                .with_font_file(root.join("NotoSans-Latin-subset.ttf"))
                .with_font_file(root.join(fixture));
            if include_text_fallback {
                fonts = fonts.with_font_file(root.join("Cousine-Regular.ttf"));
            }
            let control = OperationControl::new();
            let context = fonts.load(&control).unwrap();
            let mut options = usvg::Options::default();
            let (font_resolver, observer) =
                context.apply_to_usvg_options_for_export(&mut options, &control);
            let resolvers = usvg::Resolvers {
                font: font_resolver.as_ref(),
                ..Default::default()
            };
            let tree = usvg::Tree::from_str(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="80"><text id="probe" x="0" y="40" font-family="Noto Sans">Aam</text></svg>"#,
                &options,
                &resolvers,
            ).unwrap();
            let Some(usvg::Node::Text(text)) = tree.node_by_id("probe") else {
                panic!("partial text must still be painted");
            };
            let mut expected = BTreeSet::from(["NotoSans-Regular".to_owned()]);
            if include_text_fallback {
                expected.insert("Cousine-Regular".to_owned());
            }
            let glyphs: Vec<_> = text
                .layouted()
                .iter()
                .flat_map(|span| &span.positioned_glyphs)
                .collect();
            let admitted = observer.admitted_faces().unwrap();
            assert!(glyphs.iter().all(|glyph| {
                admitted.get(&glyph.font) == Some(&NativeExportFontSource::Caller)
            }));
            let selected: BTreeSet<_> = glyphs
                .iter()
                .map(|glyph| face_post_script_name(&tree, glyph.font))
                .collect();
            assert_eq!(selected, expected);
            assert_eq!(observer.glyph_fallback_used(), include_text_fallback);
            context.check().unwrap();
        }
    }
}

#[test]
#[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
fn system_discovery_is_explicitly_unavailable() {
    assert!(matches!(
        NativeFontOptions::default()
            .with_system_fonts(true)
            .load(&OperationControl::new()),
        Err(NativeFontError::SystemDiscoveryUnavailable)
    ));
}

#[test]
fn acquisition_replays_cancellation_before_io() {
    let control = OperationControl::new();
    control.cancel();
    assert!(matches!(
        NativeFontOptions::default()
            .with_font_file("missing.ttf")
            .load(&control),
        Err(NativeFontError::Operation(_))
    ));
}

#[test]
fn export_font_observer_propagates_poison_error() {
    let observer = NativeExportFontObserver::new(&usvg::fontdb::Database::new());
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = observer.admitted_faces().unwrap();
        panic!("poison admitted_faces mutex");
    }));
    assert!(matches!(
        observer.admitted_faces(),
        Err(NativeFontError::Measurement(_))
    ));
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    {
        assert!(matches!(
            observer.admit(usvg::FontKey(0), NativeExportFontSource::System),
            Err(NativeFontError::Measurement(_))
        ));
    }
}

#[cfg(all(
    feature = "platform-font-query",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
#[test]
fn platform_default_family_cancellation_is_an_admission_failure() {
    let platform = match fonttide::PlatformCatalog::open(&fonttide::NoopCheckpoint) {
        Ok(platform) => platform,
        Err(fonttide::Error::PlatformDiscoveryUnavailable { .. }) => return,
        Err(error) => panic!("{error}"),
    };
    let limits = NativeFontLimits::default();
    let catalog = catalog_builder(&limits)
        .with_platform(platform)
        .build(&fonttide::NoopCheckpoint)
        .unwrap();
    let control = OperationControl::new();
    control.cancel_after_checkpoints(0);
    assert!(matches!(
        finish_catalog(catalog, limits, &control),
        Err(NativeFontError::Operation(OperationLedgerError::Cancelled(error)))
            if error.phase == OperationPhase::Admission
    ));
}

#[test]
fn measurement_budget_failure_is_sticky_at_the_fallible_boundary() {
    let limits = NativeFontLimits {
        max_label_bytes: 1,
        ..Default::default()
    };
    let context = NativeFontContext(Arc::new(FontContextInner {
        database: Arc::new(usvg::fontdb::Database::new()),
        selection: Arc::new(FontSelectionPolicy::default()),
        registry: FontRegistry::new(Catalog::builder().build(&fonttide::NoopCheckpoint).unwrap()),
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        selection_gate: Mutex::new(()),
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        installations: Mutex::default(),
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        system_selection: None,
        default_family: "sans-serif".to_owned(),
        language: None,
        identity: "test".to_owned(),
        limits,
        control: OperationControl::new(),
        strict_glyph_coverage: false,
        state: RwLock::new(MeasurementState::default()),
        fatal: OnceLock::new(),
    }));
    let style = TextStyle::default();
    let request = HostTextMeasurementRequest {
        operation: TextMeasurementOperation::TitleBBoxX,
        phase: TextMeasurementPhase::SvgBBox,
        text: "long",
        style: &style,
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    };
    for _ in 0..2 {
        let control = OperationControl::new();
        assert!(context.measure_with_control(request, &control).is_err());
        assert!(matches!(
            control.terminal_checkpoint_at(OperationPhase::Layout),
            Err(OperationLedgerError::ResourceLimitExceeded(event))
                if event.id == "native_font_label_bytes"
        ));
    }
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Limit {
            resource: "label-bytes",
            ..
        })
    ));
    assert!(matches!(
        context.for_export(&OperationControl::new()),
        Err(NativeFontError::Limit {
            resource: "label-bytes",
            ..
        })
    ));
}

#[test]
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
fn export_waits_for_a_terminal_font_selection_to_be_recorded() {
    use std::sync::{Barrier, mpsc};
    use std::time::Duration;

    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .with_limits(NativeFontLimits {
            max_selection_entries: 0,
            ..Default::default()
        })
        .load(&OperationControl::new())
        .unwrap();
    let start_export = Barrier::new(2);
    let (failed, failure_ready) = mpsc::channel();
    let (release, resume_selection) = mpsc::channel();
    let (finished, export_result) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    std::thread::scope(|scope| {
        let selection_context = &context;
        scope.spawn(move || {
            let result =
                resolver::resolve(selection_context, &OperationControl::new(), None, |check| {
                    let result = selection_context
                        .0
                        .registry
                        .resolve(&fonttide::FontQuery::new(["Cousine"]), check);
                    failed.send(()).unwrap();
                    resume_selection.recv_timeout(timeout).unwrap();
                    Ok(result?)
                });
            assert!(result.is_none());
        });
        failure_ready.recv_timeout(timeout).unwrap();
        let export_context = &context;
        let ready = &start_export;
        scope.spawn(move || {
            ready.wait();
            let result = export_context.for_export(&OperationControl::new());
            finished.send(result).unwrap();
        });
        start_export.wait();
        let premature = export_result.recv_timeout(Duration::from_millis(100));
        release.send(()).unwrap();
        assert!(matches!(premature, Err(mpsc::RecvTimeoutError::Timeout)));
        assert!(matches!(
            export_result.recv_timeout(timeout).unwrap(),
            Err(NativeFontError::Limit {
                resource: "font-selections",
                actual: 1,
                limit: 0,
            })
        ));
    });
}

#[test]
fn cancellation_at_the_label_limit_is_the_sticky_font_failure() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .with_limits(NativeFontLimits {
            max_label_bytes: 0,
            ..Default::default()
        })
        .load(&OperationControl::new())
        .unwrap();
    let control = OperationControl::new();
    control.cancel_after_checkpoints(1);
    let result = context.measure_with_control(
        HostTextMeasurementRequest {
            operation: TextMeasurementOperation::TitleBBoxX,
            phase: TextMeasurementPhase::SvgBBox,
            text: "label",
            style: &TextStyle::default(),
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        },
        &control,
    );
    let terminal = control
        .terminal_checkpoint_at(OperationPhase::Layout)
        .unwrap_err();
    assert!(matches!(terminal, OperationLedgerError::Cancelled(_)));
    assert!(matches!(context.check(), Err(NativeFontError::Operation(error)) if error == terminal));
    assert!(matches!(
        context.for_export(&OperationControl::new()),
        Err(NativeFontError::Operation(error)) if error == terminal
    ));
    assert_eq!(result.unwrap_err().to_string(), terminal.to_string());
}

#[test]
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn measurement_and_export_replay_the_active_operation_terminal() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&OperationControl::new())
        .unwrap();
    let style = TextStyle::default();
    let request = HostTextMeasurementRequest {
        operation: TextMeasurementOperation::TitleBBoxX,
        phase: TextMeasurementPhase::SvgBBox,
        text: "label",
        style: &style,
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    };

    let cancelled = OperationControl::new();
    cancelled.cancel();
    let source_error = cancelled
        .terminal_checkpoint_at(OperationPhase::Layout)
        .unwrap_err();
    assert_eq!(
        context
            .measure_with_control(request, &cancelled)
            .unwrap_err()
            .to_string(),
        source_error.to_string()
    );

    let expired = OperationControl::new().with_deadline(std::time::Duration::ZERO);
    let current_error = expired
        .terminal_checkpoint_at(OperationPhase::Parse)
        .unwrap_err();
    assert_ne!(current_error, source_error);
    assert_eq!(
        context
            .measure_with_control(request, &expired)
            .unwrap_err()
            .to_string(),
        current_error.to_string()
    );
    assert!(
        matches!(context.for_export(&expired), Err(NativeFontError::Operation(error)) if error == current_error)
    );
    assert!(
        matches!(context.check(), Err(NativeFontError::Operation(error)) if error == source_error)
    );
}

#[test]
fn whitespace_advance_is_not_mistaken_for_missing_glyph_coverage() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&OperationControl::new())
        .unwrap();
    let style = TextStyle {
        font_family: Some("Cousine".to_owned()),
        font_size: 16.0,
        ..TextStyle::default()
    };
    let result = context
        .measure(HostTextMeasurementRequest {
            operation: TextMeasurementOperation::CanvasMeasureTextWidth,
            phase: TextMeasurementPhase::ComputedLength,
            text: "   ",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        })
        .unwrap();
    assert!(matches!(result, Some(HostTextMeasurement::Length(width)) if width > 0.0));
}

#[test]
fn native_probes_measure_xml_safe_text_and_preserve_visible_siblings() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&OperationControl::new())
        .unwrap()
        .with_strict_glyph_coverage(true);
    let style = TextStyle {
        font_family: Some("Cousine".to_owned()),
        font_size: 20.0,
        ..Default::default()
    };
    for operation in [
        TextMeasurementOperation::ComputedLength,
        TextMeasurementOperation::RawBBoxWidth,
        TextMeasurementOperation::TspanBBoxWidth,
    ] {
        let measure = |text, style: &TextStyle, wrap_mode| {
            let measurement = context
                .measure(HostTextMeasurementRequest {
                    operation,
                    phase: TextMeasurementPhase::SvgBBox,
                    text,
                    style,
                    max_width: None,
                    wrap_mode,
                })
                .unwrap();
            let Some(HostTextMeasurement::Length(width)) = measurement else {
                panic!("expected native length for {text:?}, got {measurement:?}");
            };
            width
        };
        for wrap_mode in [WrapMode::SvgLike, WrapMode::HtmlLike] {
            let clean = measure("A<&\"V>", &style, wrap_mode);
            assert!(clean > 0.0);
            assert_eq!(
                measure("\0A<\u{1f}&\"\u{fffe}V>\u{ffff}", &style, wrap_mode),
                clean,
            );
            for invisible in [
                "\0\u{b}\u{fffe}",
                "\u{ad}\u{200b}\u{200d}\u{feff}",
                "\u{7f}\u{9f}",
            ] {
                assert_eq!(measure(invisible, &style, wrap_mode), 0.0, "{invisible:?}");
            }
            let unsafe_style = TextStyle {
                font_family: Some("Cou\0sine".to_owned()),
                font_weight: Some("nor\u{fffe}mal".to_owned()),
                ..style.clone()
            };
            assert_eq!(measure("A<&\"V>", &unsafe_style, wrap_mode), clean);
        }
    }
    context.check().unwrap();
}

#[test]
fn invisible_probe_text_still_counts_against_the_original_label_byte_limit() {
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .with_limits(NativeFontLimits {
            max_label_bytes: 2,
            ..Default::default()
        })
        .load(&control)
        .unwrap();
    let result = context.measure(HostTextMeasurementRequest {
        operation: TextMeasurementOperation::ComputedLength,
        phase: TextMeasurementPhase::ComputedLength,
        text: "\0\u{b}\u{c}",
        style: &TextStyle::default(),
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    });
    assert!(result.is_err());
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Limit {
            resource: "label-bytes",
            actual: 3,
            limit: 2,
        })
    ));
}

#[test]
fn repeated_missing_glyph_probes_share_the_bounded_measurement_cache() {
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .with_limits(NativeFontLimits {
            max_measurements: 1,
            ..Default::default()
        })
        .load(&control)
        .unwrap();
    let style = TextStyle {
        font_family: Some("Cousine".to_owned()),
        ..TextStyle::default()
    };
    let request = HostTextMeasurementRequest {
        operation: TextMeasurementOperation::TitleBBoxX,
        phase: TextMeasurementPhase::SvgBBox,
        text: "\u{10ffff}",
        style: &style,
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    };
    for _ in 0..3 {
        assert!(context.measure(request).unwrap().is_none());
    }
    let state = context.0.state.read().unwrap();
    assert_eq!(state.measurements, 1);
    assert_eq!(state.cache.len(), 1);
    assert!(state.cache.values().all(Option::is_none));
    assert!(state.cache_bytes > request.text.len());
    assert!(state.cache_bytes <= context.0.limits.max_cache_bytes);
    drop(state);
    context.check().unwrap();

    let fresh = context.for_operation(&OperationControl::new());
    assert!(fresh.0.state.read().unwrap().cache.is_empty());
    assert!(fresh.measure(request).unwrap().is_none());
    assert_eq!(fresh.0.state.read().unwrap().measurements, 1);

    control.cancel();
    assert!(context.measure(request).is_err());
    assert_eq!(context.0.state.read().unwrap().measurements, 1);
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Operation(_))
    ));
    fresh.check().unwrap();
}

#[test]
fn missing_glyph_cache_respects_entry_and_byte_limits() {
    for (max_cache_entries, max_cache_bytes, warm_success) in
        [(0, 4096, false), (4, 0, false), (1, 4096, true)]
    {
        let control = OperationControl::new();
        let context = NativeFontOptions::default()
            .with_font_file(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
            )
            .with_limits(NativeFontLimits {
                max_cache_entries,
                max_cache_bytes,
                max_measurements: 1 + usize::from(warm_success),
                ..Default::default()
            })
            .load(&control)
            .unwrap();
        let style = TextStyle {
            font_family: Some("Cousine".to_owned()),
            ..TextStyle::default()
        };
        let request = HostTextMeasurementRequest {
            operation: TextMeasurementOperation::TitleBBoxX,
            phase: TextMeasurementPhase::SvgBBox,
            text: "\u{10ffff}",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        };
        if warm_success {
            assert!(
                context
                    .measure(HostTextMeasurementRequest {
                        text: "A",
                        ..request
                    })
                    .unwrap()
                    .is_some()
            );
        }
        assert!(context.measure(request).unwrap().is_none());
        assert!(context.measure(request).is_err());
        assert!(matches!(
            context.check(),
            Err(NativeFontError::Limit {
                resource: "measurements",
                ..
            })
        ));
        let state = context.0.state.read().unwrap();
        assert_eq!(state.cache.len(), usize::from(warm_success));
        assert!(state.cache_bytes <= max_cache_bytes);
    }
}

#[test]
fn missing_glyph_cache_keys_keep_probe_text_and_style_distinct() {
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&control)
        .unwrap();
    let style = TextStyle::default();
    let larger = TextStyle {
        font_size: style.font_size + 1.0,
        ..style.clone()
    };
    for (text, style) in [
        ("\u{10ffff}", &style),
        ("A\u{10ffff}", &style),
        ("\u{10ffff}", &larger),
    ] {
        let request = HostTextMeasurementRequest {
            operation: TextMeasurementOperation::TitleBBoxX,
            phase: TextMeasurementPhase::SvgBBox,
            text,
            style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        };
        for _ in 0..2 {
            assert!(context.measure(request).unwrap().is_none());
        }
    }
    let state = context.0.state.read().unwrap();
    assert_eq!(state.measurements, 3);
    assert_eq!(state.cache.len(), 3);
}

#[test]
fn svg_wrap_height_uses_native_bbox_and_em_row_offsets() {
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&control)
        .unwrap();
    let style = TextStyle {
        font_size: 20.0,
        ..TextStyle::default()
    };
    let row = context.shape_line("text", &style, &control).unwrap();
    for mode in [WrapMode::SvgLike, WrapMode::SvgLikeSingleRun] {
        let result = context
            .measure(HostTextMeasurementRequest {
                operation: TextMeasurementOperation::Wrapped,
                phase: TextMeasurementPhase::Wrap,
                text: "text<br>text<br>text",
                style: &style,
                max_width: None,
                wrap_mode: mode,
            })
            .unwrap()
            .unwrap();
        let HostTextMeasurement::Metrics(metrics) = result else {
            panic!("expected metrics")
        };
        assert_eq!(metrics.line_count, 3);
        assert!((metrics.height - (row.height + 2.0 * 20.0 * 1.1)).abs() < 1e-6);
    }
}

#[test]
fn uncached_svg_final_rows_supply_width_and_height_from_one_probe_each() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .with_limits(NativeFontLimits {
            max_cache_entries: 0,
            max_cache_bytes: 0,
            max_measurements: 2,
            ..Default::default()
        })
        .load(&OperationControl::new())
        .unwrap();
    let style = TextStyle {
        font_size: 20.0,
        ..Default::default()
    };
    let result = context
        .measure(HostTextMeasurementRequest {
            operation: TextMeasurementOperation::Wrapped,
            phase: TextMeasurementPhase::Wrap,
            text: "first<br>second",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        })
        .unwrap()
        .unwrap();
    let HostTextMeasurement::Metrics(metrics) = result else {
        panic!("expected metrics")
    };
    assert_eq!(metrics.line_count, 2);
    assert!(metrics.width > 0.0 && metrics.height > 20.0);
    let state = context.0.state.read().unwrap();
    assert_eq!(state.measurements, 2);
    assert!(state.cache.is_empty());
    drop(state);
    context.check().unwrap();
}

#[test]
fn default_svg_whitespace_matches_independent_text_probes() {
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&control)
        .unwrap();
    let style = TextStyle {
        font_family: Some("Cousine".to_owned()),
        font_size: 20.0,
        ..TextStyle::default()
    };
    for label in ["  A  B  ", "A\tB", "A\nB", "A\r\nB", "\u{a0}A\u{a0}B\u{a0}"] {
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="100"><text id="independent" x="0" y="0" font-family="Cousine" font-size="20">{}</text></svg>"#,
            escape_xml(label)
        );
        let mut options = usvg::Options::default();
        let font_resolver = context.apply_to_usvg_options(&mut options);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&source, &options, &resolvers).unwrap();
        let Some(usvg::Node::Text(text)) = tree.node_by_id("independent") else {
            panic!("probe text missing");
        };
        let expected = f64::from(text.bounding_box().width());
        for operation in [
            TextMeasurementOperation::MermaidCalculateTextDimensions,
            TextMeasurementOperation::SimpleBBoxWidth,
            TextMeasurementOperation::RawBBoxWidth,
            TextMeasurementOperation::TspanBBoxWidth,
        ] {
            let result = context
                .measure(HostTextMeasurementRequest {
                    operation,
                    phase: TextMeasurementPhase::SvgBBox,
                    text: label,
                    style: &style,
                    max_width: None,
                    wrap_mode: WrapMode::SvgLike,
                })
                .unwrap()
                .unwrap();
            let width = match result {
                HostTextMeasurement::Length(width) => width,
                HostTextMeasurement::Metrics(metrics) => metrics.width,
                _ => panic!("unexpected measurement kind"),
            };
            assert!(
                (width - expected).abs() < 1e-6,
                "{operation:?} {label:?}: {width} != {expected}"
            );
        }
    }
}

#[test]
fn preserved_tspan_requests_use_distinct_native_cache_entries() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&OperationControl::new())
        .unwrap();
    let style = TextStyle {
        font_family: Some("Cousine".to_owned()),
        font_size: 20.0,
        ..TextStyle::default()
    };
    let label = "  A  B  ";
    let width = |mode| {
        let result = context
            .measure(HostTextMeasurementRequest {
                operation: TextMeasurementOperation::TspanBBoxWidth,
                phase: TextMeasurementPhase::SvgBBox,
                text: label,
                style: &style,
                max_width: None,
                wrap_mode: mode,
            })
            .unwrap()
            .unwrap();
        let HostTextMeasurement::Length(width) = result else {
            panic!("expected width")
        };
        width
    };
    let collapsed = width(WrapMode::SvgLike);
    let preserved = width(WrapMode::HtmlLike);
    assert!(preserved > collapsed);
    for mode in [WrapMode::SvgLike, WrapMode::HtmlLike, WrapMode::SvgLike] {
        let space = if mode == WrapMode::HtmlLike {
            "preserve"
        } else {
            "default"
        };
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="100"><text id="probe" x="0" y="0" font-family="Cousine" font-size="20"><tspan xml:space="{space}">{label}</tspan></text></svg>"#
        );
        let mut options = usvg::Options::default();
        let font_resolver = context.apply_to_usvg_options(&mut options);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&source, &options, &resolvers).unwrap();
        let Some(usvg::Node::Text(text)) = tree.node_by_id("probe") else {
            panic!("missing probe")
        };
        assert!(
            (width(mode) - f64::from(text.bounding_box().width())).abs() < 1e-6,
            "{mode:?}: native={}, probe={}",
            width(mode),
            text.bounding_box().width()
        );
    }
}

#[test]
fn baseline_probes_are_lazy_and_respect_the_shared_cache_limit() {
    for max_cache_entries in [0, 16] {
        let context = NativeFontOptions::default()
            .with_font_file(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
            )
            .with_limits(NativeFontLimits {
                max_cache_entries,
                ..Default::default()
            })
            .load(&OperationControl::new())
            .unwrap();
        let style = TextStyle {
            font_size: 20.0,
            ..TextStyle::default()
        };
        let request = |operation| HostTextMeasurementRequest {
            operation,
            phase: TextMeasurementPhase::SvgBBox,
            text: "baseline",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        };
        context
            .measure(request(TextMeasurementOperation::RawBBoxWidth))
            .unwrap();
        assert_eq!(context.0.state.read().unwrap().measurements, 1);
        let first = context
            .measure(request(TextMeasurementOperation::CreateTextBBoxYOffset))
            .unwrap();
        let second = context
            .measure(request(TextMeasurementOperation::CreateTextBBoxYOffset))
            .unwrap();
        assert!(matches!((first, second),
            (Some(HostTextMeasurement::Length(a)), Some(HostTextMeasurement::Length(b)))
            if a == b));
        let state = context.0.state.read().unwrap();
        if max_cache_entries == 0 {
            assert_eq!(state.measurements, 3);
            assert_eq!(state.cache.len(), 0);
            assert_eq!(state.cache_bytes, 0);
        } else {
            assert_eq!(state.measurements, 2);
            assert_eq!(state.cache.len(), 2);
        }
    }
}

#[test]
fn trim_caches_clears_measurement_cache_aggressively_and_keeps_context_usable() {
    let context = NativeFontOptions::default()
        .with_font_file(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/Cousine-Regular.ttf"),
        )
        .load(&OperationControl::new())
        .unwrap();
    let style = TextStyle {
        font_size: 16.0,
        ..TextStyle::default()
    };
    let request = || HostTextMeasurementRequest {
        operation: TextMeasurementOperation::RawBBoxWidth,
        phase: TextMeasurementPhase::SvgBBox,
        text: "trim-check",
        style: &style,
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    };
    let first = context.measure(request()).unwrap();
    assert!(first.is_some());
    assert_eq!(context.0.state.read().unwrap().cache.len(), 1);

    context.trim_caches(false);
    assert_eq!(context.0.state.read().unwrap().cache.len(), 1);

    context.trim_caches(true);
    assert_eq!(context.0.state.read().unwrap().cache.len(), 0);
    assert_eq!(context.0.state.read().unwrap().cache_bytes, 0);

    let after = context.measure(request()).unwrap();
    assert!(matches!(
        (first, after),
        (
            Some(HostTextMeasurement::Length(a)),
            Some(HostTextMeasurement::Length(b))
        ) if a == b
    ));
    assert_eq!(context.0.state.read().unwrap().cache.len(), 1);
}

#[test]
#[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
fn platform_font_query_maps_css_fonts_4_ui_design_families_to_system_ui_aliases() {
    let inputs = [
        usvg::FontFamily::Named("ui-sans-serif".to_owned()),
        usvg::FontFamily::Named("ui-serif".to_owned()),
        usvg::FontFamily::Named("ui-rounded".to_owned()),
        usvg::FontFamily::Named("ui-monospace".to_owned()),
        usvg::FontFamily::Named("Cousine".to_owned()),
    ];
    let mapped: Vec<_> = inputs.iter().map(resolver::map_usvg_family).collect();
    assert_eq!(
        mapped,
        vec![
            fonttide::FamilyName::SystemUiAlias("ui-sans-serif".to_owned()),
            fonttide::FamilyName::SystemUiAlias("ui-serif".to_owned()),
            fonttide::FamilyName::SystemUiAlias("ui-rounded".to_owned()),
            fonttide::FamilyName::SystemUiAlias("ui-monospace".to_owned()),
            fonttide::FamilyName::Named("Cousine".to_owned()),
        ]
    );
}
