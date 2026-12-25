use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, path::Path};

use super::super::*;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "merman-system-fonts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
    fn copy(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fonts")
                .join(name),
            &path,
        )
        .unwrap();
        path
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn context(
    root: &Root,
    limits: NativeFontLimits,
    control: &OperationControl,
) -> Result<NativeFontContext, NativeFontError> {
    context_from_roots(std::slice::from_ref(&root.0), limits, [], control)
}

fn context_from_roots<'a>(
    roots: &[PathBuf],
    limits: NativeFontLimits,
    explicit: impl IntoIterator<Item = &'a PathBuf>,
    control: &OperationControl,
) -> Result<NativeFontContext, NativeFontError> {
    let catalog = catalog_builder(&limits)
        .with_system_scanner(fonttide::SystemScanner::from_roots(roots.iter().cloned()))
        .build_with_sources(
            explicit
                .into_iter()
                .cloned()
                .map(fonttide::FontSource::File),
            &checkpoint(control, OperationPhase::Admission),
        )?;
    finish_catalog(catalog, limits, control)
}

#[cfg(any(unix, windows))]
fn directory_alias(target: &Path, alias: &Path) -> bool {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, alias).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_dir(target, alias) {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            return false;
        }
        panic!("create directory alias: {error}");
    }
    true
}

#[cfg(any(unix, windows))]
fn remove_directory_alias(alias: &Path) {
    #[cfg(unix)]
    fs::remove_file(alias).unwrap();
    #[cfg(windows)]
    fs::remove_dir(alias).unwrap();
}

#[cfg(any(unix, windows))]
#[test]
fn system_font_root_aliases_resolve_before_discovery_and_snapshot_reads() {
    let root = Root::new();
    let real = root.0.join("fonts");
    fs::create_dir_all(real.join("nested")).unwrap();
    fs::rename(
        root.copy("Cousine-Regular.ttf"),
        real.join("nested/font.ttf"),
    )
    .unwrap();
    let alias = root.0.join("font-view");
    if !directory_alias(Path::new("fonts"), &alias) {
        return;
    }
    assert!(directory_alias(Path::new("."), &real.join("loop")));
    let control = OperationControl::new();
    for path in [&alias, &alias.join("nested")] {
        let limits = NativeFontLimits::default();
        let context = context_from_roots(std::slice::from_ref(path), limits, [], &control)
            .expect("system roots must resolve directory and ancestor aliases");
        assert_eq!(context.face_count(), 1);
        assert_eq!(context.resident_font_bytes(), 0);
        remove_directory_alias(&alias);
        assert!(directory_alias(Path::new("missing"), &alias));
        assert!(probe(&context, "Alias").unwrap().is_some());
        assert!(context.resident_font_bytes() > 0);
        context.check().unwrap();
        remove_directory_alias(&alias);
        assert!(directory_alias(Path::new("fonts"), &alias));
    }
    let limits = NativeFontLimits {
        max_directory_entries: 0,
        ..Default::default()
    };
    assert!(matches!(
        context_from_roots(std::slice::from_ref(&alias), limits, [], &control),
        Err(NativeFontError::Limit {
            resource: "system-directory-entries",
            ..
        })
    ));
}

#[cfg(any(unix, windows))]
#[test]
fn missing_system_font_roots_are_skipped_but_invalid_roots_remain_errors() {
    let root = Root::new();
    let real = root.0.join("fonts");
    fs::create_dir(&real).unwrap();
    let file = real.join("font.ttf");
    fs::rename(root.copy("Cousine-Regular.ttf"), &file).unwrap();
    let dangling = root.0.join("dangling");
    if !directory_alias(Path::new("missing"), &dangling) {
        return;
    }
    let control = OperationControl::new();
    let limits = NativeFontLimits::default();
    let roots = [real, root.0.join("missing"), dangling];
    let context = context_from_roots(&roots, limits.clone(), [], &control).unwrap();
    assert_eq!(context.face_count(), 1);

    let cycle = root.0.join("cycle");
    assert!(directory_alias(Path::new("cycle"), &cycle));
    for path in [cycle, file] {
        assert!(matches!(
            context_from_roots(&[path], limits.clone(), [], &control),
            Err(NativeFontError::Source { .. })
        ));
    }
}

#[cfg(any(unix, windows))]
#[test]
fn discovered_canonical_font_directory_replaced_by_a_symlink_is_rejected() {
    let root = Root::new();
    let real = root.0.join("fonts");
    fs::create_dir(&real).unwrap();
    fs::rename(root.copy("Cousine-Regular.ttf"), real.join("font.ttf")).unwrap();
    let control = OperationControl::new();
    let limits = NativeFontLimits::default();
    let context = context_from_roots(std::slice::from_ref(&real), limits, [], &control).unwrap();
    fs::rename(&real, root.0.join("moved-fonts")).unwrap();
    if !directory_alias(Path::new("moved-fonts"), &real) {
        return;
    }
    assert!(probe(&context, "Alias").is_err());
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Source { .. })
    ));
    assert_eq!(context.resident_font_bytes(), 0);
}

fn probe(context: &NativeFontContext, label: &str) -> HostMeasurementResult {
    probe_weight(context, label, "400")
}

fn probe_weight(context: &NativeFontContext, label: &str, weight: &str) -> HostMeasurementResult {
    let style = TextStyle {
        font_family: Some("Cousine".to_owned()),
        font_size: 20.0,
        font_weight: Some(weight.to_owned()),
        ..TextStyle::default()
    };
    context.measure(HostTextMeasurementRequest {
        operation: TextMeasurementOperation::SimpleBBoxWidth,
        phase: merman_render::environment::TextMeasurementPhase::SvgBBox,
        text: label,
        style: &style,
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    })
}

#[test]
fn explicit_and_discovered_files_share_one_admission_limit() {
    let root = Root::new();
    let regular = root.copy("Cousine-Regular.ttf");
    root.copy("Cousine-Bold.ttf");
    let control = OperationControl::new();
    let limits = NativeFontLimits {
        max_files: 1,
        ..Default::default()
    };
    let context =
        context_from_roots(std::slice::from_ref(&root.0), limits, [&regular], &control).unwrap();
    let resident = context.resident_font_bytes();
    assert!(probe(&context, "explicit").unwrap().is_some());
    assert!(probe_weight(&context, "discovered", "700").is_err());
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Limit {
            resource: "system-snapshot-files",
            actual: 2,
            limit: 1
        })
    ));
    assert_eq!(context.resident_font_bytes(), resident);
}

#[test]
fn separate_measurement_databases_cannot_reset_admitted_face_limits() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("Cousine-Bold.ttf");
    let context = context(
        &root,
        NativeFontLimits {
            max_faces: 1,
            ..Default::default()
        },
        &OperationControl::new(),
    )
    .unwrap();
    assert!(probe(&context, "first face").unwrap().is_some());
    assert!(probe_weight(&context, "second face", "700").is_err());
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Limit {
            resource: "font-faces",
            actual: 2,
            limit: 1
        })
    ));
}

#[test]
fn initial_and_snapshot_bytes_share_one_residency_limit() {
    let root = Root::new();
    let regular = root.copy("Cousine-Regular.ttf");
    let bold = root.copy("Cousine-Bold.ttf");
    let max_bytes = usize::try_from(
        fs::metadata(&regular).unwrap().len() + fs::metadata(&bold).unwrap().len() - 1,
    )
    .unwrap();
    let control = OperationControl::new();
    let limits = NativeFontLimits {
        max_bytes,
        ..Default::default()
    };
    let context =
        context_from_roots(std::slice::from_ref(&root.0), limits, [&regular], &control).unwrap();
    let resident = context.resident_font_bytes();
    assert!(probe_weight(&context, "bold", "700").is_err());
    assert!(matches!(
        context.check(),
        Err(NativeFontError::Limit {
            resource: "system-font-bytes",
            actual,
            limit,
        }) if actual == max_bytes + 1 && limit == max_bytes
    ));
    assert_eq!(context.resident_font_bytes(), resident);
}

#[test]
fn discovery_reuses_either_explicit_copy_after_the_files_are_removed() {
    let root = Root::new();
    let first = root.copy("Cousine-Regular.ttf");
    let second = root.0.join("copy.ttf");
    fs::copy(&first, &second).unwrap();
    let bytes = fs::read(&first).unwrap();
    let limits = NativeFontLimits {
        max_files: 2,
        max_bytes: bytes.len() * 2,
        ..Default::default()
    };
    let control = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(&first)
        .with_font_file(&second)
        .with_limits(limits.clone())
        .load(&control)
        .unwrap();
    fs::remove_file(&first).unwrap();
    fs::remove_file(&second).unwrap();
    let context = context.for_operation(&control);
    assert!(probe(&context, "initial copy").unwrap().is_some());
    assert_eq!(context.resident_font_bytes(), bytes.len());
}

#[test]
fn replacing_an_explicit_file_between_inputs_aborts_loading() {
    let root = Root::new();
    let path = root.copy("Cousine-Regular.ttf");
    let source = fonttide::FontSource::File(path.clone());
    let sources = std::iter::once(source.clone()).chain(std::iter::once_with(|| {
        fs::write(
            &path,
            include_bytes!("../../../tests/fonts/Cousine-Bold.ttf"),
        )
        .unwrap();
        source
    }));
    let control = OperationControl::new();
    let result = catalog_builder(&Default::default())
        .build_with_sources(sources, &checkpoint(&control, OperationPhase::Admission))
        .map_err(NativeFontError::from);
    assert!(
        matches!(result, Err(NativeFontError::Source { path: changed, .. }) if changed == path)
    );
}

#[test]
fn operation_forks_share_initial_bytes_and_reset_only_dynamic_snapshots() {
    let root = Root::new();
    let regular = root.copy("Cousine-Regular.ttf");
    let bold = root.copy("Cousine-Bold.ttf");
    let control = OperationControl::new();
    let limits = NativeFontLimits::default();
    let context =
        context_from_roots(std::slice::from_ref(&root.0), limits, [&regular], &control).unwrap();
    let initial_bytes = context.resident_font_bytes();
    assert!(probe_weight(&context, "bold", "700").unwrap().is_some());
    assert!(context.resident_font_bytes() > initial_bytes);
    let next = context.for_operation(&OperationControl::new());
    assert_eq!(next.resident_font_bytes(), initial_bytes);
    assert!(next.selected_faces().is_empty());
    fs::remove_file(regular).unwrap();
    fs::remove_file(bold).unwrap();
    assert!(probe(&next, "initial bytes survive").unwrap().is_some());
    assert_eq!(next.resident_font_bytes(), initial_bytes);
    assert!(
        probe_weight(&context, "admitted bold survives", "700")
            .unwrap()
            .is_some()
    );
    assert!(probe_weight(&next, "unadmitted bold fails", "700").is_err());
    assert!(context.check().is_ok());
}

#[test]
fn bounded_discovery_keeps_symbol_classification_after_releasing_source_bytes() {
    for fixture in ["MermanSymbolicTest.ttf", "MermanPictorialTest.ttf"] {
        let root = Root::new();
        let symbol = root.copy(fixture);
        fs::rename(symbol, root.0.join("0-symbol.ttf")).unwrap();
        root.copy("Cousine-Regular.ttf");
        let context =
            context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
        assert!(
            context
                .0
                .registry
                .catalog()
                .faces()
                .all(|face| face.initial_face().is_none())
        );
        assert_eq!(context.resident_font_bytes(), 0);
        let mut options = usvg::Options::default();
        let font_resolver = context.apply_to_usvg_options(&mut options);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="80"><text id="probe" x="0" y="40" font-family="serif">amA</text></svg>"#, &options, &resolvers).unwrap();
        let Some(usvg::Node::Text(text)) = tree.node_by_id("probe") else {
            panic!("ordinary text must be painted");
        };
        let selected: BTreeSet<_> = text
            .layouted()
            .iter()
            .flat_map(|span| &span.positioned_glyphs)
            .map(|glyph| super::super::tests::face_post_script_name(&tree, glyph.font))
            .collect();
        assert_eq!(selected, BTreeSet::from(["Cousine-Regular".to_owned()]));
        assert_eq!(context.0.registry.stats().snapshot_files, 1);
    }
}

#[test]
fn bounded_glyph_fallback_skips_symbolic_faces_before_snapshot_admission() {
    for fixture in ["MermanSymbolicTest.ttf", "MermanPictorialTest.ttf"] {
        for include_text_fallback in [false, true] {
            let root = Root::new();
            let symbol = root.copy(fixture);
            fs::rename(symbol, root.0.join("0-symbol.ttf")).unwrap();
            if include_text_fallback {
                root.copy("Cousine-Regular.ttf");
            }
            let control = OperationControl::new();
            let primary = root.copy("NotoSans-Latin-subset.ttf");
            let context = context_from_roots(
                std::slice::from_ref(&root.0),
                Default::default(),
                [&primary],
                &control,
            )
            .unwrap();
            let mut options = usvg::Options::default();
            let font_resolver = context.apply_to_usvg_options(&mut options);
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
            let selected: BTreeSet<_> = text
                .layouted()
                .iter()
                .flat_map(|span| &span.positioned_glyphs)
                .map(|glyph| super::super::tests::face_post_script_name(&tree, glyph.font))
                .collect();
            let mut expected = BTreeSet::from(["NotoSans-Regular".to_owned()]);
            if include_text_fallback {
                expected.insert("Cousine-Regular".to_owned());
            }
            assert_eq!(selected, expected);
            assert_eq!(
                context.0.registry.stats().snapshot_files,
                usize::from(include_text_fallback)
            );
            context.check().unwrap();
        }
    }
}

#[test]
fn catalog_has_no_file_sources_or_resident_system_bytes() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("Cousine-Bold.ttf");
    let context = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    assert!(context.uses_system_fonts());
    assert_eq!(context.face_count(), 2);
    assert_eq!(context.resident_font_bytes(), 0);
    assert!(
        context
            .0
            .registry
            .catalog()
            .faces()
            .all(|face| face.initial_face().is_none())
    );
    assert!(context.0.database.faces().next().is_none());
    assert!(probe(&context, "AV measurement").unwrap().is_some());
    assert!(context.resident_font_bytes() > 0);
    assert_eq!(context.0.registry.stats().snapshot_files, 1);
}

#[test]
fn snapshot_stays_stable_after_source_is_changed_or_removed() {
    let root = Root::new();
    let path = root.copy("Cousine-Regular.ttf");
    let context = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    let Some(HostTextMeasurement::Length(before)) = probe(&context, "AV").unwrap() else {
        panic!("expected scalar width")
    };
    fs::write(&path, b"changed").unwrap();
    assert!(probe(&context, "VA").unwrap().is_some());
    fs::remove_file(&path).unwrap();
    let Some(HostTextMeasurement::Length(after)) = probe(&context, "AV").unwrap() else {
        panic!("expected scalar width")
    };
    assert_eq!(after, before);
    let mut options = usvg::Options::default();
    let font_resolver = context.apply_to_usvg_options(&mut options);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="30"><text x="0" y="20" font-family="Cousine">Paint</text></svg>"#, &options, &resolvers).unwrap();
    assert!(!tree.root().children().is_empty());
    let used_fonts: BTreeSet<_> = tree
        .root()
        .children()
        .iter()
        .filter_map(|node| match node {
            usvg::Node::Text(text) => Some(text),
            _ => None,
        })
        .flat_map(|text| text.layouted().iter())
        .flat_map(|span| span.positioned_glyphs.iter())
        .map(|glyph| glyph.font)
        .collect();
    assert_eq!(used_fonts.len(), 1);
    assert!(used_fonts.iter().all(|&key| tree.font(key).is_some()));
    assert!(context.check().is_ok());
}

#[test]
fn changed_or_unreadable_unsnapshotted_sources_fail_closed() {
    for remove in [false, true] {
        let root = Root::new();
        let path = root.copy("Cousine-Regular.ttf");
        let context =
            context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
        if remove {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, b"changed").unwrap();
        }
        assert!(probe(&context, "AV").is_err());
        assert!(context.check().is_err());
    }
}

#[test]
fn discovery_uses_scan_budget_while_selected_bytes_use_residency_budget() {
    let root = Root::new();
    let font = root.copy("Cousine-Regular.ttf");
    let byte_count = usize::try_from(fs::metadata(&font).unwrap().len()).unwrap();
    let limits = NativeFontLimits {
        max_bytes: byte_count - 1,
        max_system_scan_bytes: byte_count,
        ..Default::default()
    };
    let fonts = context(&root, limits.clone(), &OperationControl::new()).unwrap();
    assert_eq!(fonts.resident_font_bytes(), 0);
    fonts.check().unwrap();
    assert!(probe(&fonts, "AV").is_err());
    assert!(matches!(
        fonts.check(),
        Err(NativeFontError::Limit {
            resource: "system-font-bytes",
            actual,
            limit,
        }) if actual == byte_count && limit == byte_count - 1
    ));
    assert_eq!(fonts.resident_font_bytes(), 0);
    assert!(matches!(
        context(
            &root,
            NativeFontLimits {
                max_system_scan_bytes: byte_count - 1,
                ..limits
            },
            &OperationControl::new(),
        ),
        Err(NativeFontError::Limit {
            resource: "system-scan-bytes",
            actual,
            limit,
        }) if actual == byte_count && limit == byte_count - 1
    ));
}

#[test]
fn discovery_and_snapshot_limits_are_independent() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("Cousine-Bold.ttf");
    assert!(matches!(
        context(
            &root,
            NativeFontLimits {
                max_system_files: 1,
                ..Default::default()
            },
            &OperationControl::new()
        ),
        Err(NativeFontError::Limit {
            resource: "system-files",
            ..
        })
    ));
    assert!(
        context(
            &root,
            NativeFontLimits {
                max_system_scan_bytes: 1,
                ..Default::default()
            },
            &OperationControl::new()
        )
        .is_err()
    );
    assert!(
        context(
            &root,
            NativeFontLimits {
                max_system_faces: 1,
                ..Default::default()
            },
            &OperationControl::new()
        )
        .is_err()
    );
    assert!(
        context(
            &root,
            NativeFontLimits {
                max_directory_entries: 1,
                ..Default::default()
            },
            &OperationControl::new()
        )
        .is_err()
    );
    let context = context(
        &root,
        NativeFontLimits {
            max_files: 0,
            ..Default::default()
        },
        &OperationControl::new(),
    )
    .unwrap();
    assert!(probe(&context, "AV").is_err());
}

#[test]
fn bounded_system_scan_skips_oversized_single_source_before_reading() {
    let root = Root::new();
    let small = root.copy("Cousine-Regular.ttf");
    let small_bytes = usize::try_from(fs::metadata(&small).unwrap().len()).unwrap();
    let oversized = root.0.join("AA-Oversized.ttf");
    fs::write(&oversized, vec![0_u8; small_bytes + 8192]).unwrap();

    let control = OperationControl::new();
    let limits = NativeFontLimits {
        max_single_source_bytes: small_bytes,
        max_system_scan_bytes: small_bytes,
        ..Default::default()
    };
    let fonts = context(&root, limits, &control)
        .expect("oversized system file should be skipped before reserving scan bytes");
    assert_eq!(fonts.face_count(), 1);
    assert!(probe(&fonts, "AV").unwrap().is_some());
    fonts.check().unwrap();

    let all_skipped = NativeFontLimits {
        max_single_source_bytes: small_bytes - 1,
        ..Default::default()
    };
    assert!(matches!(
        context(&root, all_skipped.clone(), &control),
        Err(NativeFontError::EmptyFontSet)
    ));

    // Explicit inputs are bounded by `max_bytes`, not `max_single_source_bytes`.
    let explicit = NativeFontOptions::default()
        .with_font_file(&small)
        .with_limits(all_skipped)
        .load(&control)
        .expect("explicit font file should ignore system-scan single-source cap");
    assert_eq!(explicit.face_count(), 1);
}

#[test]
fn cancellation_and_fatal_state_are_operation_local() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    let cancelled = OperationControl::new();
    cancelled.cancel();
    assert!(matches!(
        context(&root, NativeFontLimits::default(), &cancelled),
        Err(NativeFontError::Operation(_))
    ));
    let control = OperationControl::new();
    let context = context(&root, NativeFontLimits::default(), &control).unwrap();
    let next = context.for_operation(&OperationControl::new());
    control.cancel();
    assert!(probe(&context, "AV").is_err());
    assert!(probe(&next, "AV").unwrap().is_some());
}

#[test]
fn export_resolver_observes_active_control_without_resetting_shared_snapshots() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    let context = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    assert!(probe(&context, "AV").unwrap().is_some());
    let resident = context.resident_font_bytes();
    let active = OperationControl::new();
    active.cancel();
    let mut options = usvg::Options::default();
    let font_resolver = context.apply_to_usvg_options_controlled(&mut options, &active);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    let _ = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="30"><text x="0" y="20" font-family="Cousine">Paint</text></svg>"#,
        &options,
        &resolvers,
    );
    assert!(context.check().is_err());
    assert_eq!(context.resident_font_bytes(), resident);
}

#[test]
fn missing_coverage_does_not_load_every_font() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("Cousine-Bold.ttf");
    let context = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    assert!(probe(&context, "\u{10ffff}").unwrap().is_none());
    assert_eq!(context.0.registry.stats().snapshot_files, 1);
}

#[test]
fn mixed_script_fallback_materializes_only_actual_faces() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("Cousine-Bold.ttf");
    root.copy("NotoSansSC-subset.ttf");
    let context = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    assert!(probe(&context, "A\u{4e2d}V").unwrap().is_some());
    assert_eq!(context.0.registry.stats().snapshot_files, 2);
    assert_eq!(context.selected_faces().len(), 2);
    assert!(context.check().is_ok());
}

#[test]
fn fallback_selection_matches_measurement_independently_of_paint_order() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("NotoSans-Latin-subset.ttf");
    root.copy("NotoSansSC-subset.ttf");
    let shared = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    let style = TextStyle {
        font_family: Some("Noto Sans SC".to_owned()),
        font_size: 20.0,
        font_weight: Some("400".to_owned()),
        ..TextStyle::default()
    };
    let other = r#"<text font-family="Noto Sans" x="0" y="20">A</text>"#;
    for (before, after) in [(other, ""), ("", other), ("", "")] {
        let active = shared.for_operation(&OperationControl::new());
        let measured = active
            .measure(HostTextMeasurementRequest {
                operation: TextMeasurementOperation::CanvasMeasureTextWidth,
                phase: merman_render::environment::TextMeasurementPhase::ComputedLength,
                text: "A",
                style: &style,
                max_width: None,
                wrap_mode: WrapMode::SvgLike,
            })
            .unwrap()
            .unwrap();
        let HostTextMeasurement::Length(expected) = measured else {
            panic!("expected computed length, got {measured:?}");
        };
        assert_eq!(active.selected_faces(), ["Cousine-Regular#0"]);
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60" font-size="20">{before}<text id="left" font-family="Noto Sans SC" x="100" y="40">A</text><text id="right" font-family="Noto Sans SC" text-anchor="end" x="100" y="40">A</text>{after}</svg>"#,
        );
        let mut options = usvg::Options::default();
        let font_resolver = active.apply_to_usvg_options(&mut options);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&source, &options, &resolvers).unwrap();
        let Some(usvg::Node::Text(left)) = tree.node_by_id("left") else {
            panic!("missing left text");
        };
        let Some(usvg::Node::Text(right)) = tree.node_by_id("right") else {
            panic!("missing right text");
        };
        let painted = f64::from(left.bounding_box().x() - right.bounding_box().x()).abs();
        assert!(
            (expected - painted).abs() < 0.001,
            "measurement={expected}, paint={painted}, before={before:?}, after={after:?}"
        );
        for text in [left, right] {
            for glyph in text
                .layouted()
                .iter()
                .flat_map(|span| &span.positioned_glyphs)
            {
                assert_eq!(
                    super::super::tests::face_post_script_name(&tree, glyph.font),
                    "Cousine-Regular"
                );
            }
        }
        active.check().unwrap();
    }
}

#[test]
fn explicit_faces_precede_system_duplicates() {
    let root = Root::new();
    let path = root.copy("Cousine-Regular.ttf");
    let control = OperationControl::new();
    let limits = NativeFontLimits::default();
    let context =
        context_from_roots(std::slice::from_ref(&root.0), limits, [&path], &control).unwrap();
    assert_eq!(context.face_count(), 1);
    assert_eq!(context.0.registry.catalog().stats().scanned_faces, 0);
    assert!(context.resident_font_bytes() > 0);
}

#[test]
fn discovery_export_reports_family_glyph_and_unresolved_fallbacks() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    root.copy("NotoSansSC-subset.ttf");
    let control = OperationControl::new();
    let context = context(&root, NativeFontLimits::default(), &control).unwrap();
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="100"><text x="0" y="20" font-family="__missing__">AVA</text><text x="0" y="40" font-family="Cousine">中文&#x10ffff;</text></svg>"#;
    let mut options = usvg::Options::default();
    let (font_resolver, observer) =
        context.apply_to_usvg_options_for_export(&mut options, &control);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let seed = crate::font_environment::ExportFontPlanSeed::from_context(
        observer.clone(),
        crate::ExportFontMode::NativeContext,
    );
    let tree = usvg::Tree::from_str(source, &options, &resolvers).unwrap();
    context.check().unwrap();
    assert!(!tree.root().children().is_empty());
    assert!(observer.family_fallback_used());
    assert!(observer.glyph_fallback_used());
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    {
        let plan = seed
            .finish_with_tree(&tree, &merman_model::OperationControl::new())
            .unwrap();
        assert!(plan.used_system_fonts());
        assert!(plan.family_fallback_used());
        assert!(plan.glyph_fallback_used());
        assert!(plan.unresolved_glyph_fallback());
        assert!(!plan.unresolved_font_request());
        assert_eq!(plan.unclassified_face_count(), 0);
        assert!(plan.notdef_glyph_count() > 0);
    }
}

#[test]
fn discovery_export_failure_retains_omission_without_admitting_candidate() {
    let root = Root::new();
    let font_path = root.copy("Cousine-Regular.ttf");
    let control = OperationControl::new();
    let context = context(&root, NativeFontLimits::default(), &control).unwrap();
    fs::remove_file(font_path).unwrap();
    let mut options = usvg::Options::default();
    let (font_resolver, observer) =
        context.apply_to_usvg_options_for_export(&mut options, &control);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="0" y="20" font-family="Cousine">AVA</text></svg>"#, &options, &resolvers).unwrap();
    assert!(
        context.check().is_err(),
        "a discovered source failure must remain terminal"
    );
    assert!(tree.root().text_font_omissions().0);
    assert!(observer.admitted_faces().unwrap().is_empty());
    assert!(!observer.family_fallback_used());
    assert!(tree.root().children().is_empty());
}

#[test]
fn export_observer_classifies_dynamically_admitted_system_glyphs() {
    let root = Root::new();
    root.copy("Cousine-Regular.ttf");
    let control = OperationControl::new();
    let context = context(&root, NativeFontLimits::default(), &control).unwrap();
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="0" y="20" font-family="Cousine">AVA</text></svg>"#;
    let mut options = usvg::Options::default();
    let (font_resolver, observer) =
        context.apply_to_usvg_options_for_export(&mut options, &control);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let seed = crate::font_environment::ExportFontPlanSeed::from_context(
        observer.clone(),
        crate::ExportFontMode::NativeContext,
    );
    let tree = usvg::Tree::from_str(source, &options, &resolvers)
        .expect("bounded system fixture parses through export resolver");
    let glyphs = tree
        .root()
        .children()
        .iter()
        .filter_map(|node| match node {
            usvg::Node::Text(text) => Some(text),
            _ => None,
        })
        .flat_map(|text| text.layouted().iter())
        .flat_map(|span| span.positioned_glyphs.iter())
        .collect::<Vec<_>>();
    assert!(!glyphs.is_empty(), "fixture must shape visible glyphs");
    let admitted = observer.admitted_faces().unwrap();
    assert!(
        glyphs
            .iter()
            .all(|glyph| { admitted.get(&glyph.font) == Some(&NativeExportFontSource::System) })
    );
    drop(admitted);
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    {
        let plan = seed
            .finish_with_tree(&tree, &merman_model::OperationControl::new())
            .unwrap();
        assert!(plan.used_system_fonts());
        assert_eq!(plan.unclassified_face_count(), 0);
    }
}

#[test]
fn export_observer_keeps_explicit_faces_caller_owned_with_discovery_enabled() {
    let root = Root::new();
    let explicit = root.copy("Cousine-Regular.ttf");
    let control = OperationControl::new();
    let limits = NativeFontLimits::default();
    let context =
        context_from_roots(std::slice::from_ref(&root.0), limits, [&explicit], &control).unwrap();
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="0" y="20" font-family="Cousine">AVA</text></svg>"#;
    let mut options = usvg::Options::default();
    let (font_resolver, observer) =
        context.apply_to_usvg_options_for_export(&mut options, &control);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let seed = crate::font_environment::ExportFontPlanSeed::from_context(
        observer.clone(),
        crate::ExportFontMode::NativeContext,
    );
    let tree = usvg::Tree::from_str(source, &options, &resolvers)
        .expect("explicit fixture parses through discovery resolver");
    let glyphs = tree
        .root()
        .children()
        .iter()
        .filter_map(|node| match node {
            usvg::Node::Text(text) => Some(text),
            _ => None,
        })
        .flat_map(|text| text.layouted().iter())
        .flat_map(|span| span.positioned_glyphs.iter())
        .collect::<Vec<_>>();
    assert!(!glyphs.is_empty(), "fixture must shape visible glyphs");
    let admitted = observer.admitted_faces().unwrap();
    assert!(
        glyphs
            .iter()
            .all(|glyph| { admitted.get(&glyph.font) == Some(&NativeExportFontSource::Caller) })
    );
    drop(admitted);
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    {
        let plan = seed
            .finish_with_tree(&tree, &merman_model::OperationControl::new())
            .unwrap();
        assert!(!plan.used_system_fonts());
        assert_eq!(plan.unclassified_face_count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn discovered_symlinks_are_skipped_and_replaced_sources_rejected() {
    let root = Root::new();
    let path = root.copy("Cousine-Regular.ttf");
    std::os::unix::fs::symlink(&path, root.0.join("linked.ttf")).unwrap();
    let context = context(&root, NativeFontLimits::default(), &OperationControl::new()).unwrap();
    assert_eq!(context.face_count(), 1);
    let target = root.0.join("font-copy.ttf");
    fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(probe(&context, "AV").is_err());
}
