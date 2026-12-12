use std::{error::Error as _, sync::Arc};

use crate::{
    Abort, Catalog, CheckpointFn, ClusterQuery, Error, ErrorKind, FontLimits, FontQuery,
    FontRegistry, FontWeight, GenericFamily, LimitExceeded, MatchSource, NoopCheckpoint,
    ResourceKind, Stage, Variation,
    test_font::{collection, font, names, put_u16, put_u32, sfnt, tables},
};

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
mod filesystem;
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
mod scan;

#[test]
fn checkpoints_can_read_registry_counters_during_selection_and_fork() {
    use std::cell::Cell;

    let bytes = font("Tide", 400, &[('a', 1)]);
    let len = bytes.len();
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(bytes)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let checks = Cell::new(0);
    let inspect = CheckpointFn::new(|_| {
        assert_eq!(registry.stats().admitted_faces, 1);
        assert_eq!(registry.resident_font_bytes(), len);
        checks.set(checks.get() + 1);
        Ok(())
    });
    assert!(
        registry
            .resolve(&FontQuery::new(["Tide"]), &inspect)
            .unwrap()
            .is_some()
    );
    assert!(checks.get() > 1);
    let fork = registry.fork_snapshot_with(&inspect).unwrap();
    assert_eq!(fork.stats(), registry.stats());
    assert_eq!(fork.stats().pinned_selections, 1);
}

#[cfg(feature = "cluster-fallback")]
#[test]
fn static_fallback_tries_the_authored_stack_and_style_before_other_faces() {
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(font("First", 400, &[('a', 1)]))
            .with_source(font("Preferred", 400, &[('a', 1)]))
            .with_source(font("Preferred", 700, &[('a', 1)]))
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let mut font = FontQuery::new(["Preferred", "First"]);
    font.weight = FontWeight(700);
    let query = ClusterQuery {
        font: Some(&font),
        ..ClusterQuery::new("a")
    };
    let selected = registry
        .resolve_fallback(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(selected.face.metadata().family(), Some("Preferred"));
    assert_eq!(selected.face.metadata().weight, FontWeight(700));
}

#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
#[test]
#[ignore = "requires the Apple system Han fallback"]
fn default_cluster_query_uses_platform_without_an_authored_family_or_base() {
    let platform = crate::PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let query = ClusterQuery::new("中");
    let selected = registry
        .resolve_fallback(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(selected.source, MatchSource::Platform);
    assert!(crate::coverage::may_shape_cluster(&selected.face, &query));
}

#[cfg(all(
    feature = "platform-query",
    feature = "system-scan",
    target_vendor = "apple"
))]
#[test]
#[ignore = "requires the Apple Helvetica family"]
fn mixed_sources_follow_author_order_before_source_priority() {
    let root = crate::test_font::TempDir::new();
    std::fs::write(
        root.path().join("scan.ttf"),
        font("Tide Scan", 400, &[('A', 1)]),
    )
    .unwrap();
    let platform = crate::PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(font("Tide Caller", 400, &[('A', 1)]))
            .with_system_scanner(crate::SystemScanner::from_roots([root.path()]))
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    for (families, expected) in [
        (
            ["Tide Scan", "Tide Caller", "Helvetica"],
            MatchSource::SystemScan,
        ),
        (
            ["Helvetica", "Tide Scan", "Tide Caller"],
            MatchSource::Platform,
        ),
        (
            ["Tide Caller", "Helvetica", "Tide Scan"],
            MatchSource::Explicit,
        ),
    ] {
        let selected = registry
            .resolve(&FontQuery::new(families), &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(selected.source, expected);
    }
}

#[test]
fn shadowed_memory_digest_is_seen_without_retaining_its_blob() {
    let first = font("Tide", 400, &[('a', 1)]);
    let shadowed = font("Tide", 400, &[('b', 1)]);
    let distinct = font("Tide", 700, &[('b', 1)]);
    let resident = first.len() + distinct.len();
    let total = resident + 2 * shadowed.len();
    let catalog = Catalog::builder()
        .with_limits(FontLimits {
            max_faces: 2,
            ..Default::default()
        })
        .build_with_sources(
            [first, shadowed.clone(), distinct, shadowed],
            &NoopCheckpoint,
        )
        .unwrap();
    let stats = catalog.stats();
    assert_eq!(stats.input_files, 4);
    assert_eq!(stats.input_bytes, total);
    assert_eq!(stats.initial_faces, 2);
    assert_eq!(stats.initial_resident_bytes, resident);
    assert_eq!(catalog.0.blobs.len(), 2);
}

#[test]
fn input_byte_and_source_limits_count_duplicates_before_deduplication() {
    let bytes = font("Tide", 400, &[('a', 1)]);
    let attempts = || {
        Catalog::builder()
            .with_source(bytes.clone())
            .with_source(bytes.clone())
    };
    let files = FontLimits {
        max_files: 1,
        ..FontLimits::default()
    };
    assert_eq!(
        attempts()
            .with_limits(files)
            .build(&NoopCheckpoint)
            .unwrap_err()
            .resource_limit(),
        Some(&LimitExceeded {
            resource: ResourceKind::Files,
            actual: 2,
            limit: 1
        })
    );
    let len = bytes.len();
    let input = FontLimits {
        max_bytes: 2 * len - 1,
        ..FontLimits::default()
    };
    assert_eq!(
        attempts()
            .with_limits(input)
            .build(&NoopCheckpoint)
            .unwrap_err()
            .resource_limit(),
        Some(&LimitExceeded {
            resource: ResourceKind::FontBytes,
            actual: 2 * len,
            limit: 2 * len - 1
        })
    );
    let catalog = attempts().build(&NoopCheckpoint).unwrap();
    assert_eq!(catalog.stats().input_bytes, 2 * len);
    assert_eq!(catalog.stats().initial_resident_bytes, len);
    assert_eq!(catalog.face_count(), 1);
}

#[test]
fn parses_localized_family_aliases_and_matches_weights_in_css_order() {
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(font("Tidé", 400, &[('a', 1)]))
            .with_source(font("Tidé", 480, &[('b', 1)]))
            .with_source(font("Tidé", 510, &[('c', 1)]))
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let mut query = FontQuery::new(["missing", "TIDÉ"]);
    query.weight = FontWeight(450);
    let selected = registry.resolve(&query, &NoopCheckpoint).unwrap().unwrap();
    assert_eq!(selected.face.metadata().weight, FontWeight(480));
    assert_eq!(
        selected.face.metadata().families[0].language.as_deref(),
        Some("en-US")
    );
    assert_eq!(selected.source, MatchSource::Explicit);
    assert!(!selected.family_fallback_used);
    assert!(
        registry
            .resolve(&FontQuery::new(["missing"]), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    let mut query = FontQuery::new(["missing"]);
    query.family_fallback = Some(GenericFamily::SansSerif);
    assert!(
        registry
            .resolve(&query, &NoopCheckpoint)
            .unwrap()
            .unwrap()
            .family_fallback_used
    );
}

#[test]
fn name_table_language_tags_preserve_localized_typographic_aliases() {
    let mut names = names(&[(16, "潮汐"), (1, "Tide Legacy"), (16, "Tide")]);
    let storage = usize::from(u16::from_be_bytes(names[4..6].try_into().unwrap()));
    let tag: Vec<_> = "zh-Hant"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let tag_offset = (names.len() - storage) as u16;
    names.splice(
        storage..storage,
        [1u16, tag.len() as u16, tag_offset]
            .into_iter()
            .flat_map(u16::to_be_bytes),
    );
    names.extend(tag);
    put_u16(&mut names, 0, 1);
    put_u16(&mut names, 4, (storage + 6) as u16);
    put_u16(&mut names, 10, 0x8000);
    let mut parts = tables("Tide", 400, &[]);
    parts.iter_mut().find(|(tag, _)| tag == b"name").unwrap().1 = names;
    let catalog = Catalog::builder()
        .with_source(sfnt(&parts))
        .build(&NoopCheckpoint)
        .unwrap();
    let metadata = catalog.initial_faces()[0].metadata();
    let families: Vec<_> = metadata
        .families
        .iter()
        .map(|family| (family.name.as_str(), family.language.as_deref()))
        .collect();
    assert_eq!(
        families,
        [
            ("Tide", Some("en-US")),
            ("潮汐", Some("zh-Hant")),
            ("Tide Legacy", Some("en-US"))
        ]
    );
    let registry = FontRegistry::new(catalog);
    assert!(
        registry
            .resolve(&FontQuery::new(["潮汐"]), &NoopCheckpoint)
            .unwrap()
            .is_some()
    );
}

#[test]
fn exact_admission_checks_catalog_origin_and_preserves_collection_index() {
    let bytes = collection(&[
        font("First", 400, &[('a', 1)]),
        font("Second", 400, &[('b', 1)]),
    ]);
    let catalog = Catalog::builder()
        .with_source(bytes.clone())
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog.clone());
    let second = catalog.faces().nth(1).unwrap();
    assert!(second.covers_scalar('b'));
    let resolved = registry.admit(second, &NoopCheckpoint).unwrap();
    assert_eq!(resolved.face_index(), 1);
    assert_eq!(resolved.bytes(), &bytes);
    assert!(Arc::ptr_eq(
        &resolved.data().shared_bytes(),
        &catalog.initial_faces()[0].data().shared_bytes()
    ));
    let other = Catalog::builder()
        .with_source(bytes)
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(
        registry
            .admit(other.faces().next().unwrap(), &NoopCheckpoint)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQuery
    );
    assert_eq!(registry.stats().pinned_selections, 0);
}

#[test]
fn rejects_declared_collection_count_and_aliased_cmap_limits() {
    let mut declared = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x00".to_vec();
    put_u32(&mut declared, 8, u32::MAX);
    assert_eq!(
        Catalog::builder()
            .with_source(declared)
            .build(&NoopCheckpoint)
            .unwrap_err()
            .resource_limit()
            .unwrap()
            .resource,
        ResourceKind::FontFaces
    );
    let mut parts = tables("Tide", 400, &[('a', 1)]);
    let cmap = &mut parts.iter_mut().find(|(tag, _)| tag == b"cmap").unwrap().1;
    let nominal = cmap.split_off(12);
    cmap.resize(4 + 33 * 8, 0);
    put_u16(cmap, 2, 33);
    for index in 0..33 {
        put_u16(cmap, 4 + index * 8, 3);
        put_u16(cmap, 6 + index * 8, 10);
        put_u32(cmap, 8 + index * 8, 4 + 33 * 8);
    }
    cmap.extend(nominal);
    let error = Catalog::builder()
        .with_source(sfnt(&parts))
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        error.resource_limit(),
        Some(&LimitExceeded {
            resource: ResourceKind::SystemCmapSubtables,
            actual: 33,
            limit: 32
        })
    );
}

#[derive(Debug)]
struct HostStop(u16);
impl std::fmt::Display for HostStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ledger {}", self.0)
    }
}
impl std::error::Error for HostStop {}

#[test]
fn abort_preserves_host_error_and_precedes_input_and_query_validation() {
    let host = CheckpointFn::new(|stage| {
        assert_eq!(stage, Stage::Admission);
        Err(Abort::Host(Box::new(HostStop(42))))
    });
    let error = Catalog::builder()
        .with_source(vec![0])
        .build(&host)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Host);
    assert_eq!(
        error
            .source()
            .unwrap()
            .source()
            .unwrap()
            .downcast_ref::<HostStop>()
            .unwrap()
            .0,
        42
    );
    let Error::Aborted(Abort::Host(cause)) = error else {
        panic!("expected owned host error")
    };
    assert_eq!(cause.downcast::<HostStop>().unwrap().0, 42);
    let cancel = crate::CancellationToken::new();
    cancel.clone().cancel();
    let registry = FontRegistry::new(Catalog::builder().build(&NoopCheckpoint).unwrap());
    assert_eq!(
        registry
            .resolve_fallback(&ClusterQuery::new(""), &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::Cancelled
    );
}

#[test]
fn pinned_selection_is_shared_on_fork_and_cancellation_still_wins_on_hits() {
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(font("Tide", 400, &[('a', 1)]))
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let query = FontQuery::new(["Tide"]);
    let picked = registry.resolve(&query, &NoopCheckpoint).unwrap().unwrap();
    let fork = registry.fork_snapshot().unwrap();
    let reused = fork.resolve(&query, &NoopCheckpoint).unwrap().unwrap();
    assert_eq!(picked.face.instance_key(), reused.face.instance_key());
    assert!(Arc::ptr_eq(
        &picked.face.data().shared_bytes(),
        &reused.face.data().shared_bytes()
    ));
    assert_eq!(fork.stats().pinned_selections, 1);
    assert_eq!(registry.for_operation().stats().pinned_selections, 0);
    let deadline = CheckpointFn::new(|_| Err(Abort::DeadlineExceeded));
    assert_eq!(
        fork.resolve(&query, &deadline).unwrap_err().kind(),
        ErrorKind::DeadlineExceeded
    );
    assert!(matches!(
        fork.fork_snapshot_with(&deadline),
        Err(Error::Aborted(Abort::DeadlineExceeded))
    ));
}

#[test]
fn selection_entry_and_byte_failures_do_not_publish_a_selection() {
    let attempt = |limits| {
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(font("Tide", 400, &[('a', 1)]))
                .with_limits(limits)
                .build(&NoopCheckpoint)
                .unwrap(),
        );
        let error = registry
            .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
            .unwrap_err();
        assert_eq!(registry.stats().pinned_selections, 0);
        assert_eq!(registry.fork_snapshot().unwrap().stats(), registry.stats());
        *error.resource_limit().unwrap()
    };
    assert_eq!(
        attempt(FontLimits {
            max_selection_entries: 0,
            ..FontLimits::default()
        }),
        LimitExceeded {
            resource: ResourceKind::SelectionEntries,
            actual: 1,
            limit: 0
        }
    );
    let bytes = attempt(FontLimits {
        max_selection_bytes: 0,
        ..FontLimits::default()
    });
    assert_eq!(bytes.resource, ResourceKind::SelectionBytes);
    assert!(bytes.actual > 0);
}

#[test]
fn misses_are_bounded_by_entries_and_bytes() {
    for (entries, bytes, expected) in [(1, 4096, 1), (4, 0, 0)] {
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_limits(FontLimits {
                    max_cache_entries: entries,
                    max_cache_bytes: bytes,
                    ..FontLimits::default()
                })
                .build(&NoopCheckpoint)
                .unwrap(),
        );
        for name in ["one", "two", "one"] {
            assert!(
                registry
                    .resolve(&FontQuery::new([name]), &NoopCheckpoint)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(registry.stats().cached_misses, expected);
        assert_eq!(
            registry.fork_snapshot().unwrap().stats().cached_misses,
            expected
        );
    }
}

#[test]
fn concurrent_identical_queries_pin_once() {
    let bytes = font("Tide", 400, &[('a', 1)]);
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(bytes)
            .with_limits(FontLimits {
                max_selection_entries: 1,
                ..FontLimits::default()
            })
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert!(
                    registry
                        .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
                        .unwrap()
                        .is_some()
                )
            });
        }
    });
    assert_eq!(registry.stats().pinned_selections, 1);
}

#[test]
fn fallback_does_not_exclude_other_instances_of_the_same_face() {
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(font("Tide", 400, &[('a', 1)]))
            .with_source(font("Wave", 400, &[('a', 1)]))
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let face = &registry.catalog().initial_faces()[0];
    assert!(face.with_instance(&[], f32::NAN).is_err());
    assert!(
        face.with_instance(&[Variation::new(*b"wght", 600.0)], 1.0)
            .is_err()
    );
    let scaled = face.with_instance(&[], 1.25).unwrap();
    assert_eq!(scaled.face_key(), face.face_key());
    assert_ne!(scaled.instance_key(), face.instance_key());
    let mut query = ClusterQuery::new("a");
    query.base = Some(&scaled);
    let selected = registry
        .resolve_fallback(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(selected.face.instance_key(), face.instance_key());
    query.excluded = std::slice::from_ref(face.instance_key());
    let selected = registry
        .resolve_fallback(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(selected.face.metadata().family(), Some("Wave"));
}

#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
#[test]
#[ignore = "requires the Apple Helvetica and Courier families"]
fn primary_requests_keep_distinct_core_text_origins_in_the_fork() {
    use super::{Pending, SelectionKey};
    use crate::platform::coretext::named;
    use crate::{FontStretch, FontStyle};

    let registry = FontRegistry::new(
        Catalog::builder()
            .with_source(font("Tide", 400, &[('a', 1)]))
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let base = registry.catalog().initial_faces()[0].clone();
    let native = |family| {
        named(
            family,
            FontWeight::NORMAL,
            FontStretch::Normal,
            FontStyle::Normal,
        )
        .unwrap()
    };
    let origins = [
        (FontQuery::new(["Helvetica"]), native("Helvetica")),
        (FontQuery::new(["Courier"]), native("Courier")),
    ];
    for (font, origin) in &origins {
        registry
            .select(
                SelectionKey::Primary(Arc::new(font.clone())),
                Stage::Query,
                &NoopCheckpoint,
                None,
                |_| {
                    let mut pending = Pending::matched(base.clone(), MatchSource::Platform, false);
                    pending.record.origin = Some(origin.clone());
                    Ok(Some(pending))
                },
            )
            .unwrap()
            .unwrap();
    }
    let fork = registry.fork_snapshot().unwrap();
    fork.with_state(|state| {
        for (font, origin) in origins {
            assert_eq!(
                state.native_origin(Some(&font), &base, &NoopCheckpoint)?,
                Some(origin)
            );
        }
        Ok(())
    })
    .unwrap();
}

fn variable_font(family: &str, weight: u16, post_script: &str, axes: &[[u8; 4]]) -> Vec<u8> {
    use crate::test_font::{names, put_u16, put_u32, sfnt, tables};

    let mut font_tables = tables(family, weight, &[('A', 1)]);
    for (tag, data) in &mut font_tables {
        if tag == b"name" {
            *data = names(&[(1, family), (2, "Regular"), (4, family), (6, post_script)]);
        }
    }
    let mut fvar = vec![0u8; 16 + axes.len() * 20];
    put_u16(&mut fvar, 0, 1);
    put_u16(&mut fvar, 4, 16);
    put_u16(&mut fvar, 6, 2);
    put_u16(&mut fvar, 8, axes.len() as u16);
    put_u16(&mut fvar, 10, 20);
    for (index, axis) in axes.iter().enumerate() {
        let base = 16 + index * 20;
        fvar[base..base + 4].copy_from_slice(axis);
        put_u32(&mut fvar, base + 4, 0);
        put_u32(&mut fvar, base + 8, 100 << 16);
        put_u32(&mut fvar, base + 12, 200 << 16);
        put_u16(&mut fvar, base + 18, 256);
    }
    font_tables.push((*b"fvar", fvar));
    sfnt(&font_tables)
}

#[test]
fn resolve_post_script_name_distinguishes_weights_and_caches_misses() {
    let catalog = Catalog::builder()
        .with_source(font("AvenirMock", 300, &[('A', 1)]))
        .with_source(font("AvenirMock", 500, &[('A', 1)]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    let light = registry
        .resolve_post_script_name("AvenirMock-300", &NoopCheckpoint)
        .unwrap()
        .expect("light PostScript face should resolve");
    let medium = registry
        .resolve_post_script_name("AvenirMock-500", &NoopCheckpoint)
        .unwrap()
        .expect("medium PostScript face should resolve");
    assert_eq!(light.face.metadata().weight, FontWeight(300));
    assert_eq!(medium.face.metadata().weight, FontWeight(500));
    assert_ne!(light.face.face_key(), medium.face.face_key());

    assert!(
        registry
            .resolve_post_script_name("UnknownXYZ-Missing", &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().cached_misses, 1);
    // Repeated lookup hits the negative cache.
    assert!(
        registry
            .resolve_post_script_name("UnknownXYZ-Missing", &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().cached_misses, 1);
}

#[test]
fn preferred_axes_selects_variable_face_over_static_peer_at_same_style() {
    let static_face = font("FlexSans", 400, &[('A', 1)]);
    let variable_face = variable_font("FlexSans", 400, "FlexSans-Variable", &[*b"opsz", *b"GRAD"]);
    let catalog = Catalog::builder()
        .with_source(static_face)
        .with_source(variable_face)
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.initial_faces().len(), 2);
    let registry = FontRegistry::new(catalog);

    let default_selected = registry
        .resolve(&FontQuery::new(["FlexSans"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(default_selected.face.metadata().weight, FontWeight(400));
    assert!(
        !default_selected
            .face
            .metadata()
            .has_variation_axis(*b"GRAD")
    );

    let axis_query = FontQuery::new(["FlexSans"]).with_preferred_axes([*b"GRAD", *b"opsz"]);
    let axis_selected = registry
        .resolve(&axis_query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(
        axis_selected.face.metadata().post_script_name.as_deref(),
        Some("FlexSans-Variable")
    );
    assert!(axis_selected.face.metadata().has_variation_axis(*b"GRAD"));
    assert!(axis_selected.face.metadata().has_variation_axis(*b"opsz"));
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn system_scanner_skips_files_exceeding_max_single_source_bytes_before_reading() {
    use crate::FontLimits;
    use crate::test_font::{TempDir, sfnt, tables};

    let dir = TempDir::new();
    let small_bytes = font("SmallFace", 400, &[('A', 1)]);
    let mut big_tables = tables("BigEmojiMock", 400, &[('A', 1)]);
    big_tables.push((*b"CBDT", vec![0xAA; 8192]));
    let big_bytes = sfnt(&big_tables);
    assert!(big_bytes.len() > small_bytes.len() + 4096);

    std::fs::write(dir.path().join("01_big.ttf"), &big_bytes).unwrap();
    std::fs::write(dir.path().join("02_small.ttf"), &small_bytes).unwrap();

    let limits = FontLimits {
        max_single_source_bytes: small_bytes.len() + 512,
        ..FontLimits::default()
    };
    let catalog = Catalog::builder()
        .with_limits(limits)
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
        .build(&NoopCheckpoint)
        .unwrap();

    assert_eq!(catalog.stats().skipped_oversized_files, 1);
    assert_eq!(catalog.stats().scanned_faces, 1);
    assert!(catalog.stats().system_scan_bytes <= small_bytes.len());

    let registry = FontRegistry::new(catalog);
    assert!(
        registry
            .resolve(&FontQuery::new(["BigEmojiMock"]), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    let small = registry
        .resolve(&FontQuery::new(["SmallFace"]), &NoopCheckpoint)
        .unwrap()
        .expect("normal sibling face must still resolve");
    assert_eq!(small.face.metadata().family(), Some("SmallFace"));
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn refresh_path_recovers_from_source_changed_without_rescanning_untouched_faces() {
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let keep_path = dir.path().join("keep.ttf");
    let hot_path = dir.path().join("hot.ttf");
    std::fs::write(&keep_path, font("KeepFamily", 400, &[('A', 1)])).unwrap();
    std::fs::write(&hot_path, font("HotFamily", 400, &[('A', 1)])).unwrap();

    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Admit the untouched face before mutating `hot.ttf`.
    let keep_before = registry
        .resolve(&FontQuery::new(["KeepFamily"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();

    // Mutate `hot.ttf` on disk: stale digest triggers `SourceChanged`.
    std::fs::write(&hot_path, font("HotFamily", 700, &[('A', 1), ('B', 2)])).unwrap();
    let err = registry
        .resolve(&FontQuery::new(["HotFamily"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), crate::ErrorKind::SourceChanged);

    // Refresh only `hot.ttf`: `HotFamily` recovers with updated weight 700 while
    // `KeepFamily` reuses the exact same resident bytes without reloading.
    let refreshed = registry.refresh_path(&hot_path, &NoopCheckpoint).unwrap();
    let hot_after = refreshed
        .resolve(&FontQuery::new(["HotFamily"]), &NoopCheckpoint)
        .unwrap()
        .expect("refreshed path should resolve");
    assert_eq!(hot_after.face.metadata().weight, FontWeight(700));
    let keep_after = refreshed
        .resolve(&FontQuery::new(["KeepFamily"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(
        &keep_before.face.data().shared_bytes(),
        &keep_after.face.data().shared_bytes()
    ));

    // Deleting the file and refreshing drops it cleanly without erroring.
    std::fs::remove_file(&hot_path).unwrap();
    let pruned = refreshed.refresh_path(&hot_path, &NoopCheckpoint).unwrap();
    assert!(
        pruned
            .resolve(&FontQuery::new(["HotFamily"]), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert!(
        pruned
            .resolve(&FontQuery::new(["KeepFamily"]), &NoopCheckpoint)
            .unwrap()
            .is_some()
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn refresh_path_preserves_retained_memory_sources_and_propagates_non_not_found_errors() {
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let explicit_path = dir.path().join("explicit.ttf");
    let scan_dir = dir.path().join("scan");
    std::fs::create_dir(&scan_dir).unwrap();
    let keep_path = scan_dir.join("keep.ttf");
    let hot_path = scan_dir.join("hot.ttf");
    std::fs::write(&explicit_path, font("ExplicitMem", 400, &[('A', 1)])).unwrap();
    std::fs::write(&keep_path, font("KeepMem", 400, &[('A', 1)])).unwrap();
    std::fs::write(&hot_path, font("HotMem", 400, &[('A', 1)])).unwrap();

    let catalog = Catalog::builder()
        .with_retained_memory_sources()
        .with_source(font("MemoryOnly", 400, &[('A', 1)]))
        .with_source(crate::FontSource::File(explicit_path.clone()))
        .with_system_scanner(crate::SystemScanner::from_roots([&scan_dir]))
        .build(&NoopCheckpoint)
        .unwrap();
    let initial_fp = catalog.initial_fingerprint();

    // Refreshing an unchanged explicit file keeps both retained memory faces and the fingerprint intact.
    let same = catalog
        .refresh_path(&explicit_path, &NoopCheckpoint)
        .unwrap();
    assert_eq!(same.initial_fingerprint(), initial_fp);

    // Replacing a scanned file updates its weight while keeping initial_fingerprint unchanged.
    std::fs::write(&hot_path, font("HotMem", 700, &[('A', 1), ('C', 3)])).unwrap();
    let scan_updated = same.refresh_path(&hot_path, &NoopCheckpoint).unwrap();
    assert_eq!(scan_updated.initial_fingerprint(), initial_fp);

    // Replacing an explicit file updates initial_fingerprint without dropping retained memory
    // sources or colliding with the old file digest.
    std::fs::write(&explicit_path, font("ExplicitMem", 600, &[('A', 1)])).unwrap();
    let updated = scan_updated
        .refresh_path(&explicit_path, &NoopCheckpoint)
        .unwrap();
    assert_ne!(updated.initial_fingerprint(), initial_fp);
    let registry = FontRegistry::new(updated.clone());
    assert!(
        registry
            .resolve(&FontQuery::new(["MemoryOnly"]), &NoopCheckpoint)
            .unwrap()
            .is_some()
    );
    let explicit = registry
        .resolve(&FontQuery::new(["ExplicitMem"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(explicit.face.metadata().weight, FontWeight(600));
    let hot = registry
        .resolve(&FontQuery::new(["HotMem"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(hot.face.metadata().weight, FontWeight(700));

    // A non-`NotFound` path error (passing a directory instead of a regular file) must fail
    // rather than silently removing faces.
    let err = updated
        .refresh_path(dir.path(), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), crate::ErrorKind::InvalidSource);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn registry_refresh_path_reconciles_limits_and_deduplicates_resident_bytes() {
    use crate::FontLimits;
    use crate::test_font::{TempDir, sfnt, tables};

    let dir = TempDir::new();
    let keep_path = dir.path().join("keep.ttf");
    let hot_path = dir.path().join("hot.ttf");
    let keep_bytes = font("KeepBudget", 400, &[('A', 1)]);
    let hot_bytes = font("HotBudget", 400, &[('A', 1)]);
    std::fs::write(&keep_path, &keep_bytes).unwrap();
    std::fs::write(&hot_path, &hot_bytes).unwrap();

    let limits = FontLimits {
        max_bytes: keep_bytes.len() + hot_bytes.len() + 256,
        ..FontLimits::default()
    };
    let catalog = Catalog::builder()
        .with_limits(limits)
        .with_source(crate::FontSource::File(keep_path.clone()))
        .with_source(crate::FontSource::File(hot_path.clone()))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let before = registry.stats();
    assert_eq!(
        before.unique_resident_font_bytes,
        keep_bytes.len() + hot_bytes.len()
    );

    // Replacing `hot.ttf` with a larger font that exceeds `max_bytes` must be rejected by
    // `FontRegistry::refresh_path` rather than silently bypassing `max_bytes`.
    let mut big_tables = tables("HotBudget", 700, &[('A', 1)]);
    big_tables.push((*b"PAD0", vec![0x55; 2048]));
    let big_bytes = sfnt(&big_tables);
    std::fs::write(&hot_path, &big_bytes).unwrap();
    let err = registry
        .refresh_path(&hot_path, &NoopCheckpoint)
        .err()
        .expect("oversized refreshed file should exceed max_bytes");
    assert_eq!(err.kind(), crate::ErrorKind::LimitExceeded);

    // Replacing `hot.ttf` with a same-size updated font succeeds and keeps exact deduplicated accounting.
    let small_updated = font("HotBudget", 700, &[('A', 1)]);
    std::fs::write(&hot_path, &small_updated).unwrap();
    let refreshed = registry.refresh_path(&hot_path, &NoopCheckpoint).unwrap();
    let stats = refreshed.stats();
    assert_eq!(
        stats.unique_resident_font_bytes,
        keep_bytes.len() + small_updated.len()
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn invalidate_path_prunes_authored_stacks_and_transfers_shared_stack_charge() {
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let a_path = dir.path().join("a.ttf");
    let b_path = dir.path().join("b.ttf");
    std::fs::write(&a_path, font("AlphaStack", 400, &[('A', 1)])).unwrap();
    std::fs::write(&b_path, font("BetaStack", 400, &[('B', 1)])).unwrap();

    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Repeated miss + invalidate cycles must clear cached misses cleanly without accumulating
    // stale entries or bytes.
    let base_miss = registry.stats().cached_miss_bytes;
    let base_sel = registry.stats().pinned_selection_bytes;
    for _ in 0..8 {
        assert!(
            registry
                .resolve(&FontQuery::new(["MissingStackFamily"]), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        assert!(registry.stats().cached_miss_bytes > base_miss);
        registry.invalidate_path(&a_path).unwrap();
        assert_eq!(registry.stats().cached_miss_bytes, base_miss);
        assert_eq!(registry.stats().pinned_selection_bytes, base_sel);
    }

    // Now test shared stack transfer: primary resolve hits AlphaStack ('A'), while glyph
    // fallback with the exact same FontQuery hits BetaStack ('B'). Both share one entry in
    // `authored_stacks`; invalidating `a_path` removes only AlphaStack's selection and must
    // transfer the shared stack charge cleanly to BetaStack's surviving selection, and then
    // invalidating `b_path` must return `pinned_selection_bytes` exactly to `base_sel`.
    let shared_stack = FontQuery::new(["AlphaStack", "BetaStack"]);
    let a_hit = registry
        .resolve(&shared_stack, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(a_hit.face.metadata().family(), Some("AlphaStack"));
    let mut fallback_query = crate::ClusterQuery::new("B");
    fallback_query.font = Some(&shared_stack);
    fallback_query.base = Some(&a_hit.face);
    let b_hit = registry
        .resolve_fallback(&fallback_query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(b_hit.face.metadata().family(), Some("BetaStack"));
    let after_both = registry.stats().pinned_selection_bytes;
    assert!(after_both > base_sel);
    registry.invalidate_path(&a_path).unwrap();
    let after_a_invalidated = registry.stats().pinned_selection_bytes;
    assert!(after_a_invalidated > base_sel);
    assert!(after_a_invalidated < after_both);
    registry.invalidate_path(&b_path).unwrap();
    assert_eq!(registry.stats().pinned_selection_bytes, base_sel);
}

#[cfg(all(unix, feature = "fs"))]
#[test]
fn directory_walk_skips_unreadable_root_only_when_requested() {
    use std::os::unix::fs::PermissionsExt;

    use crate::source::DirectoryWalk;
    use crate::test_font::TempDir;

    // Root users bypass POSIX mode bits, so skip cleanly if running as uid 0.
    let dir = TempDir::new();
    let blocked = dir.path().join("blocked");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = std::fs::read_dir(&blocked).is_ok();
    if readable_anyway {
        let _ = std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700));
        return;
    }

    let mut walk = DirectoryWalk {
        control: &NoopCheckpoint,
        stage: crate::Stage::Discovery,
        max_entries: 64,
        max_depth: 4,
        entries: 0,
    };
    assert!(walk.visit_root(&blocked, true, true, |_| Ok(())).is_ok());
    let err = walk
        .visit_root(&blocked, true, false, |_| Ok(()))
        .unwrap_err();
    assert_eq!(err.kind(), crate::ErrorKind::Io);

    let _ = std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700));
}

#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
#[test]
#[ignore = "requires Apple system Helvetica/Avenir fonts"]
fn core_text_post_script_lookup_and_family_enumeration_are_exact_and_fast() {
    let platform = crate::PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_platform(platform.clone())
            .build(&NoopCheckpoint)
            .unwrap(),
    );

    // Nonexistent PostScript name must return None quickly without scanning directories.
    let started = std::time::Instant::now();
    assert!(
        registry
            .resolve_post_script_name("UnknownXYZ-FonttideMissing-9999", &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(250),
        "native PostScript miss took {:?}",
        started.elapsed()
    );

    // Family face enumeration inspects metadata without admitting any font bytes.
    let faces = registry
        .platform_family_faces("Helvetica", &NoopCheckpoint)
        .unwrap();
    assert!(!faces.is_empty());
    assert_eq!(registry.stats().resident_font_bytes, 0);

    // Distinct PostScript names in the same family must resolve to distinct faces.
    if let (Some(light), Some(medium)) = (
        registry
            .resolve_post_script_name("Avenir-Light", &NoopCheckpoint)
            .unwrap(),
        registry
            .resolve_post_script_name("Avenir-Medium", &NoopCheckpoint)
            .unwrap(),
    ) {
        assert_eq!(
            light.face.metadata().post_script_name.as_deref(),
            Some("Avenir-Light")
        );
        assert_eq!(
            medium.face.metadata().post_script_name.as_deref(),
            Some("Avenir-Medium")
        );
        assert_ne!(light.face.face_key(), medium.face.face_key());
    }
}

fn variable_font_with_axes(
    family: &str,
    weight: u16,
    post_script: &str,
    axes: &[crate::VariationAxis],
) -> Vec<u8> {
    use crate::test_font::{names, put_u16, put_u32, sfnt, tables};

    let fixed_16_16 = |value: f32| (value * 65536.0).round() as i32 as u32;
    let mut font_tables = tables(family, weight, &[('A', 1)]);
    for (tag, data) in &mut font_tables {
        if tag == b"name" {
            *data = names(&[(1, family), (2, "Regular"), (4, family), (6, post_script)]);
        }
    }
    let mut fvar = vec![0u8; 16 + axes.len() * 20];
    put_u16(&mut fvar, 0, 1);
    put_u16(&mut fvar, 4, 16);
    put_u16(&mut fvar, 6, 2);
    put_u16(&mut fvar, 8, axes.len() as u16);
    put_u16(&mut fvar, 10, 20);
    for (index, axis) in axes.iter().enumerate() {
        let base = 16 + index * 20;
        fvar[base..base + 4].copy_from_slice(&axis.tag);
        put_u32(&mut fvar, base + 4, fixed_16_16(axis.min_value));
        put_u32(&mut fvar, base + 8, fixed_16_16(axis.default_value));
        put_u32(&mut fvar, base + 12, fixed_16_16(axis.max_value));
        put_u16(&mut fvar, base + 18, 256);
    }
    font_tables.push((*b"fvar", fvar));
    sfnt(&font_tables)
}

#[test]
fn variation_axis_metadata_exposes_design_space_ranges_and_helpers() {
    use crate::VariationAxis;

    let light_var = variable_font_with_axes(
        "RangeSans",
        400,
        "RangeSans-LightVar",
        &[VariationAxis::new(*b"wght", 100.0, 300.0, 400.0)],
    );
    let heavy_var = variable_font_with_axes(
        "RangeSans",
        400,
        "RangeSans-HeavyVar",
        &[
            VariationAxis::new(*b"wght", 300.0, 400.0, 700.0),
            VariationAxis::new(*b"GRAD", -200.0, 0.0, 150.0),
        ],
    );
    let catalog = Catalog::builder()
        .with_source(light_var)
        .with_source(heavy_var)
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(
        catalog.initial_faces().len(),
        2,
        "variable faces with different axis ranges must not collapse during deduplication"
    );

    let heavy = catalog
        .face_by_post_script_name("RangeSans-HeavyVar")
        .expect("heavy variable face");
    let meta = heavy.metadata();
    assert_eq!(
        meta.variation_axes,
        vec![
            VariationAxis::new(*b"wght", 300.0, 400.0, 700.0),
            VariationAxis::new(*b"GRAD", -200.0, 0.0, 150.0),
        ]
    );
    assert!(meta.has_variation_axis(*b"wght"));
    assert!(meta.has_variation_axis(*b"GRAD"));
    assert!(!meta.has_variation_axis(*b"opsz"));

    let wght = meta.variation_axis(*b"wght").expect("wght axis");
    assert_eq!(wght.clamp(900.0), 700.0);
    assert_eq!(wght.clamp(100.0), 300.0);
    assert!(wght.contains(400.0));
    assert!(!wght.contains(900.0));

    let grad = meta.variation_axis(*b"GRAD").expect("GRAD axis");
    assert_eq!(grad.min_value, -200.0);
    assert_eq!(grad.default_value, 0.0);
    assert_eq!(grad.max_value, 150.0);
    assert_eq!(
        VariationAxis::new(*b"GRAD", -200.0, -0.0, 150.0),
        VariationAxis::new(*b"GRAD", -200.0, 0.0, 150.0)
    );
}

#[test]
fn runtime_set_cache_limits_evicts_least_recently_used_misses() {
    let registry = FontRegistry::new(Catalog::builder().build(&NoopCheckpoint).unwrap());
    for name in ["MissA", "MissB", "MissC"] {
        assert!(
            registry
                .resolve(&FontQuery::new([name]), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
    }
    // Touch MissA so LRU order becomes [MissB, MissC, MissA].
    assert!(
        registry
            .resolve(&FontQuery::new(["MissA"]), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().cached_misses, 3);
    assert!(registry.stats().cached_miss_bytes > 0);

    registry.set_cache_limits(2, usize::MAX);
    assert_eq!(registry.limits().max_cache_entries, 2);
    assert_eq!(registry.stats().cached_misses, 2);
    registry
        .with_state(|state| {
            let cached: Vec<&str> = state
                .misses
                .keys()
                .filter_map(|key| match key {
                    super::SelectionKey::Primary(query) => {
                        query.families.first().and_then(|f| match f {
                            crate::FamilyName::Named(name) => Some(name.as_str()),
                            _ => None,
                        })
                    }
                    _ => None,
                })
                .collect();
            assert!(!cached.contains(&"MissB"), "oldest miss must be evicted");
            assert!(cached.contains(&"MissA"), "re-touched miss must stay");
            assert!(cached.contains(&"MissC"), "newest miss must stay");
            Ok(())
        })
        .unwrap();

    registry.set_cache_limits(2, 0);
    assert_eq!(registry.stats().cached_misses, 0);
    assert_eq!(registry.stats().cached_miss_bytes, 0);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn runtime_resident_limit_and_trim_caches_evict_lru_without_invalidating_held_faces() {
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let explicit_bytes = font("ExplicitBase", 400, &[('A', 1)]);
    let alpha_bytes = font("AlphaDyn", 400, &[('A', 1)]);
    let beta_bytes = font("BetaDyn", 400, &[('B', 1)]);
    let gamma_bytes = font("GammaDyn", 400, &[('C', 1)]);
    std::fs::write(dir.path().join("AlphaDyn.ttf"), &alpha_bytes).unwrap();
    std::fs::write(dir.path().join("BetaDyn.ttf"), &beta_bytes).unwrap();
    std::fs::write(dir.path().join("GammaDyn.ttf"), &gamma_bytes).unwrap();

    let catalog = Catalog::builder()
        .with_source(explicit_bytes.clone())
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let initial_floor = catalog.stats().initial_resident_bytes;
    assert_eq!(initial_floor, explicit_bytes.len());

    let registry = FontRegistry::new(catalog);
    let _alpha = registry
        .resolve(&FontQuery::new(["AlphaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaDyn");
    let held_beta = registry
        .resolve(&FontQuery::new(["BetaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("BetaDyn");
    let _gamma = registry
        .resolve(&FontQuery::new(["GammaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("GammaDyn");
    // Re-touch AlphaDyn so dynamic LRU order is [BetaDyn, GammaDyn, AlphaDyn].
    let _ = registry
        .resolve(&FontQuery::new(["AlphaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaDyn cache hit");
    // Also populate a negative miss cache entry.
    assert!(
        registry
            .resolve(&FontQuery::new(["MissingDyn"]), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().snapshot_files, 3);
    assert_eq!(registry.stats().cached_misses, 1);

    // Lower resident ceiling to fit Explicit + Alpha + Gamma; BetaDyn (oldest) must be evicted.
    let two_dynamic_limit = initial_floor + alpha_bytes.len() + gamma_bytes.len();
    registry.set_resident_byte_limit(two_dynamic_limit);
    assert_eq!(registry.limits().max_bytes, two_dynamic_limit);
    assert_eq!(registry.stats().snapshot_files, 2);
    assert_eq!(registry.stats().resident_font_bytes, two_dynamic_limit);
    assert_eq!(registry.stats().pinned_selections, 2);

    // Caller-held ResolvedFace for BetaDyn remains completely valid and parseable.
    assert_eq!(held_beta.face.bytes(), beta_bytes.as_slice());
    assert!(held_beta.face.parser_face().is_some());

    // Re-resolving BetaDyn while the tightened limit is active fails with ResidentBytes.
    let err = registry
        .resolve(&FontQuery::new(["BetaDyn"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|limit| limit.resource),
        Some(ResourceKind::ResidentBytes)
    );

    // Gentle trim clears misses and halves remaining dynamic resident bytes (evicting GammaDyn,
    // leaving the more-recently-used AlphaDyn).
    registry.trim_caches(false);
    assert_eq!(registry.stats().cached_misses, 0);
    assert_eq!(registry.stats().cached_miss_bytes, 0);
    assert_eq!(registry.stats().snapshot_files, 1);
    assert_eq!(
        registry.stats().resident_font_bytes,
        initial_floor + alpha_bytes.len()
    );

    // Aggressive clear drops all dynamic font bytes and selection pins while retaining Catalog
    // metadata so subsequent lookups can re-admit on demand.
    registry.set_resident_byte_limit(256 * 1024 * 1024);
    registry.clear_caches();
    let stats = registry.stats();
    assert_eq!(stats.snapshot_files, 0);
    assert_eq!(stats.admitted_faces, 1);
    assert_eq!(stats.resident_font_bytes, initial_floor);
    assert_eq!(stats.unique_resident_font_bytes, initial_floor);
    assert_eq!(stats.pinned_selections, 0);
    assert_eq!(stats.pinned_selection_bytes, 0);
    assert_eq!(stats.cached_misses, 0);
    assert_eq!(stats.cached_miss_bytes, 0);

    let reloaded = registry
        .resolve(&FontQuery::new(["BetaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("Catalog metadata survives clear_caches and allows re-admission");
    assert_eq!(reloaded.face.face_key(), held_beta.face.face_key());
}

fn cmap_with_format14(nominal: &[(char, u16)], format14: Option<&[u8]>) -> Vec<u8> {
    let subtables = if format14.is_some() { 2u16 } else { 1u16 };
    let nominal_offset = 4u32 + u32::from(subtables) * 8;
    let mut groups: Vec<(u32, u16)> = nominal
        .iter()
        .map(|&(ch, gid)| (u32::from(ch), gid))
        .collect();
    groups.sort_unstable_by_key(|&(cp, _)| cp);
    let format12_len = 16u32 + (groups.len() as u32) * 12;
    let f14_offset = nominal_offset + format12_len;

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&subtables.to_be_bytes());
    if format14.is_some() {
        out.extend_from_slice(&[0, 0, 0, 5]);
        out.extend_from_slice(&f14_offset.to_be_bytes());
    }
    out.extend_from_slice(&[0, 3, 0, 10]);
    out.extend_from_slice(&nominal_offset.to_be_bytes());

    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&format12_len.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&(groups.len() as u32).to_be_bytes());
    for (cp, gid) in groups {
        out.extend_from_slice(&cp.to_be_bytes());
        out.extend_from_slice(&cp.to_be_bytes());
        out.extend_from_slice(&u32::from(gid).to_be_bytes());
    }
    if let Some(f14) = format14 {
        out.extend_from_slice(f14);
    }
    out
}

fn font_with_uvs(family: &str, nominal: &[(char, u16)], format14: Option<&[u8]>) -> Vec<u8> {
    let mut parts = tables(family, 400, &[('A', 1), ('B', 2), ('C', 3)]);
    parts.iter_mut().find(|(tag, _)| tag == b"cmap").unwrap().1 =
        cmap_with_format14(nominal, format14);
    sfnt(&parts)
}

#[test]
fn public_variation_coverage_distinguishes_exact_default_degraded_and_unsupported() {
    // Format 14: U+FE00 default(。), U+FE01 non-default(。-> 2), U+E0100 non-default(葛 -> 3).
    let mut f14 = Vec::new();
    // header: format(2) + length(4) + numVarSelectorRecords(4) + 3 * 11 = 43
    let default_fe00_off = 43u32; // 4 + 4 = 8 bytes -> ends at 51
    let nondefault_fe01_off = 51u32; // 4 + 5 = 9 bytes -> ends at 60
    let nondefault_e0100_off = 60u32; // 4 + 5 = 9 bytes -> ends at 69
    f14.extend_from_slice(&14u16.to_be_bytes());
    f14.extend_from_slice(&69u32.to_be_bytes());
    f14.extend_from_slice(&3u32.to_be_bytes());
    // U+FE00
    f14.extend_from_slice(&[0x00, 0xfe, 0x00]);
    f14.extend_from_slice(&default_fe00_off.to_be_bytes());
    f14.extend_from_slice(&0u32.to_be_bytes());
    // U+FE01
    f14.extend_from_slice(&[0x00, 0xfe, 0x01]);
    f14.extend_from_slice(&0u32.to_be_bytes());
    f14.extend_from_slice(&nondefault_fe01_off.to_be_bytes());
    // U+E0100
    f14.extend_from_slice(&[0x0e, 0x01, 0x00]);
    f14.extend_from_slice(&0u32.to_be_bytes());
    f14.extend_from_slice(&nondefault_e0100_off.to_be_bytes());
    // Default table for U+FE00: count=1, U+3002 + 0
    f14.extend_from_slice(&1u32.to_be_bytes());
    f14.extend_from_slice(&[0x00, 0x30, 0x02, 0]);
    // Non-default table for U+FE01: count=1, U+3002 -> gid 2
    f14.extend_from_slice(&1u32.to_be_bytes());
    f14.extend_from_slice(&[0x00, 0x30, 0x02, 0, 2]);
    // Non-default table for U+E0100: count=1, U+845B (葛) -> gid 3
    f14.extend_from_slice(&1u32.to_be_bytes());
    f14.extend_from_slice(&[0x00, 0x84, 0x5b, 0, 3]);

    let bytes = font_with_uvs("Tide IVS", &[('。', 1), ('葛', 1)], Some(&f14));
    let catalog = Catalog::builder()
        .with_source(bytes)
        .build(&NoopCheckpoint)
        .unwrap();
    let face = &catalog.initial_faces()[0];

    assert_eq!(
        crate::coverage::variation_coverage(face, '。', '\u{fe00}'),
        crate::VariationCoverage::DefaultSequence
    );
    assert_eq!(
        crate::coverage::variation_coverage(face, '。', '\u{fe01}'),
        crate::VariationCoverage::ExactVariant
    );
    assert_eq!(
        crate::coverage::variation_coverage(face, '葛', '\u{e0100}'),
        crate::VariationCoverage::ExactVariant
    );
    assert_eq!(
        crate::coverage::variation_coverage(face, '葛', '\u{e0101}'),
        crate::VariationCoverage::DegradedBase
    );
    assert_eq!(
        crate::coverage::variation_coverage(face, '漢', '\u{e0100}'),
        crate::VariationCoverage::Unsupported
    );
}

#[cfg(feature = "cluster-fallback")]
#[test]
fn fallback_prefers_exact_uvs_and_ivs_before_degraded_base_and_reports_quality() {
    let mut f14 = Vec::new();
    // Header: 10 + 2 * 11 = 32 bytes
    // U+FE00 default(。) at 32 (len 8 -> 40)
    // U+E0100 non-default(葛 -> 2) at 40 (len 9 -> 49)
    f14.extend_from_slice(&14u16.to_be_bytes());
    f14.extend_from_slice(&49u32.to_be_bytes());
    f14.extend_from_slice(&2u32.to_be_bytes());
    f14.extend_from_slice(&[0x00, 0xfe, 0x00]);
    f14.extend_from_slice(&32u32.to_be_bytes());
    f14.extend_from_slice(&0u32.to_be_bytes());
    f14.extend_from_slice(&[0x0e, 0x01, 0x00]);
    f14.extend_from_slice(&0u32.to_be_bytes());
    f14.extend_from_slice(&40u32.to_be_bytes());
    f14.extend_from_slice(&1u32.to_be_bytes());
    f14.extend_from_slice(&[0x00, 0x30, 0x02, 0]);
    f14.extend_from_slice(&1u32.to_be_bytes());
    f14.extend_from_slice(&[0x00, 0x84, 0x5b, 0, 2]);

    let nominal = font_with_uvs("Nominal CJK", &[('。', 1), ('葛', 1)], None);
    let ivs = font_with_uvs("IVS CJK", &[('。', 1), ('葛', 1)], Some(&f14));
    let catalog = Catalog::builder()
        .with_source(nominal)
        .with_source(ivs)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let stack = FontQuery::new(["Nominal CJK", "IVS CJK"]);

    let exact_ivs = registry
        .resolve_fallback(
            &ClusterQuery {
                font: Some(&stack),
                ..ClusterQuery::new("葛\u{e0100}")
            },
            &NoopCheckpoint,
        )
        .unwrap()
        .expect("IVS CJK should win Pass 1");
    assert_eq!(exact_ivs.face.metadata().family(), Some("IVS CJK"));
    assert_eq!(
        exact_ivs.variation_match,
        Some(crate::VariationMatch::ExactVariant)
    );

    let default_uvs = registry
        .resolve_fallback(
            &ClusterQuery {
                font: Some(&stack),
                ..ClusterQuery::new("。\u{fe00}")
            },
            &NoopCheckpoint,
        )
        .unwrap()
        .expect("IVS CJK should win DefaultSequence in Pass 1");
    assert_eq!(default_uvs.face.metadata().family(), Some("IVS CJK"));
    assert_eq!(
        default_uvs.variation_match,
        Some(crate::VariationMatch::DefaultSequence)
    );

    let degraded = registry
        .resolve_fallback(
            &ClusterQuery {
                font: Some(&stack),
                ..ClusterQuery::new("葛\u{e0101}")
            },
            &NoopCheckpoint,
        )
        .unwrap()
        .expect("Nominal CJK should be used in Pass 2 degraded fallback");
    assert_eq!(degraded.face.metadata().family(), Some("Nominal CJK"));
    assert_eq!(
        degraded.variation_match,
        Some(crate::VariationMatch::DegradedBase)
    );

    let plain = registry
        .resolve_fallback(
            &ClusterQuery {
                font: Some(&stack),
                ..ClusterQuery::new("葛")
            },
            &NoopCheckpoint,
        )
        .unwrap()
        .expect("Nominal CJK handles plain scalar");
    assert_eq!(plain.face.metadata().family(), Some("Nominal CJK"));
    assert_eq!(plain.variation_match, None);
}

#[test]
fn registry_generation_is_monotonic_across_invalidation_refresh_and_clear() {
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    let dir = crate::test_font::TempDir::new();
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    let alpha_path = dir.path().join("alpha.ttf");
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    std::fs::write(&alpha_path, font("GenAlpha", 400, &[('A', 1)])).unwrap();

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    #[cfg(not(all(feature = "system-scan", not(target_family = "wasm"))))]
    let catalog = Catalog::builder()
        .with_source(font("GenAlpha", 400, &[('A', 1)]))
        .build(&NoopCheckpoint)
        .unwrap();

    let registry = FontRegistry::new(catalog);
    assert_eq!(registry.generation(), 1);
    assert!(!registry.refresh_platform(&NoopCheckpoint).unwrap());
    assert_eq!(registry.generation(), 1);

    let forked = registry.fork_snapshot().unwrap();
    assert_eq!(forked.generation(), 1);
    let op = registry.for_operation();
    assert_eq!(op.generation(), 1);

    // Populate a negative miss cache and verify clear_caches bumps generation.
    assert!(
        registry
            .resolve(&FontQuery::new(["MissingGen"]), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    registry.clear_caches();
    assert_eq!(registry.generation(), 2);

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    {
        assert!(
            registry
                .resolve(&FontQuery::new(["MissingGen2"]), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        let invalidated = registry.invalidate_path(&alpha_path).unwrap();
        assert!(invalidated);
        assert_eq!(registry.generation(), 3);

        let refreshed = registry.refresh_path(&alpha_path, &NoopCheckpoint).unwrap();
        assert_eq!(refreshed.generation(), 4);
        assert_eq!(refreshed.for_operation().generation(), 4);
    }
}

#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
#[test]
fn macos_refresh_platform_is_idempotent_and_preserves_warm_admissions() {
    let platform = crate::PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let catalog = Catalog::builder()
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    assert_eq!(registry.generation(), 1);

    let matched = registry
        .resolve(&FontQuery::new(["Helvetica"]), &NoopCheckpoint)
        .unwrap()
        .expect("macOS provides Helvetica");
    let before_bytes = registry.resident_font_bytes();
    assert!(before_bytes > 0);
    assert!(
        registry
            .resolve(
                &FontQuery::new(["FonttideDefinitelyMissingFamily-91827364"]),
                &NoopCheckpoint,
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().cached_misses, 1);

    // Without OS font changes, refresh_platform returns Ok(false) and preserves everything.
    let changed = registry.refresh_platform(&NoopCheckpoint).unwrap();
    assert!(!changed);
    assert_eq!(registry.generation(), 1);
    assert_eq!(registry.resident_font_bytes(), before_bytes);
    assert_eq!(registry.stats().cached_misses, 1);
    assert_eq!(
        registry
            .resolve(&FontQuery::new(["Helvetica"]), &NoopCheckpoint)
            .unwrap()
            .unwrap()
            .face
            .face_key(),
        matched.face.face_key()
    );
}
