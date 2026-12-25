use std::{error::Error as _, sync::Arc};

use crate::{
    Abort, Catalog, CheckpointFn, ClusterQuery, Error, ErrorKind, FontLimits, FontQuery,
    FontRegistry, FontWeight, GenericFamily, LimitExceeded, MatchSource, NoopCheckpoint,
    ResourceKind, Stage, Variation,
    test_font::{collection, font, names, put_u16, put_u32, sfnt, tables},
};

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
mod filesystem;
mod materialize;
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
mod scan;
mod wave_f4;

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
        let offered = std::cell::Cell::new(true);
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
                &offered,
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

#[cfg(all(unix, feature = "fs", not(target_family = "wasm")))]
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
    assert!(
        walk.visit_root_with_dirs(&blocked, true, true, |_, _, _| Ok(()), |_| Ok(()))
            .is_ok()
    );
    let err = walk
        .visit_root_with_dirs(&blocked, true, false, |_, _, _| Ok(()), |_| Ok(()))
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

#[test]
fn shared_font_query_accounting_is_isolated_between_selections_misses_and_policy() {
    use crate::Checkpoint;
    use crate::registry::{HostSelectionPolicy, SelectionCharge};
    use std::cell::RefCell;

    struct RecordingPolicy {
        seen_new_fonts: RefCell<Vec<bool>>,
    }

    impl HostSelectionPolicy for RecordingPolicy {
        fn explicit_face(&self, _family: &crate::FamilyName, _query: &FontQuery) -> Option<usize> {
            None
        }

        fn selection_bytes(
            &self,
            charge: SelectionCharge<'_>,
            _control: &dyn Checkpoint,
        ) -> Result<usize, Error> {
            self.seen_new_fonts
                .borrow_mut()
                .push(charge.new_font.is_some());
            Ok(64 + usize::from(charge.new_font.is_some()) * 128)
        }
    }

    let catalog = Catalog::builder()
        .with_source(font("FallbackCover", 400, &[('B', 1)]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // 1. Primary miss caches `shared` in `misses`, then fallback hit caches `shared` in
    //    `selections`. Clearing misses must NOT drop the selection stack charge, and a subsequent
    //    trim/clear must return counters cleanly to zero.
    let shared = FontQuery::new(["MissingPrimaryStack"]);
    assert!(
        registry
            .resolve(&shared, &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    let miss_bytes = registry.stats().cached_miss_bytes;
    assert!(miss_bytes > 0);

    let mut fallback = crate::ClusterQuery::new("B");
    fallback.font = Some(&shared);
    assert!(
        registry
            .resolve_fallback(&fallback, &NoopCheckpoint)
            .unwrap()
            .is_some()
    );
    let sel_bytes = registry.stats().pinned_selection_bytes;
    let expected_stack_bytes = size_of::<FontQuery>() + shared.heap_bytes();
    assert!(
        sel_bytes >= expected_stack_bytes,
        "selection must account for its own stack bytes even when misses already interned it"
    );

    // Reverse direction: a miss for the same stack after a hit must still charge its own stack bytes.
    let mut missing_fallback = crate::ClusterQuery::new("Z");
    missing_fallback.font = Some(&shared);
    assert!(
        registry
            .resolve_fallback(&missing_fallback, &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    let fork = registry.fork_snapshot().unwrap();
    assert_eq!(fork.stats().pinned_selection_bytes, sel_bytes);
    assert!(fork.stats().cached_miss_bytes > miss_bytes);

    // Evicting all misses leaves selection stack accounting intact.
    registry.set_cache_limits(0, 0);
    assert_eq!(registry.stats().cached_misses, 0);
    assert_eq!(registry.stats().cached_miss_bytes, 0);
    assert_eq!(registry.stats().pinned_selection_bytes, sel_bytes);

    registry.clear_caches();
    assert_eq!(registry.stats().pinned_selection_bytes, 0);
    assert_eq!(registry.stats().pinned_selections, 0);

    // 2. HostSelectionPolicy: a prior cached miss for `shared` must NOT suppress `new_font`
    //    when `shared` is later pinned in `selections`.
    let policy_reg = FontRegistry::new(
        Catalog::builder()
            .with_source(font("PolicyCover", 400, &[('B', 1)]))
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let policy = RecordingPolicy {
        seen_new_fonts: RefCell::new(Vec::new()),
    };
    assert!(
        policy_reg
            .resolve_with_policy(&shared, &NoopCheckpoint, &policy)
            .unwrap()
            .is_none()
    );
    assert!(
        policy_reg
            .resolve_fallback_with_policy(&fallback, &NoopCheckpoint, &policy)
            .unwrap()
            .is_some()
    );
    let mut second_fallback = crate::ClusterQuery::new("B");
    second_fallback.font = Some(&shared);
    second_fallback.language = Some("en");
    assert!(
        policy_reg
            .resolve_fallback_with_policy(&second_fallback, &NoopCheckpoint, &policy)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        *policy.seen_new_fonts.borrow(),
        vec![true, false],
        "first selection for a FontQuery must report new_font=true even after a prior miss"
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn refresh_path_invalidates_shadowed_stack_and_same_family_selections() {
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let beta_path = dir.path().join("beta.ttf");
    let alpha_path = dir.path().join("alpha.ttf");
    let regular_path = dir.path().join("weight-regular.ttf");
    let bold_path = dir.path().join("weight-bold.ttf");
    std::fs::write(&beta_path, font("BetaStackRef", 400, &[('A', 1)])).unwrap();
    std::fs::write(&regular_path, font("WeightFamily", 400, &[('A', 1)])).unwrap();

    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Pin `[AlphaStackRef, BetaStackRef] -> BetaStackRef` and `WeightFamily 700 -> 400`.
    let stack = FontQuery::new(["AlphaStackRef", "BetaStackRef"]);
    let beta_before = registry.resolve(&stack, &NoopCheckpoint).unwrap().unwrap();
    assert_eq!(beta_before.face.metadata().family(), Some("BetaStackRef"));
    let bold_query = FontQuery {
        weight: FontWeight(700),
        ..FontQuery::new(["WeightFamily"])
    };
    let regular_before = registry
        .resolve(&bold_query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(regular_before.face.metadata().weight, FontWeight(400));

    // Install `alpha.ttf` and refresh it: `[AlphaStackRef, BetaStackRef]` must now resolve to
    // `AlphaStackRef` while untouched `BetaStackRef` retains its warm resident bytes.
    std::fs::write(&alpha_path, font("AlphaStackRef", 400, &[('A', 1)])).unwrap();
    let refreshed = registry.refresh_path(&alpha_path, &NoopCheckpoint).unwrap();
    let alpha_after = refreshed.resolve(&stack, &NoopCheckpoint).unwrap().unwrap();
    assert_eq!(alpha_after.face.metadata().family(), Some("AlphaStackRef"));
    let beta_after = refreshed
        .resolve(&FontQuery::new(["BetaStackRef"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(
        &beta_before.face.data().shared_bytes(),
        &beta_after.face.data().shared_bytes()
    ));

    // Install `weight-bold.ttf` and refresh it: `WeightFamily 700` must upgrade from 400 to 700.
    std::fs::write(&bold_path, font("WeightFamily", 700, &[('A', 1)])).unwrap();
    let refreshed = refreshed.refresh_path(&bold_path, &NoopCheckpoint).unwrap();
    let bold_after = refreshed
        .resolve(&bold_query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(bold_after.face.metadata().weight, FontWeight(700));
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn catalog_refresh_path_preserves_duplicate_explicit_files_precedence_and_scan_counts() {
    use crate::FontLimits;
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let explicit_a = dir.path().join("explicit-a.ttf");
    let explicit_b = dir.path().join("explicit-b.ttf");
    let outside_file = dir.path().join("outside.ttf");
    let scan_dir = dir.path().join("scan");
    std::fs::create_dir(&scan_dir).unwrap();
    let scanned_same = scan_dir.join("scanned-same.ttf");
    let scanned_oversized = scan_dir.join("oversized.ttf");

    let dup_bytes = font("DupExplicit", 400, &[('A', 1)]);
    std::fs::write(&explicit_a, &dup_bytes).unwrap();
    std::fs::write(&explicit_b, &dup_bytes).unwrap();
    std::fs::write(&outside_file, font("OutsideOnly", 400, &[('A', 1)])).unwrap();
    std::fs::write(&scanned_same, font("DupExplicit", 700, &[('A', 1)])).unwrap();
    std::fs::write(&scanned_oversized, vec![0u8; 4096]).unwrap();

    let limits = FontLimits {
        max_single_source_bytes: 2048,
        ..FontLimits::default()
    };
    let catalog = Catalog::builder()
        .with_limits(limits)
        .with_source(crate::FontSource::File(explicit_a.clone()))
        .with_source(crate::FontSource::File(explicit_b.clone()))
        .with_system_scanner(crate::SystemScanner::from_roots([&scan_dir]))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.initial_faces().len(), 1);
    assert_eq!(catalog.stats().system_files, 2);
    assert_eq!(catalog.stats().skipped_oversized_files, 1);
    let orig_initial_fp = catalog.initial_fingerprint();
    let orig_resident = catalog.stats().initial_resident_bytes;

    // 1. No-op refresh of `explicit_a` must NOT lose its face when `explicit_b` holds identical
    //    bytes, must physically share the same `FontData` allocation (`Arc::ptr_eq`), and must
    //    preserve `initial_resident_bytes` and `input_files`.
    let refreshed_same = catalog.refresh_path(&explicit_a, &NoopCheckpoint).unwrap();
    assert_eq!(refreshed_same.initial_faces().len(), 1);
    assert_eq!(refreshed_same.initial_fingerprint(), orig_initial_fp);
    assert_eq!(refreshed_same.stats().initial_resident_bytes, orig_resident);
    assert_eq!(refreshed_same.stats().input_files, 2);
    let refreshed_face_bytes = refreshed_same.initial_faces()[0].data().shared_bytes();
    let retained_blob_bytes = refreshed_same
        .initial_data(&refreshed_same.initial_faces()[0].content_digest())
        .unwrap()
        .shared_bytes();
    assert!(
        Arc::ptr_eq(&refreshed_face_bytes, &retained_blob_bytes),
        "no-op refresh of duplicate explicit file must share physical FontData"
    );

    // 2. Updating `explicit_a` to match a scanned face's descriptor must keep explicit precedence,
    //    shadow the scanned face, AND unshadow backup explicit `explicit_b` (400) so the result
    //    matches a full rebuild identically.
    std::fs::write(&explicit_a, font("DupExplicit", 700, &[('A', 1), ('B', 2)])).unwrap();
    let refreshed_precedence = refreshed_same
        .refresh_path(&explicit_a, &NoopCheckpoint)
        .unwrap();
    let full_rebuild = Catalog::builder()
        .with_limits(FontLimits {
            max_single_source_bytes: 2048,
            ..FontLimits::default()
        })
        .with_source(crate::FontSource::File(explicit_a.clone()))
        .with_source(crate::FontSource::File(explicit_b.clone()))
        .with_system_scanner(crate::SystemScanner::from_roots([&scan_dir]))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(refreshed_precedence.initial_faces().len(), 2);
    assert_eq!(
        refreshed_precedence.initial_faces()[0].metadata().weight,
        FontWeight(700)
    );
    assert_eq!(
        refreshed_precedence.initial_faces()[1].metadata().weight,
        FontWeight(400)
    );
    assert_eq!(
        refreshed_precedence.fingerprint(),
        full_rebuild.fingerprint(),
        "incremental refresh must match full rebuild after unshadowing explicit backup"
    );
    assert_eq!(
        refreshed_precedence.stats().scanned_faces,
        0,
        "scanned face with identical descriptor must be shadowed by refreshed explicit face"
    );

    // 3. Repeatedly refreshing an oversized or shadowed scanned file must keep `system_files` and
    //    `skipped_oversized_files` stable instead of double-counting.
    let mut stable = refreshed_precedence;
    for _ in 0..3 {
        stable = stable
            .refresh_path(&scanned_oversized, &NoopCheckpoint)
            .unwrap();
        assert_eq!(stable.stats().system_files, 2);
        assert_eq!(stable.stats().skipped_oversized_files, 1);
        stable = stable.refresh_path(&scanned_same, &NoopCheckpoint).unwrap();
        assert_eq!(stable.stats().system_files, 2);
        assert_eq!(stable.stats().scanned_faces, 0);
    }

    // 4. Refreshing a file outside scan roots that is not an explicit source must not inflate
    //    `system_files` or inject it into `scanned`.
    let untouched = stable.refresh_path(&outside_file, &NoopCheckpoint).unwrap();
    assert_eq!(untouched.stats().system_files, 2);
    assert_eq!(untouched.stats().scanned_faces, 0);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn catalog_post_script_lookup_indexes_secondary_id6_across_explicit_and_scanned() {
    use crate::test_font::{TempDir, sfnt, tables};

    fn dual_ps_name_table(family: &str, ps_mac: &str, ps_win: &str) -> Vec<u8> {
        // Record 0: Mac Roman (platform 1, encoding 0, lang 0) ID 6 = ps_mac
        // Record 1..4: Windows Unicode BMP (platform 3, encoding 1, lang 0x0409)
        let mut strings = Vec::new();
        let mut entries = Vec::new();
        {
            let off = u16::try_from(strings.len()).unwrap();
            let bytes = ps_mac.as_bytes();
            strings.extend_from_slice(bytes);
            entries.push((
                1_u16,
                0_u16,
                0_u16,
                6_u16,
                u16::try_from(bytes.len()).unwrap(),
                off,
            ));
        }
        let mut push_win = |id: u16, text: &str| {
            let off = u16::try_from(strings.len()).unwrap();
            let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            strings.extend_from_slice(&encoded);
            entries.push((
                3_u16,
                1_u16,
                0x0409_u16,
                id,
                u16::try_from(encoded.len()).unwrap(),
                off,
            ));
        };
        push_win(1, family);
        push_win(2, "Regular");
        push_win(4, family);
        push_win(6, ps_win);

        let header_len = 6 + entries.len() * 12;
        let mut out = Vec::with_capacity(header_len + strings.len());
        out.extend_from_slice(&0_u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
        for (p, e, l, id, len, off) in entries {
            for v in [p, e, l, id, len, off] {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        out.extend_from_slice(&strings);
        out
    }

    let mut font_tables = tables("DualPSFamily", 400, &[('A', 1)]);
    for (tag, data) in &mut font_tables {
        if tag == b"name" {
            *data = dual_ps_name_table("DualPSFamily", "DualPS-MacAlias", "DualPS-WinPrimary");
        }
    }
    let bytes = sfnt(&font_tables);

    // Explicit catalog
    let explicit_cat = Catalog::builder()
        .with_source(bytes.clone())
        .build(&NoopCheckpoint)
        .unwrap();
    for ps in ["DualPS-MacAlias", "DualPS-WinPrimary"] {
        assert!(
            explicit_cat.face_by_post_script_name(ps).is_some(),
            "explicit catalog must find {ps}"
        );
    }

    // Scanned catalogs (eager and lazy)
    let dir = TempDir::new();
    std::fs::write(dir.path().join("dual-ps.ttf"), &bytes).unwrap();
    for lazy in [false, true] {
        let scanned_cat = Catalog::builder()
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(lazy),
            )
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = FontRegistry::new(scanned_cat.clone());
        for ps in ["DualPS-MacAlias", "DualPS-WinPrimary"] {
            assert!(
                scanned_cat.face_by_post_script_name(ps).is_some(),
                "scanned catalog (lazy={lazy}) must find {ps}"
            );
            assert!(
                reg.resolve_post_script_name(ps, &NoopCheckpoint)
                    .unwrap()
                    .is_some(),
                "registry (lazy={lazy}) must resolve {ps}"
            );
        }
    }
}

#[test]
fn non_native_fallback_defers_three_attribute_mismatch_instead_of_skipping() {
    use crate::test_font::{put_u16, sfnt, tables};

    // Base face: weight 400, Normal width (5), Upright style.
    let base_bytes = font("BaseNormal", 400, &[('A', 1)]);

    // Sole covering fallback face for 'Ω': weight 700, Condensed width (3), Italic style.
    let mut mismatch_tables = tables("BoldCondensedItalic", 700, &[('Ω', 1)]);
    for (tag, data) in &mut mismatch_tables {
        match &*tag {
            b"OS/2" => {
                put_u16(data, 6, 3); // usWidthClass = Condensed
                put_u16(data, 62, 0x0001 | 0x0020); // fsSelection = ITALIC | BOLD
            }
            b"head" => put_u16(data, 44, 0x0003), // macStyle = BOLD | ITALIC
            _ => {}
        }
    }
    let mismatch_bytes = sfnt(&mismatch_tables);

    let catalog = Catalog::builder()
        .with_source(base_bytes)
        .with_source(mismatch_bytes)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let base = registry
        .resolve(&FontQuery::new(["BaseNormal"]), &NoopCheckpoint)
        .unwrap()
        .unwrap()
        .face;

    let mut fallback = crate::ClusterQuery::new("Ω");
    fallback.base = Some(&base);
    let matched = registry
        .resolve_fallback(&fallback, &NoopCheckpoint)
        .unwrap()
        .expect("sole covering fallback must be selected in second pass even when all 3 style axes differ");
    assert_eq!(
        matched.face.metadata().family(),
        Some("BoldCondensedItalic")
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn admit_refreshes_lru_order_on_already_admitted_scanned_face() {
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let a_bytes = font("LruAlpha", 400, &[('A', 1)]);
    let b_bytes = font("LruBeta", 400, &[('B', 1)]);
    std::fs::write(dir.path().join("a.ttf"), &a_bytes).unwrap();
    std::fs::write(dir.path().join("b.ttf"), &b_bytes).unwrap();

    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog.clone());

    // Admit A first (older), then B (newer).
    let a_first = registry
        .resolve(&FontQuery::new(["LruAlpha"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    let _b_first = registry
        .resolve(&FontQuery::new(["LruBeta"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();

    // Touch A via `admit()` so A becomes more recently used than B.
    let a_candidate = catalog.faces_by_family("LruAlpha").next().unwrap();
    let a_admitted = registry.admit(a_candidate, &NoopCheckpoint).unwrap();
    assert!(Arc::ptr_eq(
        &a_first.face.data().shared_bytes(),
        &a_admitted.data().shared_bytes()
    ));

    // Shrink resident budget to hold only one face: B must be evicted while A stays warm.
    registry.set_resident_byte_limit(a_bytes.len());
    assert_eq!(registry.stats().snapshot_files, 1);

    let a_after = registry
        .resolve(&FontQuery::new(["LruAlpha"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert!(
        Arc::ptr_eq(
            &a_first.face.data().shared_bytes(),
            &a_after.face.data().shared_bytes()
        ),
        "A touched via admit() must survive LRU eviction ahead of older B"
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn lazy_scan_eager_fallback_retains_probe_bytes_and_defers_oversized_cmap_after_dedup() {
    use crate::FontLimits;
    use crate::test_font::{TempDir, sfnt, tables};

    // 1. Trigger lazy->eager fallback via a >256 KiB fvar table and verify consumed probe bytes
    //    are NOT rolled back in `system_scan_bytes`.
    let dir = TempDir::new();
    let mut big_fvar_tables = tables("BigFvarLazy", 400, &[('A', 1)]);
    big_fvar_tables.push((*b"fvar", vec![0u8; 260 * 1024]));
    let big_bytes = sfnt(&big_fvar_tables);
    std::fs::write(dir.path().join("big-fvar.ttf"), &big_bytes).unwrap();

    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap();
    assert!(
        catalog.stats().system_scan_bytes > big_bytes.len(),
        "eager fallback must retain probe bytes ({} <= {})",
        catalog.stats().system_scan_bytes,
        big_bytes.len()
    );
    let tight_scan = FontLimits {
        max_system_scan_bytes: big_bytes.len(),
        ..FontLimits::default()
    };
    let err = Catalog::builder()
        .with_limits(tight_scan)
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), crate::ErrorKind::LimitExceeded);

    // 2. Oversized cmap in lazy scan: duplicate file matching an explicit source must skip
    //    cleanly after dedup without tripping `SystemCmapTableBytes`, while a unique scanned
    //    file must report `SystemCmapTableBytes`.
    let cmap_dir = TempDir::new();
    let sample = font("OversizedCmapLazy", 400, &[('A', 1)]);
    std::fs::write(cmap_dir.path().join("sample.ttf"), &sample).unwrap();
    let tiny_cmap = FontLimits {
        max_system_cmap_table_bytes: 4,
        ..FontLimits::default()
    };
    let deduped = Catalog::builder()
        .with_limits(tiny_cmap.clone())
        .with_explicit_cmap_preflight(false)
        .with_source(sample)
        .with_system_scanner(
            crate::SystemScanner::from_roots([cmap_dir.path()]).with_lazy_hashing(true),
        )
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(deduped.stats().scanned_faces, 0);

    let err = Catalog::builder()
        .with_limits(tiny_cmap)
        .with_system_scanner(
            crate::SystemScanner::from_roots([cmap_dir.path()]).with_lazy_hashing(true),
        )
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().unwrap().resource,
        crate::budget::ResourceKind::SystemCmapTableBytes
    );
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
#[test]
fn explicit_cluster_fallback_tries_secondary_family_member_with_platform_attached() {
    let platform = match crate::PlatformCatalog::open(&NoopCheckpoint) {
        Ok(platform) => platform,
        Err(error) if matches!(error, crate::Error::PlatformDiscoveryUnavailable { .. }) => {
            eprintln!("skipping platform-attached explicit fallback test: {error}");
            return;
        }
        Err(error) => panic!("unexpected PlatformCatalog::open error: {error}"),
    };
    let regular = font("DualExplicitCluster", 400, &[('A', 1)]);
    let bold = font("DualExplicitCluster", 700, &[('A', 1), ('Ω', 2)]);
    let catalog = Catalog::builder()
        .with_source(regular)
        .with_source(bold)
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let query = FontQuery::new(["DualExplicitCluster"]);
    let base = registry
        .resolve(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap()
        .face;
    assert_eq!(base.metadata().weight, FontWeight(400));

    let mut fallback = crate::ClusterQuery::new("Ω");
    fallback.font = Some(&query);
    fallback.base = Some(&base);
    let chosen = registry
        .resolve_fallback(&fallback, &NoopCheckpoint)
        .unwrap()
        .expect("explicit Bold member covering 'Ω' must be selected");
    assert_eq!(chosen.source, MatchSource::Explicit);
    assert_eq!(chosen.face.metadata().weight, FontWeight(700));
}

#[cfg(all(feature = "platform-query", windows))]
#[test]
fn windows_refresh_platform_is_idempotent_and_preserves_warm_admissions() {
    let platform = crate::PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let catalog = Catalog::builder()
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    assert_eq!(registry.generation(), 1);

    let matched = registry
        .resolve(&FontQuery::new(["Segoe UI"]), &NoopCheckpoint)
        .unwrap()
        .expect("Windows provides Segoe UI");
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
            .resolve(&FontQuery::new(["Segoe UI"]), &NoopCheckpoint)
            .unwrap()
            .unwrap()
            .face
            .face_key(),
        matched.face.face_key()
    );
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn refresh_path_matches_full_rebuild_for_unshadowing_ordering_recreation_and_membership() {
    use crate::test_font::{TempDir, collection};

    let dir = TempDir::new();
    let scan_root = dir.path().join("scan");
    let sub_root = scan_root.join("nested");
    let deep_dir = sub_root.join("too_deep");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&sub_root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    // 1. Earlier explicit source modified to match later explicit source keeps earlier precedence
    //    (P1-5), and deleting/changing earlier source unshadows backup explicit file even without
    //    `reuse_paths` (P1-4).
    let exp_a = dir.path().join("exp_a.ttf");
    let exp_b = dir.path().join("exp_b.ttf");
    std::fs::write(&exp_a, font("PrecFamily", 400, &[('A', 1)])).unwrap();
    std::fs::write(&exp_b, font("PrecFamily", 700, &[('B', 1)])).unwrap();
    let cat0 = Catalog::builder()
        .with_source(crate::FontSource::File(exp_a.clone()))
        .with_source(crate::FontSource::File(exp_b.clone()))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(cat0.initial_faces().len(), 2);

    // Change earlier A from 400 -> 700 with glyph 'C': A must win over B (700 with 'B')!
    std::fs::write(&exp_a, font("PrecFamily", 700, &[('C', 1)])).unwrap();
    let cat1 = cat0.refresh_path(&exp_a, &NoopCheckpoint).unwrap();
    let full1 = Catalog::builder()
        .with_source(crate::FontSource::File(exp_a.clone()))
        .with_source(crate::FontSource::File(exp_b.clone()))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(cat1.fingerprint(), full1.fingerprint());
    assert_eq!(cat1.initial_faces().len(), 1);
    assert!(cat1.face(0).unwrap().covers_scalar('C'));
    assert!(!cat1.face(0).unwrap().covers_scalar('B'));

    // Now delete A and refresh: B (which had been unretained-shadowed!) must unshadow!
    std::fs::remove_file(&exp_a).unwrap();
    let cat2 = cat1.refresh_path(&exp_a, &NoopCheckpoint).unwrap();
    assert_eq!(cat2.initial_faces().len(), 1);
    assert!(cat2.face(0).unwrap().covers_scalar('B'));
    assert_eq!(cat2.stats().input_files, 1);

    // Recreate A as 400 and refresh: A must restore its original explicit slot BEFORE B (P2-3)!
    std::fs::write(&exp_a, font("PrecFamily", 400, &[('A', 1)])).unwrap();
    let cat3 = cat2.refresh_path(&exp_a, &NoopCheckpoint).unwrap();
    let full3 = Catalog::builder()
        .with_source(crate::FontSource::File(exp_a.clone()))
        .with_source(crate::FontSource::File(exp_b.clone()))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(cat3.fingerprint(), full3.fingerprint());
    assert_eq!(cat3.initial_faces().len(), 2);
    assert_eq!(cat3.initial_faces()[0].metadata().weight, FontWeight(400));
    assert_eq!(cat3.initial_faces()[1].metadata().weight, FontWeight(700));

    // 2. Duplicate explicit registrations preserve input_files & input_bytes and check max_bytes (P1-6).
    let dup_file = dir.path().join("dup.ttf");
    let dup_small = font("DupBudget", 400, &[('A', 1)]);
    std::fs::write(&dup_file, &dup_small).unwrap();
    let dup_limits = FontLimits {
        max_files: 2,
        max_bytes: dup_small.len() * 2 + 16,
        ..FontLimits::default()
    };
    let dup_cat = Catalog::builder()
        .with_limits(dup_limits)
        .with_source(crate::FontSource::File(dup_file.clone()))
        .with_source(crate::FontSource::File(dup_file.clone()))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(dup_cat.stats().input_files, 2);
    assert_eq!(dup_cat.stats().input_bytes, dup_small.len() * 2);
    let dup_refreshed = dup_cat.refresh_path(&dup_file, &NoopCheckpoint).unwrap();
    assert_eq!(dup_refreshed.stats().input_files, 2);
    assert_eq!(dup_refreshed.stats().input_bytes, dup_small.len() * 2);
    // Growing the file so 2x exceeds max_bytes must fail with FontBytes limit.
    let dup_bigger = font(
        "DupBudgetMuchLongerFamilyNameForLimitCheck",
        400,
        &[('A', 1), ('B', 2), ('C', 3), ('D', 4)],
    );
    assert!(dup_bigger.len() * 2 > dup_small.len() * 2 + 16);
    std::fs::write(&dup_file, &dup_bigger).unwrap();
    let err = dup_refreshed
        .refresh_path(&dup_file, &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|l| l.resource),
        Some(ResourceKind::FontBytes)
    );

    // 3. Scanned ordering (a.ttf inserted before z.ttf), overlapping scan roots (P2-4),
    //    unshadowing scanned backup on explicit/scanned removal (P1-4), and strict membership
    //    rejecting `../outside` and depth > max_directory_depth (P2-9).
    let z_path = scan_root.join("z.ttf");
    let a_path = scan_root.join("a.ttf");
    let nested_path = sub_root.join("n.ttf");
    let deep_path = deep_dir.join("d.ttf");
    let out_path = outside.join("out.ttf");
    std::fs::write(&z_path, font("ScanOrder", 400, &[('Z', 1)])).unwrap();
    std::fs::write(&nested_path, font("NestedFont", 400, &[('N', 1)])).unwrap();
    std::fs::write(&out_path, font("OutsideFont", 400, &[('O', 1)])).unwrap();

    for lazy in [false, true] {
        let _ = std::fs::remove_file(&a_path);
        let _ = std::fs::remove_dir_all(&deep_dir);
        let scan_limits = FontLimits {
            max_directory_depth: 1,
            ..FontLimits::default()
        };
        let build_scan = || {
            Catalog::builder()
                .with_limits(scan_limits.clone())
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&scan_root, &sub_root])
                        .with_lazy_hashing(lazy),
                )
                .build(&NoopCheckpoint)
                .unwrap()
        };
        let s0 = build_scan();
        // `nested/n.ttf` is visited twice (via `scan_root` AND `sub_root`) -> system_files == 3.
        assert_eq!(s0.stats().system_files, 3);
        assert_eq!(s0.stats().scanned_faces, 2);

        // Refreshing `nested/n.ttf` must keep system_files == 3 (P2-4).
        let s1 = s0.refresh_path(&nested_path, &NoopCheckpoint).unwrap();
        assert_eq!(s1.stats().system_files, 3);
        assert_eq!(s1.fingerprint(), s0.fingerprint());

        // Creating `a.ttf` (same descriptor as `z.ttf`, glyph 'A') and refreshing must sort
        // `a.ttf` BEFORE `z.ttf`, shadowing `z.ttf` identically to a full rebuild (P1-5).
        std::fs::write(&a_path, font("ScanOrder", 400, &[('A', 1)])).unwrap();
        let s2 = s1.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        let full_s2 = build_scan();
        assert_eq!(s2.fingerprint(), full_s2.fingerprint());
        assert_eq!(s2.stats().scanned_faces, 2);
        let scan_order_face = s2.faces_by_family("ScanOrder").next().unwrap();
        assert!(scan_order_face.covers_scalar('A'));
        assert!(!scan_order_face.covers_scalar('Z'));

        // Deleting `a.ttf` and refreshing must unshadow `z.ttf` (P1-4)!
        std::fs::remove_file(&a_path).unwrap();
        let s3 = s2.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        let full_s3 = build_scan();
        assert_eq!(s3.fingerprint(), full_s3.fingerprint());
        let restored = s3.faces_by_family("ScanOrder").next().unwrap();
        assert!(restored.covers_scalar('Z'));

        // Path traversal `scan_root/../outside/out.ttf` and depth-2 file must be rejected (P2-9).
        let traversal = scan_root.join("..").join("outside").join("out.ttf");
        let s4 = s3.refresh_path(&traversal, &NoopCheckpoint).unwrap();
        assert_eq!(s4.stats().system_files, s3.stats().system_files);
        assert!(s4.faces_by_family("OutsideFont").next().is_none());

        std::fs::create_dir_all(&deep_dir).unwrap();
        std::fs::write(&deep_path, font("TooDeepFont", 400, &[('D', 1)])).unwrap();
        // `deep_path` has depth 2 under `scan_root` (> max_directory_depth = 1): both full
        // `DirectoryWalk` and incremental `refresh_path` must fail with `SystemDirectoryDepth`.
        let full_deep_err = Catalog::builder()
            .with_limits(scan_limits.clone())
            .with_system_scanner(
                crate::SystemScanner::from_roots([&scan_root, &sub_root]).with_lazy_hashing(lazy),
            )
            .build(&NoopCheckpoint)
            .unwrap_err();
        assert_eq!(
            full_deep_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemDirectoryDepth)
        );
        let inc_deep_err = s4.refresh_path(&deep_path, &NoopCheckpoint).unwrap_err();
        assert_eq!(
            inc_deep_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemDirectoryDepth)
        );
        std::fs::remove_dir_all(&deep_dir).unwrap();
    }

    // 4. Explicit TTC expansion during refresh_path enforces combined `max_system_faces` (P2-5)
    //    and no-op refresh of duplicate-descriptor TTC succeeds under tight `max_faces` (P2-6).
    let ttc_dir = TempDir::new();
    let ttc_scan = ttc_dir.path().join("scan");
    std::fs::create_dir_all(&ttc_scan).unwrap();
    let exp_ttc = ttc_dir.path().join("exp.ttc");
    let other_exp = ttc_dir.path().join("other.ttf");
    let scanned_one = ttc_scan.join("s.ttf");
    let dup_ttc_bytes = collection(&[
        font("DupTtc", 400, &[('A', 1)]),
        font("DupTtc", 400, &[('A', 1), ('B', 2)]),
    ]);
    std::fs::write(&exp_ttc, &dup_ttc_bytes).unwrap();
    std::fs::write(&other_exp, font("OtherExp", 400, &[('C', 1)])).unwrap();
    std::fs::write(&scanned_one, font("ScannedOne", 400, &[('S', 1)])).unwrap();

    // P2-6: 2-member duplicate-descriptor TTC + 1 distinct face under max_faces = 2 must build
    // AND survive no-op refresh_path without spurious FontFaces limit error.
    let tight_faces = FontLimits {
        max_faces: 2,
        ..FontLimits::default()
    };
    let cat_ttc = Catalog::builder()
        .with_limits(tight_faces)
        .with_source(crate::FontSource::File(exp_ttc.clone()))
        .with_source(crate::FontSource::File(other_exp.clone()))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(cat_ttc.initial_faces().len(), 2);
    let cat_ttc_refreshed = cat_ttc.refresh_path(&exp_ttc, &NoopCheckpoint).unwrap();
    assert_eq!(cat_ttc_refreshed.fingerprint(), cat_ttc.fingerprint());

    // P2-5: Expanding explicit file from 1 face to 2 distinct faces when 1 scanned face exists
    // under `max_system_faces = 2` must fail with `SystemFaces`.
    std::fs::write(&exp_ttc, font("Expandable", 400, &[('A', 1)])).unwrap();
    let sys_limit_cat = Catalog::builder()
        .with_limits(FontLimits {
            max_faces: 4,
            max_system_faces: 2,
            ..FontLimits::default()
        })
        .with_source(crate::FontSource::File(exp_ttc.clone()))
        .with_system_scanner(crate::SystemScanner::from_roots([&ttc_scan]))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(sys_limit_cat.face_count(), 2);
    let two_distinct_ttc = collection(&[
        font("Expandable", 400, &[('A', 1)]),
        font("Expandable", 700, &[('B', 1)]),
    ]);
    std::fs::write(&exp_ttc, &two_distinct_ttc).unwrap();
    let err = sys_limit_cat
        .refresh_path(&exp_ttc, &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|l| l.resource),
        Some(ResourceKind::SystemFaces)
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn lazy_scan_dedup_respects_tight_cmap_system_faces_and_exact_metadata_limits() {
    use crate::test_font::{TempDir, collection};

    // P1-2: Lazy TTC with 8 duplicate-descriptor members at distinct offsets must succeed under
    // `max_system_cmap_bytes` sized for only 1 unique cmap (shadowed members drop immediately).
    let dir = TempDir::new();
    let many_dups: Vec<Vec<u8>> = (0..8)
        .map(|i| font("LazyDupTtc", 400, &[('A', 1), (char::from(b'B' + i), 2)]))
        .collect();
    let one_cmap_len = crate::sfnt::ParsedFace::parse(&many_dups[0], 0)
        .unwrap()
        .table(b"cmap")
        .unwrap()
        .len();
    std::fs::write(dir.path().join("dups.ttc"), collection(&many_dups)).unwrap();

    let catalog = Catalog::builder()
        .with_limits(FontLimits {
            max_system_cmap_bytes: one_cmap_len,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.stats().scanned_faces, 1);
    assert_eq!(catalog.stats().system_cmap_bytes, one_cmap_len);

    // P2-7: Lazy scan encountering an exact duplicate of an explicit font must succeed under
    // `max_system_faces = 1` (same as eager scan).
    let dup_dir = TempDir::new();
    let sample = font("ExplicitDupLazy", 400, &[('A', 1)]);
    std::fs::write(dup_dir.path().join("copy.ttf"), &sample).unwrap();
    let dedup_cat = Catalog::builder()
        .with_limits(FontLimits {
            max_system_faces: 1,
            ..FontLimits::default()
        })
        .with_source(sample)
        .with_system_scanner(
            crate::SystemScanner::from_roots([dup_dir.path()]).with_lazy_hashing(true),
        )
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(dedup_cat.stats().initial_faces, 1);
    assert_eq!(dedup_cat.stats().scanned_faces, 0);

    // P2-8: Building with `max_metadata_bytes == exact_used` must succeed when the font has a
    // single ID 6 PostScript record (no redundant decode budget spike).
    let ps_font = font("ExactMetaBudget", 400, &[('A', 1)]);
    let measured = Catalog::builder()
        .with_source(ps_font.clone())
        .build(&NoopCheckpoint)
        .unwrap()
        .stats()
        .metadata_bytes;
    let exact = Catalog::builder()
        .with_limits(FontLimits {
            max_metadata_bytes: measured,
            ..FontLimits::default()
        })
        .with_source(ps_font)
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(exact.stats().metadata_bytes, measured);
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn reconcile_catalog_restores_dynamic_blob_after_transient_digest_overlap() {
    use crate::test_font::TempDir;

    // P2-2: Explicit A = X, admitted scanned S = Y. Refresh A -> Y (coincides with S), then
    // refresh A -> Z (diverges from S). S's snapshot Y must remain tracked in dynamic `blobs`
    // and `unique_resident_font_bytes`.
    let dir = TempDir::new();
    let scan_dir = dir.path().join("scan");
    std::fs::create_dir_all(&scan_dir).unwrap();
    let explicit_a = dir.path().join("a.ttf");
    let scanned_s = scan_dir.join("s.ttf");

    let x = font("DynOverlapA", 400, &[('A', 1)]);
    let y = font("DynOverlapS", 400, &[('S', 1), ('T', 2)]);
    let z = font("DynOverlapZ", 700, &[('Z', 1), ('W', 2), ('Q', 3)]);
    std::fs::write(&explicit_a, &x).unwrap();
    std::fs::write(&scanned_s, &y).unwrap();

    let catalog = Catalog::builder()
        .with_source(crate::FontSource::File(explicit_a.clone()))
        .with_system_scanner(crate::SystemScanner::from_roots([&scan_dir]))
        .build(&NoopCheckpoint)
        .unwrap();
    let reg = FontRegistry::new(catalog);
    let admitted = reg
        .resolve(&FontQuery::new(["DynOverlapS"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(admitted.source, MatchSource::SystemScan);
    assert_eq!(reg.stats().unique_resident_font_bytes, x.len() + y.len());

    // Step 1: Explicit A becomes identical to Y -> unique resident bytes collapses to Y.len().
    std::fs::write(&explicit_a, &y).unwrap();
    let reg_overlap = reg.refresh_path(&explicit_a, &NoopCheckpoint).unwrap();
    assert_eq!(reg_overlap.stats().unique_resident_font_bytes, y.len());

    // Step 2: Explicit A becomes Z -> S still holds Y, so unique resident bytes must be Z + Y!
    std::fs::write(&explicit_a, &z).unwrap();
    let reg_diverged = reg_overlap
        .refresh_path(&explicit_a, &NoopCheckpoint)
        .unwrap();
    assert_eq!(
        reg_diverged.stats().unique_resident_font_bytes,
        z.len() + y.len(),
        "dynamic snapshot blob Y must be rebuilt into Sources::blobs after transient overlap"
    );
}

#[test]
fn host_selection_policy_retains_shared_charge_across_partial_trim_until_last_dependent_evicts() {
    use crate::registry::{HostSelectionPolicy, SelectionCharge};
    use crate::{Checkpoint, FamilyName};
    struct SharedChargePolicy;
    impl HostSelectionPolicy for SharedChargePolicy {
        fn explicit_face(&self, _family: &FamilyName, _query: &FontQuery) -> Option<usize> {
            Some(0)
        }

        fn selection_bytes(
            &self,
            charge: SelectionCharge<'_>,
            _control: &dyn Checkpoint,
        ) -> Result<usize, Error> {
            let mut bytes = 64;
            if charge.new_font.is_some() {
                bytes += 64;
            }
            if charge.new_face {
                bytes += 64;
            }
            Ok(bytes)
        }
    }

    let catalog = Catalog::builder()
        .with_source(font("PolicyTrim", 400, &[('A', 1), ('B', 2)]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let policy = SharedChargePolicy;
    let stack = FontQuery::new(["PolicyTrim"]);

    // Entry 1 introduces both stack (+64) and face (+64) + record (64) = 192.
    let mut q1 = crate::ClusterQuery::new("A");
    q1.font = Some(&stack);
    q1.language = Some("en");
    registry
        .resolve_fallback_with_policy(&q1, &NoopCheckpoint, &policy)
        .unwrap()
        .unwrap();
    assert_eq!(registry.stats().pinned_selection_bytes, 192);

    // Entry 2 reuses stack & face -> record only (64); total = 256.
    let mut q2 = crate::ClusterQuery::new("B");
    q2.font = Some(&stack);
    q2.language = Some("fr");
    registry
        .resolve_fallback_with_policy(&q2, &NoopCheckpoint, &policy)
        .unwrap()
        .unwrap();
    assert_eq!(registry.stats().pinned_selection_bytes, 256);

    // Gentle trim evicts oldest entry (q1) while q2 still references the shared stack & face:
    // the shared charge from q1 must be conservatively retained (>= 192), never dropping to 64!
    registry.trim_caches(false);
    assert_eq!(registry.stats().pinned_selections, 1);
    assert!(
        registry.stats().pinned_selection_bytes >= 192,
        "shared policy charge must not be released while a dependent selection survives (got {})",
        registry.stats().pinned_selection_bytes
    );

    // Clearing all selections releases the retained policy charge back to 0.
    registry.trim_caches(true);
    assert_eq!(registry.stats().pinned_selections, 0);
    assert_eq!(registry.stats().pinned_selection_bytes, 0);
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round2_refresh_path_explicit_directory_unshadowing_budgets_and_symlink_invariants() {
    use crate::control::{Abort, CheckpointFn};
    use crate::test_font::{TempDir, collection};
    use std::sync::atomic::{AtomicUsize, Ordering};

    // P1-1: Consecutive unrelated refresh must preserve `shadowed_descriptors` on partially
    // shadowed explicit TTCs (both File and Memory) so a later delete restores shadowed members.
    {
        let dir = TempDir::new();
        let file_a = dir.path().join("a.ttf");
        let file_b = dir.path().join("b.ttc");
        let file_c = dir.path().join("c.ttf");
        let face_x_a = font("ShadowX", 400, &[('A', 1)]);
        let face_x_b = font("ShadowX", 400, &[('B', 1)]);
        let face_y_b = font("KeepY", 400, &[('Y', 1)]);
        let ttc_b = collection(&[face_x_b, face_y_b]);
        std::fs::write(&file_a, &face_x_a).unwrap();
        std::fs::write(&file_b, &ttc_b).unwrap();
        std::fs::write(&file_c, font("UnrelatedC", 400, &[('C', 1)])).unwrap();

        for use_memory in [false, true] {
            let mut builder =
                Catalog::builder().with_source(crate::FontSource::File(file_a.clone()));
            if use_memory {
                builder = builder
                    .with_retained_memory_sources()
                    .with_source(ttc_b.clone());
            } else {
                builder = builder.with_source(crate::FontSource::File(file_b.clone()));
            }
            let c0 = builder
                .with_source(crate::FontSource::File(file_c.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(c0.stats().initial_faces, 3);
            assert!(
                c0.faces_by_family("ShadowX")
                    .next()
                    .unwrap()
                    .covers_scalar('A')
            );

            // First refresh touches only unrelated `c.ttf`.
            let c1 = c0.refresh_path(&file_c, &NoopCheckpoint).unwrap();
            assert_eq!(c1.stats().initial_faces, 3);

            // Second refresh removes `a.ttf`: TTC B must restore its shadowed `ShadowX` ('B')!
            std::fs::remove_file(&file_a).unwrap();
            let c2 = c1.refresh_path(&file_a, &NoopCheckpoint).unwrap();
            assert_eq!(c2.stats().initial_faces, 3);
            let restored = c2
                .faces_by_family("ShadowX")
                .next()
                .expect("ShadowX restored");
            assert!(restored.covers_scalar('B'));
            assert!(c2.faces_by_family("KeepY").next().is_some());
            std::fs::write(&file_a, &face_x_a).unwrap();
        }
    }

    // P1-2: Unretained shadowed Memory source must either recover resident bytes or skip without
    // claiming `seen`, so later recoverable File sources with identical bytes still publish.
    {
        let dir = TempDir::new();
        let file_a = dir.path().join("a.ttf");
        let file_b = dir.path().join("b.ttf");
        let bytes_x = font("SameFamily", 400, &[('X', 1)]);
        let bytes_y = font("SameFamily", 400, &[('Y', 1)]);

        // Case A: [File(A=X), Memory(X), File(B=X)] with retain_memory_sources=false.
        std::fs::write(&file_a, &bytes_x).unwrap();
        std::fs::write(&file_b, &bytes_x).unwrap();
        let c0 = Catalog::builder()
            .with_source(crate::FontSource::File(file_a.clone()))
            .with_source(bytes_x.clone())
            .with_source(crate::FontSource::File(file_b.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::remove_file(&file_a).unwrap();
        let c1 = c0.refresh_path(&file_a, &NoopCheckpoint).unwrap();
        assert_eq!(c1.stats().initial_faces, 1);
        assert!(
            c1.faces_by_family("SameFamily")
                .next()
                .unwrap()
                .covers_scalar('X')
        );

        // Case B: [File(A=Y), Memory(X), File(B=X)] with retain_memory_sources=false (X not in blobs).
        std::fs::write(&file_a, &bytes_y).unwrap();
        let c2 = Catalog::builder()
            .with_source(crate::FontSource::File(file_a.clone()))
            .with_source(bytes_x.clone())
            .with_source(crate::FontSource::File(file_b.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert!(
            c2.faces_by_family("SameFamily")
                .next()
                .unwrap()
                .covers_scalar('Y')
        );
        std::fs::remove_file(&file_a).unwrap();
        let c3 = c2.refresh_path(&file_a, &NoopCheckpoint).unwrap();
        assert_eq!(c3.stats().initial_faces, 1);
        let face = c3.faces_by_family("SameFamily").next().unwrap();
        assert!(face.covers_scalar('X'));
        assert!(matches!(face.provenance(), crate::FaceProvenance::File(_)));
    }

    // P1-4: Lazy TTC with 8 duplicate-descriptor, distinct-cmap members under
    // `max_system_cmap_bytes = 2 * one_cmap` must drop shadowed cmaps instead of retaining Weak<[u8]>.
    {
        let dir = TempDir::new();
        let mut members = Vec::new();
        for idx in 0..8u16 {
            let ch = char::from_u32('A' as u32 + u32::from(idx)).unwrap();
            // Give each member a distinct mapping so its cmap table sits at a distinct TTC offset.
            members.push(font("DupCmapTtc", 400, &[(ch, 1), ('Z', 2)]));
        }
        let single_cmap_len = crate::test_font::cmap(&[('A', 1), ('Z', 2)]).len();
        let ttc_path = dir.path().join("dup-cmaps.ttc");
        std::fs::write(&ttc_path, collection(&members)).unwrap();
        let cat = Catalog::builder()
            .with_limits(FontLimits {
                max_system_cmap_bytes: single_cmap_len * 2,
                ..FontLimits::default()
            })
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true),
            )
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat.stats().scanned_faces, 1);
        assert_eq!(cat.stats().system_cmap_bytes, single_cmap_len);
    }

    // P1-5: Refreshing an explicit TTC with 8 duplicate-descriptor members stays bounded under a
    // tight `max_metadata_bytes` ceiling far below `8 * one_face_metadata`.
    {
        let dir = TempDir::new();
        let ttc_path = dir.path().join("explicit-dup.ttc");
        let single = font("BoundedMetaTtc", 400, &[('A', 1)]);
        std::fs::write(&ttc_path, &single).unwrap();
        let measured = Catalog::builder()
            .with_source(crate::FontSource::File(ttc_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap()
            .stats()
            .metadata_bytes;
        let tight = FontLimits {
            // Room for 2 faces worth of metadata + index, well below 8x transient faces.
            max_metadata_bytes: measured * 2,
            ..FontLimits::default()
        };
        let c0 = Catalog::builder()
            .with_limits(tight)
            .with_source(crate::FontSource::File(ttc_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let eight = collection(
            &(0..8u16)
                .map(|i| {
                    font(
                        "BoundedMetaTtc",
                        400,
                        &[(char::from_u32('A' as u32 + u32::from(i)).unwrap(), 1)],
                    )
                })
                .collect::<Vec<_>>(),
        );
        std::fs::write(&ttc_path, &eight).unwrap();
        let c1 = c0.refresh_path(&ttc_path, &NoopCheckpoint).unwrap();
        assert_eq!(c1.stats().initial_faces, 1);
        assert!(c1.stats().metadata_bytes <= measured * 2);
    }

    // P2-1: Explicit `FontSource::Directory` preserves registration slot even when initially empty
    // and admits newly added files as Explicit ahead of later sources (even with overlapping scan).
    {
        let dir = TempDir::new();
        let explicit_dir = dir.path().join("exp_dir");
        std::fs::create_dir_all(&explicit_dir).unwrap();
        let after_file = dir.path().join("after.ttf");
        std::fs::write(&after_file, font("SlotOrder", 400, &[('L', 1)])).unwrap();

        let c0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(explicit_dir.clone()))
            .with_source(crate::FontSource::File(after_file.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([&explicit_dir]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(c0.stats().initial_faces, 1);
        assert!(
            c0.faces_by_family("SlotOrder")
                .next()
                .unwrap()
                .covers_scalar('L')
        );

        let added = explicit_dir.join("added.ttf");
        std::fs::write(&added, font("SlotOrder", 400, &[('E', 1)])).unwrap();
        let c1 = c0.refresh_path(&added, &NoopCheckpoint).unwrap();
        let full = Catalog::builder()
            .with_source(crate::FontSource::Directory(explicit_dir.clone()))
            .with_source(crate::FontSource::File(after_file.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([&explicit_dir]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(c1.fingerprint(), full.fingerprint());
        let reg = FontRegistry::new(c1);
        let hit = reg
            .resolve(&FontQuery::new(["SlotOrder"]), &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(hit.source, crate::MatchSource::Explicit);
        assert!(crate::coverage::covers_scalar(&hit.face, 'E'));
    }

    // P2-3 & P2-4: Valid `ParentDir` paths inside scan root are accepted; adding a 2nd file under
    // `max_directory_entries = 1` fails with `SystemDirectoryEntries` / `DirectoryEntries`.
    {
        let dir = TempDir::new();
        let scan_root = dir.path().join("scan_p23");
        let sub = scan_root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let first = scan_root.join("first.ttf");
        std::fs::write(&first, font("FirstP23", 400, &[('A', 1)])).unwrap();

        let c0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&scan_root]))
            .build(&NoopCheckpoint)
            .unwrap();
        let second = scan_root.join("second.ttf");
        std::fs::write(&second, font("SecondP23", 400, &[('B', 1)])).unwrap();
        let via_parent = sub.join("..").join("second.ttf");
        let c1 = c0.refresh_path(&via_parent, &NoopCheckpoint).unwrap();
        assert!(c1.faces_by_family("SecondP23").next().is_some());

        // Enforce `max_directory_entries = 1` on both SystemScanner and explicit Directory.
        let one_dir = TempDir::new();
        let f1 = one_dir.path().join("f1.ttf");
        let f2 = one_dir.path().join("f2.ttf");
        std::fs::write(&f1, font("OneEntry", 400, &[('A', 1)])).unwrap();
        let lim = FontLimits {
            max_directory_entries: 1,
            ..FontLimits::default()
        };
        let scan_one = Catalog::builder()
            .with_limits(lim.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([one_dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let exp_one = Catalog::builder()
            .with_limits(lim)
            .with_source(crate::FontSource::Directory(one_dir.path().to_path_buf()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::write(&f2, font("TwoEntry", 400, &[('B', 1)])).unwrap();
        let scan_err = scan_one.refresh_path(&f2, &NoopCheckpoint).unwrap_err();
        assert_eq!(
            scan_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemDirectoryEntries)
        );
        let exp_err = exp_one.refresh_path(&f2, &NoopCheckpoint).unwrap_err();
        assert_eq!(
            exp_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::DirectoryEntries)
        );
    }

    // P2-5: One-shot `Abort::Host` inside `verify_font_file` during `refresh_path` propagates with
    // downcastable host error instead of being swallowed into a silent skip.
    {
        #[derive(Debug)]
        struct HostBoom(&'static str);
        impl std::fmt::Display for HostBoom {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for HostBoom {}

        let dir = TempDir::new();
        let new_font = dir.path().join("abort-check.ttf");
        let c0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::write(&new_font, font("AbortFont", 400, &[('A', 1)])).unwrap();

        // Trigger a one-shot Host abort on every distinct checkpoint call index (1..=6) and verify
        // none of them are swallowed into `Ok`.
        for target_call in 1..=6usize {
            let calls = AtomicUsize::new(0);
            let cp = CheckpointFn::new(|_| {
                if calls.fetch_add(1, Ordering::SeqCst) + 1 == target_call {
                    Err(Abort::Host(Box::new(HostBoom("boom"))))
                } else {
                    Ok(())
                }
            });
            match c0.refresh_path(&new_font, &cp) {
                Err(Error::Aborted(Abort::Host(host))) => {
                    assert_eq!(host.downcast_ref::<HostBoom>().map(|e| e.0), Some("boom"));
                }
                Ok(_) if calls.load(Ordering::SeqCst) < target_call => break,
                other => panic!("call {target_call} must propagate Abort::Host, got {other:?}"),
            }
        }
    }

    // P2-6: `max_system_faces` bounds explicit faces even when a scan root publishes 0 faces.
    {
        let dir = TempDir::new();
        let empty_scan = dir.path().join("empty_scan");
        std::fs::create_dir_all(&empty_scan).unwrap();
        let exp = dir.path().join("exp.ttf");
        std::fs::write(&exp, font("OneFace", 400, &[('A', 1)])).unwrap();

        let limits = FontLimits {
            max_faces: 4,
            max_system_faces: 1,
            ..FontLimits::default()
        };
        let build_err = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(font("OneFace", 400, &[('A', 1)]))
            .with_source(font("TwoFace", 400, &[('B', 1)]))
            .with_system_scanner(crate::SystemScanner::from_roots([&empty_scan]))
            .build(&NoopCheckpoint)
            .unwrap_err();
        assert_eq!(
            build_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemFaces)
        );

        let c0 = Catalog::builder()
            .with_limits(limits)
            .with_source(crate::FontSource::File(exp.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([&empty_scan]))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::write(
            &exp,
            collection(&[
                font("OneFace", 400, &[('A', 1)]),
                font("TwoFace", 400, &[('B', 1)]),
            ]),
        )
        .unwrap();
        let refresh_err = c0.refresh_path(&exp, &NoopCheckpoint).unwrap_err();
        assert_eq!(
            refresh_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemFaces)
        );
    }

    // P2-7: Persisted `shadowed_descriptors` are cumulatively accounted in `stats.metadata_bytes`.
    {
        let dir = TempDir::new();
        std::fs::write(dir.path().join("00.ttf"), font("DupMeta", 400, &[('A', 1)])).unwrap();
        let base_meta = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap()
            .stats()
            .metadata_bytes;
        for i in 1..=20u16 {
            let ch = char::from_u32('B' as u32 + u32::from(i)).unwrap();
            std::fs::write(
                dir.path().join(format!("{i:02}.ttf")),
                font("DupMeta", 400, &[('A', 1), (ch, 2)]),
            )
            .unwrap();
        }
        let with_shadowed = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert!(with_shadowed.stats().metadata_bytes >= base_meta + 20 * 32);
        let tight_err = Catalog::builder()
            .with_limits(FontLimits {
                max_metadata_bytes: base_meta + 5 * 32,
                ..FontLimits::default()
            })
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap_err();
        assert_eq!(
            tight_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::MetadataBytes)
        );
    }

    // P2-8: Adding byte-identical earlier-sorted `a.ttf` invalidates pinned `z.ttf` selection
    // in `FontRegistry::refresh_path` even when catalog content fingerprint is unchanged.
    {
        let dir = TempDir::new();
        let bytes = font("SameBytesOrder", 400, &[('A', 1)]);
        let z_path = dir.path().join("z.ttf");
        let a_path = dir.path().join("a.ttf");
        std::fs::write(&z_path, &bytes).unwrap();

        let catalog = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = FontRegistry::new(catalog);
        let first = reg
            .resolve(&FontQuery::new(["SameBytesOrder"]), &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(
            first.face.provenance().path(),
            Some(std::fs::canonicalize(&z_path).unwrap().as_path())
        );

        std::fs::write(&a_path, &bytes).unwrap();
        let updated = reg.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        let second = updated
            .resolve(&FontQuery::new(["SameBytesOrder"]), &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(
            second.face.provenance().path(),
            Some(std::fs::canonicalize(&a_path).unwrap().as_path()),
            "higher-priority identical-bytes file must invalidate stale provenance selection"
        );
    }

    // P1-3 & P2-2: Symlink replacement on scanned subdirs revokes stale keys and never indexes
    // outside targets; repointing a symlinked explicit alias does not overwrite the real slot.
    {
        let dir = TempDir::new();
        let probe_target = dir.path().join("probe_target");
        let probe_link = dir.path().join("probe_link");
        std::fs::create_dir_all(&probe_target).unwrap();
        if create_dir_symlink(&probe_target, &probe_link) {
            // P1-3: Scan `root/sub/font.ttf`, replace `root/sub` with symlink to `outside/sub`.
            let scan_root = dir.path().join("scan_p13");
            let real_sub = scan_root.join("sub");
            let outside_sub = dir.path().join("outside_sub");
            std::fs::create_dir_all(&real_sub).unwrap();
            std::fs::create_dir_all(&outside_sub).unwrap();
            let scanned_font = real_sub.join("font.ttf");
            std::fs::write(&scanned_font, font("InsideFont", 400, &[('A', 1)])).unwrap();
            std::fs::write(
                outside_sub.join("font.ttf"),
                font("OutsideSymlink", 400, &[('O', 1)]),
            )
            .unwrap();

            let s0 = Catalog::builder()
                .with_system_scanner(crate::SystemScanner::from_roots([&scan_root]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(s0.faces_by_family("InsideFont").next().is_some());

            std::fs::remove_dir_all(&real_sub).unwrap();
            assert!(create_dir_symlink(&outside_sub, &real_sub));
            let s1 = s0.refresh_path(&scanned_font, &NoopCheckpoint).unwrap();
            assert!(s1.faces_by_family("InsideFont").next().is_none());
            assert!(
                s1.faces_by_family("OutsideSymlink").next().is_none(),
                "symlinked subdir inside scan root must revoke stale entry and never index outside target"
            );

            // P2-2: Register `real/font.ttf` and `alias/font.ttf` (`alias -> real`), repoint
            // `alias -> other`, refresh `alias/font.ttf` -> `real/font.ttf` must remain intact.
            let real_dir = dir.path().join("real");
            let other_dir = dir.path().join("other");
            let alias_dir = dir.path().join("alias");
            std::fs::create_dir_all(&real_dir).unwrap();
            std::fs::create_dir_all(&other_dir).unwrap();
            let real_font = real_dir.join("font.ttf");
            let other_font = other_dir.join("font.ttf");
            std::fs::write(&real_font, font("RealBase", 400, &[('R', 1)])).unwrap();
            std::fs::write(&other_font, font("OtherAlias", 400, &[('O', 1)])).unwrap();
            assert!(create_dir_symlink(&real_dir, &alias_dir));
            let alias_font = alias_dir.join("font.ttf");

            let e0 = Catalog::builder()
                .with_source(crate::FontSource::File(real_font.clone()))
                .with_source(crate::FontSource::File(alias_font.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(e0.stats().initial_faces, 1);

            #[cfg(windows)]
            std::fs::remove_dir(&alias_dir).unwrap();
            #[cfg(unix)]
            std::fs::remove_file(&alias_dir).unwrap();
            assert!(create_dir_symlink(&other_dir, &alias_dir));

            let e1 = e0.refresh_path(&alias_font, &NoopCheckpoint).unwrap();
            assert_eq!(e1.stats().initial_faces, 2);
            assert!(e1.faces_by_family("RealBase").next().is_some());
            assert!(e1.faces_by_family("OtherAlias").next().is_some());
        }
    }
}

#[test]
fn round3_cross_registry_deadlock_cancellable_lock_and_deferred_controls() {
    use crate::control::{CancellationToken, CheckpointFn};
    use crate::error::ErrorKind;
    use std::sync::{Arc, Barrier, Mutex};
    use std::time::Duration;

    // P1-1: Two threads each holding a different registry's operation lock cross-call the other
    // registry from inside a normal query checkpoint (no platform backend required) -> both must
    // return `Err(ErrorKind::State)` immediately instead of deadlocking.
    {
        let catalog = Catalog::builder()
            .with_source(font("CrossNormal", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg_a = Arc::new(FontRegistry::new(catalog.clone()));
        let reg_b = Arc::new(FontRegistry::new(catalog));
        let both_holding = Arc::new(Barrier::new(2));
        let both_checked = Arc::new(Barrier::new(2));
        let errs = Arc::new(Mutex::new(Vec::new()));

        let run_side = |mine: Arc<FontRegistry>,
                        other: Arc<FontRegistry>,
                        hold_barrier: Arc<Barrier>,
                        done_barrier: Arc<Barrier>,
                        errs: Arc<Mutex<Vec<ErrorKind>>>| {
            std::thread::spawn(move || {
                let entered = std::sync::atomic::AtomicBool::new(false);
                let cp = CheckpointFn::new(|stage| {
                    if stage == Stage::Query
                        && super::ACTIVE_REGISTRY_OPS.with(|depth| depth.get() > 0)
                        && !entered.swap(true, std::sync::atomic::Ordering::SeqCst)
                    {
                        hold_barrier.wait();
                        let err = other
                            .resolve(&FontQuery::new(["CrossNormal"]), &NoopCheckpoint)
                            .unwrap_err();
                        errs.lock().unwrap().push(err.kind());
                        // Keep holding `mine`'s lock until the sibling finishes its cross-call.
                        done_barrier.wait();
                    }
                    Ok(())
                });
                let hit = mine
                    .resolve(&FontQuery::new(["CrossNormal"]), &cp)
                    .unwrap()
                    .unwrap();
                assert_eq!(hit.face.metadata().family(), Some("CrossNormal"));
            })
        };

        let t1 = run_side(
            Arc::clone(&reg_a),
            Arc::clone(&reg_b),
            Arc::clone(&both_holding),
            Arc::clone(&both_checked),
            Arc::clone(&errs),
        );
        let t2 = run_side(
            Arc::clone(&reg_b),
            Arc::clone(&reg_a),
            Arc::clone(&both_holding),
            Arc::clone(&both_checked),
            Arc::clone(&errs),
        );
        t1.join().unwrap();
        t2.join().unwrap();
        assert_eq!(
            *errs.lock().unwrap(),
            vec![ErrorKind::State, ErrorKind::State]
        );
    }

    // P2-1: A waiter blocked on `FontRegistry`'s operation lock must observe cancellation while the
    // lock holder is still busy and has not yet released the lock.
    {
        let catalog = Catalog::builder()
            .with_source(font("CancelLock", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = Arc::new(FontRegistry::new(catalog));
        let holder_entered = Arc::new(Barrier::new(2));
        let release_holder = Arc::new(Barrier::new(2));

        let reg_h = Arc::clone(&reg);
        let he = Arc::clone(&holder_entered);
        let rh = Arc::clone(&release_holder);
        let holder = std::thread::spawn(move || {
            let blocked = std::sync::atomic::AtomicBool::new(false);
            let cp = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && super::ACTIVE_REGISTRY_OPS.with(|depth| depth.get() > 0)
                    && !blocked.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    he.wait();
                    rh.wait();
                }
                Ok(())
            });
            reg_h
                .resolve(&FontQuery::new(["CancelLock"]), &cp)
                .unwrap()
                .unwrap()
        });

        holder_entered.wait();
        let token = CancellationToken::new();
        let cancel_token = token.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            cancel_token.cancel();
        });
        let waiter_err = reg
            .resolve(&FontQuery::new(["CancelLock"]), &token)
            .unwrap_err();
        assert_eq!(waiter_err.kind(), ErrorKind::Cancelled);
        canceller.join().unwrap();
        release_holder.wait();
        holder.join().unwrap();
    }

    // P2-2: Calling `set_resident_byte_limit`, `set_cache_limits`, and `clear_caches` on a busy
    // registry from another registry's checkpoint must NOT silently drop the updates; `limits()`
    // must reflect them immediately and eviction/clear must apply when the busy op finishes.
    {
        let catalog = Catalog::builder()
            .with_source(font("QueuedCtrl", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg_a = Arc::new(FontRegistry::new(catalog.clone()));
        let reg_b = Arc::new(FontRegistry::new(catalog));
        // Populate a pinned selection and a miss on `reg_b`.
        reg_b
            .resolve(&FontQuery::new(["QueuedCtrl"]), &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert!(
            reg_b
                .resolve(&FontQuery::new(["MissingCtrl"]), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        assert_eq!(reg_b.stats().pinned_selections, 1);
        assert_eq!(reg_b.stats().cached_misses, 1);

        let b_busy = Arc::new(Barrier::new(2));
        let a_done = Arc::new(Barrier::new(2));
        let reg_b_holder = Arc::clone(&reg_b);
        let b_busy_h = Arc::clone(&b_busy);
        let a_done_h = Arc::clone(&a_done);
        let thread_b = std::thread::spawn(move || {
            let held = std::sync::atomic::AtomicBool::new(false);
            let cp = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && super::ACTIVE_REGISTRY_OPS.with(|depth| depth.get() > 0)
                    && !held.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    b_busy_h.wait();
                    a_done_h.wait();
                }
                Ok(())
            });
            reg_b_holder
                .resolve(&FontQuery::new(["QueuedCtrl"]), &cp)
                .unwrap()
                .unwrap();
        });

        b_busy.wait();
        let called = std::sync::atomic::AtomicBool::new(false);
        let cp_a = CheckpointFn::new(|stage| {
            if stage == Stage::Query
                && super::ACTIVE_REGISTRY_OPS.with(|depth| depth.get() > 0)
                && !called.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                // Nested inside `reg_a`'s operation while `reg_b` is busy on `thread_b`.
                reg_b.set_resident_byte_limit(12345);
                reg_b.set_cache_limits(2, 512);
                reg_b.clear_caches();
                assert_eq!(reg_b.limits().max_bytes, 12345);
                assert_eq!(reg_b.limits().max_cache_entries, 2);
                assert_eq!(reg_b.limits().max_cache_bytes, 512);
            }
            Ok(())
        });
        reg_a
            .resolve(&FontQuery::new(["QueuedCtrl"]), &cp_a)
            .unwrap()
            .unwrap();
        a_done.wait();
        thread_b.join().unwrap();

        // Once `thread_b` finishes, all deferred controls must have taken effect cleanly.
        assert_eq!(reg_b.limits().max_bytes, 12345);
        assert_eq!(reg_b.limits().max_cache_entries, 2);
        assert_eq!(reg_b.limits().max_cache_bytes, 512);
        assert_eq!(reg_b.stats().pinned_selections, 0);
        assert_eq!(reg_b.stats().cached_misses, 0);
    }

    // Non-blocking maintenance from a separate UI/caller thread while a background operation
    // holds `OperationLock`: calls must return immediately without waiting for the holder, and
    // `ActiveState::drop` must drain & apply them outside `published.lock()`.
    {
        let catalog = Catalog::builder()
            .with_source(font("NonBlockCtrl", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        catalog.trim_caches(false);
        catalog.trim_caches(true);
        let reg = Arc::new(FontRegistry::new(catalog));
        reg.resolve(&FontQuery::new(["NonBlockCtrl"]), &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert!(
            reg.resolve(&FontQuery::new(["NonBlockMiss"]), &NoopCheckpoint)
                .unwrap()
                .is_none()
        );
        assert_eq!(reg.stats().pinned_selections, 1);
        assert_eq!(reg.stats().cached_misses, 1);

        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let reg_h = Arc::clone(&reg);
        let e = Arc::clone(&entered);
        let r = Arc::clone(&release);
        let holder = std::thread::spawn(move || {
            let blocked = std::sync::atomic::AtomicBool::new(false);
            let cp = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && super::ACTIVE_REGISTRY_OPS.with(|d| d.get() > 0)
                    && !blocked.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    e.wait();
                    r.wait();
                }
                Ok(())
            });
            reg_h
                .resolve(&FontQuery::new(["NonBlockCtrl"]), &cp)
                .unwrap()
                .unwrap();
        });

        entered.wait();
        // Calling maintenance methods on THIS (non-nested!) thread while `holder` is parked
        // MUST return immediately before `release.wait()` is reached (would deadlock if blocking!).
        reg.set_resident_eviction_policy(crate::ResidentEvictionPolicy::EvictLru);
        reg.set_resident_byte_limit(9999);
        reg.set_cache_limits(3, 256);
        reg.trim_caches(false);
        reg.clear_caches();
        assert_eq!(
            reg.resident_eviction_policy(),
            crate::ResidentEvictionPolicy::EvictLru
        );
        assert_eq!(reg.limits().max_bytes, 9999);
        assert_eq!(reg.limits().max_cache_entries, 3);
        assert_eq!(reg.limits().max_cache_bytes, 256);

        release.wait();
        holder.join().unwrap();

        assert_eq!(reg.stats().pinned_selections, 0);
        assert_eq!(reg.stats().cached_misses, 0);
        assert_eq!(reg.limits().max_bytes, 9999);
        assert_eq!(
            reg.resident_eviction_policy(),
            crate::ResidentEvictionPolicy::EvictLru
        );
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round3_directory_symlinks_subdir_budgets_memory_stability_and_lazy_dup_ttc() {
    use crate::test_font::{TempDir, collection};

    // P2-3: Adding a file in a new subdirectory charges BOTH the subdirectory and the file
    // entry, matching full `DirectoryWalk`; adding siblings and removing the dir track accurately.
    {
        let dir = TempDir::new();
        let root = dir.path().join("entries_root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.ttf"), font("EntryA", 400, &[('A', 1)])).unwrap();

        let lim2 = FontLimits {
            max_directory_entries: 2,
            ..FontLimits::default()
        };
        let exp2 = Catalog::builder()
            .with_limits(lim2.clone())
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan2 = Catalog::builder()
            .with_limits(lim2)
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();

        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let sub_b = sub.join("b.ttf");
        std::fs::write(&sub_b, font("EntryB", 400, &[('B', 1)])).unwrap();
        // Full walk sees 3 entries (`a.ttf`, `sub`, `sub/b.ttf`) -> both explicit & scan must reject under limit=2!
        assert_eq!(
            exp2.refresh_path(&sub_b, &NoopCheckpoint)
                .unwrap_err()
                .resource_limit()
                .map(|l| l.resource),
            Some(ResourceKind::DirectoryEntries)
        );
        assert_eq!(
            scan2
                .refresh_path(&sub_b, &NoopCheckpoint)
                .unwrap_err()
                .resource_limit()
                .map(|l| l.resource),
            Some(ResourceKind::SystemDirectoryEntries)
        );

        // Under limit=3: adding `sub/b.ttf` reaches 3, sibling `sub/c.ttf` fails (4 > 3), and
        // removing `sub/b.ttf` + `rmdir sub` restores entries back to 1.
        std::fs::remove_dir_all(&sub).unwrap();
        let lim3 = FontLimits {
            max_directory_entries: 3,
            ..FontLimits::default()
        };
        let scan3 = Catalog::builder()
            .with_limits(lim3)
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(scan3.stats().system_directory_entries, 1);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(&sub_b, font("EntryB", 400, &[('B', 1)])).unwrap();
        let scan3_b = scan3.refresh_path(&sub_b, &NoopCheckpoint).unwrap();
        assert_eq!(scan3_b.stats().system_directory_entries, 3);
        let sub_c = sub.join("c.ttf");
        std::fs::write(&sub_c, font("EntryC", 400, &[('C', 1)])).unwrap();
        assert_eq!(
            scan3_b
                .refresh_path(&sub_c, &NoopCheckpoint)
                .unwrap_err()
                .resource_limit()
                .map(|l| l.resource),
            Some(ResourceKind::SystemDirectoryEntries)
        );
        std::fs::remove_dir_all(&sub).unwrap();
        let scan3_back = scan3_b.refresh_path(&sub_b, &NoopCheckpoint).unwrap();
        assert_eq!(scan3_back.stats().system_directory_entries, 1);
    }

    // P2-5: Unretained fully shadowed Memory sources do not charge dead `shadowed_descriptors`
    // and keep `stats.metadata_bytes` identical across unrelated refreshes.
    {
        let dir = TempDir::new();
        let other = dir.path().join("other.ttf");
        std::fs::write(&other, font("OtherM", 400, &[('O', 1)])).unwrap();
        let c0 = Catalog::builder()
            .with_source(font("DupMem", 400, &[('A', 1)]))
            .with_source(font("DupMem", 400, &[('B', 1)]))
            .with_source(crate::FontSource::File(other.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let c1 = c0.refresh_path(&other, &NoopCheckpoint).unwrap();
        assert_eq!(c0.stats().metadata_bytes, c1.stats().metadata_bytes);
    }

    // P2-6: `[File(A=Y), Memory(X), File(B=X)]` with `!retain_memory_sources` and `reuse_paths`
    // (empty SystemScanner) stays 100% stable across 3+ consecutive unrelated refreshes with zero
    // oscillation of `initial_resident_bytes` or `initial_data(X)`.
    {
        let dir = TempDir::new();
        let empty_scan = dir.path().join("empty");
        std::fs::create_dir_all(&empty_scan).unwrap();
        let file_a = dir.path().join("a.ttf");
        let file_b = dir.path().join("b.ttf");
        let file_c = dir.path().join("c.ttf");
        let bytes_y = font("StableOsc", 400, &[('Y', 1)]);
        let bytes_x = font("StableOsc", 400, &[('X', 1)]);
        std::fs::write(&file_a, &bytes_y).unwrap();
        std::fs::write(&file_b, &bytes_x).unwrap();
        std::fs::write(&file_c, font("UnrelatedOsc", 400, &[('C', 1)])).unwrap();

        let c0 = Catalog::builder()
            .with_source(crate::FontSource::File(file_a.clone()))
            .with_source(bytes_x.clone())
            .with_source(crate::FontSource::File(file_b.clone()))
            .with_source(crate::FontSource::File(file_c.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([&empty_scan]))
            .build(&NoopCheckpoint)
            .unwrap();
        let mut prev = c0.clone();
        for _ in 0..4 {
            let next = prev.refresh_path(&file_c, &NoopCheckpoint).unwrap();
            assert_eq!(
                next.stats().initial_resident_bytes,
                c0.stats().initial_resident_bytes
            );
            assert_eq!(next.stats().metadata_bytes, c0.stats().metadata_bytes);
            assert_eq!(next.fingerprint(), c0.fingerprint());
            prev = next;
        }
        // Deleting `a.ttf` still cleanly unshadows X.
        std::fs::remove_file(&file_a).unwrap();
        let unshadowed = prev.refresh_path(&file_a, &NoopCheckpoint).unwrap();
        assert!(
            unshadowed
                .faces_by_family("StableOsc")
                .next()
                .unwrap()
                .covers_scalar('X')
        );
    }

    // P2-7: Duplicate-descriptor 2-member TTC present both explicitly and in scan root under
    // `max_faces = 2, max_system_faces = 1` succeeds for eager, lazy, and refresh paths.
    {
        let dir = TempDir::new();
        let scan_dir = dir.path().join("scan");
        std::fs::create_dir_all(&scan_dir).unwrap();
        let ttc_bytes = collection(&[
            font("DupTtcExplicit", 400, &[('A', 1)]),
            font("DupTtcExplicit", 400, &[('A', 1), ('B', 2)]),
        ]);
        let scan_copy = scan_dir.join("copy.ttc");
        std::fs::write(&scan_copy, &ttc_bytes).unwrap();
        let limits = FontLimits {
            max_faces: 2,
            max_system_faces: 1,
            ..FontLimits::default()
        };
        for lazy in [false, true] {
            let cat = Catalog::builder()
                .with_limits(limits.clone())
                .with_source(ttc_bytes.clone())
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&scan_dir]).with_lazy_hashing(lazy),
                )
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(cat.stats().initial_faces, 1);
            assert_eq!(cat.stats().scanned_faces, 0);
            let refreshed = cat.refresh_path(&scan_copy, &NoopCheckpoint).unwrap();
            assert_eq!(refreshed.stats().initial_faces, 1);
            assert_eq!(refreshed.stats().scanned_faces, 0);
        }
    }

    // P2-8: Streaming empty `FontSource::Directory` registrations are bounded by `max_metadata_bytes`.
    {
        let dir = TempDir::new();
        let empty = dir.path().join("empty_dir");
        std::fs::create_dir_all(&empty).unwrap();
        let zero_meta = FontLimits {
            max_metadata_bytes: 0,
            ..FontLimits::default()
        };
        let err = Catalog::builder()
            .with_limits(zero_meta)
            .build_with_sources(
                [crate::FontSource::Directory(empty.clone())],
                &NoopCheckpoint,
            )
            .unwrap_err();
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::MetadataBytes)
        );
    }

    // P1-2 & P2-4: In-root symlink alias must not delete untouched real font; redirected symlink
    // directory root must replace stale entries and discover the new target's fonts.
    {
        let dir = TempDir::new();
        let probe_target = dir.path().join("p_t");
        let probe_link = dir.path().join("p_l");
        std::fs::create_dir_all(&probe_target).unwrap();
        if create_dir_symlink(&probe_target, &probe_link) {
            // P1-2: `root/real/font.ttf` + `root/link -> root/real`, refresh `root/link/font.ttf`.
            let root = dir.path().join("in_root_link");
            let real = root.join("real");
            let link = root.join("link");
            std::fs::create_dir_all(&real).unwrap();
            std::fs::write(
                real.join("font.ttf"),
                font("RealPreserved", 400, &[('A', 1)]),
            )
            .unwrap();
            assert!(create_dir_symlink(&real, &link));
            let via_link = link.join("font.ttf");

            // Explicit Directory
            let exp0 = Catalog::builder()
                .with_source(crate::FontSource::Directory(root.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let exp1 = exp0.refresh_path(&via_link, &NoopCheckpoint).unwrap();
            assert!(
                exp1.faces_by_family("RealPreserved").next().is_some(),
                "refreshing in-root symlink alias must not delete real explicit directory font"
            );
            // Eager & Lazy SystemScanner
            for lazy in [false, true] {
                let s0 = Catalog::builder()
                    .with_system_scanner(
                        crate::SystemScanner::from_roots([&root]).with_lazy_hashing(lazy),
                    )
                    .build(&NoopCheckpoint)
                    .unwrap();
                let s1 = s0.refresh_path(&via_link, &NoopCheckpoint).unwrap();
                assert!(
                    s1.faces_by_family("RealPreserved").next().is_some(),
                    "refreshing in-root symlink alias must not delete real scanned font (lazy={lazy})"
                );
            }

            // P2-4: Redirected symlink directory root `link_root: dir_a -> dir_b`.
            let dir_a = dir.path().join("dir_a");
            let dir_b = dir.path().join("dir_b");
            let link_root = dir.path().join("link_root");
            std::fs::create_dir_all(&dir_a).unwrap();
            std::fs::create_dir_all(&dir_b).unwrap();
            std::fs::write(dir_a.join("f.ttf"), font("FromDirA", 400, &[('A', 1)])).unwrap();
            std::fs::write(dir_b.join("f.ttf"), font("FromDirB", 400, &[('B', 1)])).unwrap();
            assert!(create_dir_symlink(&dir_a, &link_root));

            let exp_root0 = Catalog::builder()
                .with_source(crate::FontSource::Directory(link_root.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let scan_root0 = Catalog::builder()
                .with_system_scanner(crate::SystemScanner::from_roots([&link_root]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(exp_root0.faces_by_family("FromDirA").next().is_some());
            assert!(scan_root0.faces_by_family("FromDirA").next().is_some());

            #[cfg(windows)]
            std::fs::remove_dir(&link_root).unwrap();
            #[cfg(unix)]
            std::fs::remove_file(&link_root).unwrap();
            assert!(create_dir_symlink(&dir_b, &link_root));

            let target = link_root.join("f.ttf");
            let exp_root1 = exp_root0.refresh_path(&target, &NoopCheckpoint).unwrap();
            assert!(exp_root1.faces_by_family("FromDirA").next().is_none());
            assert!(exp_root1.faces_by_family("FromDirB").next().is_some());

            let scan_root1 = scan_root0.refresh_path(&target, &NoopCheckpoint).unwrap();
            assert!(scan_root1.faces_by_family("FromDirA").next().is_none());
            assert!(scan_root1.faces_by_family("FromDirB").next().is_some());
        }
    }
}

#[test]
fn round4_operation_lock_mixed_waiters_ordered_controls_and_exact_shared_ps_budget() {
    use crate::control::{CancellationToken, CheckpointFn};
    use crate::error::ErrorKind;
    use crate::test_font::{sfnt, tables};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    // P1-1: Mixed cancellable + non-cancellable waiters on `OperationLock` must never lose wakeups.
    {
        let catalog = Catalog::builder()
            .with_source(font("MixedWake", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = Arc::new(FontRegistry::new(catalog));
        let holder_entered = Arc::new(Barrier::new(2));
        let release_holder = Arc::new(Barrier::new(2));

        let reg_h = Arc::clone(&reg);
        let he = Arc::clone(&holder_entered);
        let rh = Arc::clone(&release_holder);
        let holder = std::thread::spawn(move || {
            let blocked = std::sync::atomic::AtomicBool::new(false);
            let cp = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && super::ACTIVE_REGISTRY_OPS.with(|d| d.get() > 0)
                    && !blocked.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    he.wait();
                    rh.wait();
                }
                Ok(())
            });
            reg_h
                .resolve(&FontQuery::new(["MixedWake"]), &cp)
                .unwrap()
                .unwrap();
        });

        holder_entered.wait();
        let token = CancellationToken::new();
        let reg_cancel = Arc::clone(&reg);
        let tok_wait = token.clone();
        let cancellable_waiter = std::thread::spawn(move || {
            reg_cancel
                .resolve(&FontQuery::new(["MixedWake"]), &tok_wait)
                .unwrap_err()
                .kind()
        });
        let reg_noncancel = Arc::clone(&reg);
        let noncancel_waiter = std::thread::spawn(move || {
            reg_noncancel.set_cache_limits(8, 1024);
        });

        // Give both waiters time to park on `OperationLock`, then cancel B and release A.
        std::thread::sleep(Duration::from_millis(20));
        token.cancel();
        release_holder.wait();

        holder.join().unwrap();
        assert_eq!(cancellable_waiter.join().unwrap(), ErrorKind::Cancelled);
        noncancel_waiter.join().unwrap();
        assert_eq!(reg.limits().max_cache_entries, 8);
    }

    // P2-1 & P2-2: Tightening then relaxing limits during a busy registry operation must preserve
    // the intermediate eviction while restoring the final limit; double gentle trim halves twice.
    {
        let catalog = Catalog::builder()
            .with_source(font("OrderedCtrl", 400, &[('A', 1)]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg_a = Arc::new(FontRegistry::new(catalog.clone()));
        let reg_b = Arc::new(FontRegistry::new(catalog));
        for idx in 0..4 {
            assert!(
                reg_b
                    .resolve(
                        &FontQuery::new([format!("OrderedMiss-{idx}")]),
                        &NoopCheckpoint
                    )
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(reg_b.stats().cached_misses, 4);

        let b_busy = Arc::new(Barrier::new(2));
        let a_done = Arc::new(Barrier::new(2));
        let reg_b_h = Arc::clone(&reg_b);
        let bb = Arc::clone(&b_busy);
        let ad = Arc::clone(&a_done);
        let holder = std::thread::spawn(move || {
            let held = std::sync::atomic::AtomicBool::new(false);
            let cp = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && super::ACTIVE_REGISTRY_OPS.with(|d| d.get() > 0)
                    && !held.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    bb.wait();
                    ad.wait();
                }
                Ok(())
            });
            reg_b_h
                .resolve(&FontQuery::new(["OrderedCtrl"]), &cp)
                .unwrap()
                .unwrap();
        });

        b_busy.wait();
        let called = std::sync::atomic::AtomicBool::new(false);
        let cp_a = CheckpointFn::new(|stage| {
            if stage == Stage::Query
                && super::ACTIVE_REGISTRY_OPS.with(|d| d.get() > 0)
                && !called.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                // Tighten to 0 (must evict all 4 misses) then restore to 64/4096.
                reg_b.set_cache_limits(0, 0);
                reg_b.set_cache_limits(64, 4096);
                assert_eq!(reg_b.limits().max_cache_entries, 64);
                assert_eq!(reg_b.limits().max_cache_bytes, 4096);
            }
            Ok(())
        });
        reg_a
            .resolve(&FontQuery::new(["OrderedCtrl"]), &cp_a)
            .unwrap()
            .unwrap();
        a_done.wait();
        holder.join().unwrap();

        assert_eq!(reg_b.limits().max_cache_entries, 64);
        assert_eq!(reg_b.limits().max_cache_bytes, 4096);
        assert_eq!(
            reg_b.stats().cached_misses,
            0,
            "intermediate set_cache_limits(0, 0) eviction must not be lost when followed by restore"
        );
    }

    // P2-7: Two distinct explicit fonts sharing a secondary physical ID 6 PostScript name must
    // build under an exact-fit `max_metadata_bytes == measured`.
    {
        fn dual_ps_font(family: &str, primary_ps: &str, shared_secondary_ps: &str) -> Vec<u8> {
            let records: &[(u16, u16, &str)] = &[
                (0x0409, 1, family),
                (0x0409, 2, "Regular"),
                (0x0409, 4, family),
                (0x0409, 6, primary_ps),
                (0x0804, 6, shared_secondary_ps),
            ];
            let mut strings = Vec::new();
            let mut entries = Vec::with_capacity(records.len());
            for &(lang, id, text) in records {
                let offset = u16::try_from(strings.len()).unwrap();
                let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
                let len = u16::try_from(encoded.len()).unwrap();
                strings.extend_from_slice(&encoded);
                entries.push((3_u16, 1_u16, lang, id, len, offset));
            }
            let header_len = 6 + entries.len() * 12;
            let mut name_table = Vec::with_capacity(header_len + strings.len());
            name_table.extend_from_slice(&0_u16.to_be_bytes());
            name_table.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
            name_table.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
            for (p, e, l, id, len, off) in entries {
                for v in [p, e, l, id, len, off] {
                    name_table.extend_from_slice(&v.to_be_bytes());
                }
            }
            name_table.extend_from_slice(&strings);
            let mut tbls = tables(family, 400, &[('A', 1)]);
            for (tag, data) in &mut tbls {
                if tag == b"name" {
                    *data = name_table.clone();
                }
            }
            sfnt(&tbls)
        }

        let f1 = dual_ps_font("SharedPSOne", "SharedPSOne-400", "CommonSecondary-PS");
        let f2 = dual_ps_font("SharedPSTwo", "SharedPSTwo-400", "CommonSecondary-PS");
        let measured = Catalog::builder()
            .with_source(f1.clone())
            .with_source(f2.clone())
            .build(&NoopCheckpoint)
            .unwrap()
            .stats()
            .metadata_bytes;
        let exact = Catalog::builder()
            .with_limits(FontLimits {
                max_metadata_bytes: measured,
                ..FontLimits::default()
            })
            .with_source(f1)
            .with_source(f2)
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(exact.stats().metadata_bytes, measured);
        assert_eq!(
            exact
                .face_by_post_script_name("CommonSecondary-PS")
                .unwrap()
                .metadata()
                .family(),
            Some("SharedPSOne")
        );
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round4_redirect_budgets_backlink_symlinks_tree_prune_and_scan_root_budget() {
    use crate::test_font::TempDir;

    // P2-5: Deleting a whole subtree containing empty sibling/nested dirs prunes all descendant
    // entries from `known_dirs`, `directory_entries`, and `metadata_bytes`.
    {
        let dir = TempDir::new();
        let root = dir.path().join("prune_root");
        let sub = root.join("sub");
        let empty_nested = sub.join("empty").join("nested");
        std::fs::create_dir_all(&empty_nested).unwrap();
        std::fs::write(root.join("keep.ttf"), font("KeepRoot", 400, &[('K', 1)])).unwrap();
        let sub_font = sub.join("b.ttf");
        std::fs::write(&sub_font, font("SubFont", 400, &[('S', 1)])).unwrap();

        let exp0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(exp0.stats().explicit_directory_entries, 5);
        assert_eq!(scan0.stats().system_directory_entries, 5);

        std::fs::remove_dir_all(&sub).unwrap();
        let exp1 = exp0.refresh_path(&sub_font, &NoopCheckpoint).unwrap();
        let exp_full = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(
            exp1.stats().explicit_directory_entries,
            exp_full.stats().explicit_directory_entries
        );
        assert_eq!(exp1.stats().metadata_bytes, exp_full.stats().metadata_bytes);

        let scan1 = scan0.refresh_path(&sub_font, &NoopCheckpoint).unwrap();
        let scan_full = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(
            scan1.stats().system_directory_entries,
            scan_full.stats().system_directory_entries
        );
        assert_eq!(
            scan1.stats().metadata_bytes,
            scan_full.stats().metadata_bytes
        );
    }

    // P2-6: Empty `SystemScanner` roots are charged against `max_metadata_bytes`.
    {
        let dir = TempDir::new();
        let empty = dir.path().join("empty_scan_root");
        std::fs::create_dir_all(&empty).unwrap();
        let err = Catalog::builder()
            .with_limits(FontLimits {
                max_metadata_bytes: 0,
                ..FontLimits::default()
            })
            .with_system_scanner(crate::SystemScanner::from_roots([&empty]))
            .build(&NoopCheckpoint)
            .unwrap_err();
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::MetadataBytes)
        );
    }

    // Symlink-backed tests for P1-2, P1-3, P2-3, P2-4.
    {
        let dir = TempDir::new();
        let probe_t = dir.path().join("pt");
        let probe_l = dir.path().join("pl");
        std::fs::create_dir_all(&probe_t).unwrap();
        if create_dir_symlink(&probe_t, &probe_l) {
            // P1-3: `root/font.ttf` + `root/link -> root` and `root/sub/deep_link -> root` must
            // never delete real `root/font.ttf` on `refresh_path`.
            let back_root = dir.path().join("backlink_root");
            let sub = back_root.join("sub");
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(
                back_root.join("font.ttf"),
                font("RootReal", 400, &[('R', 1)]),
            )
            .unwrap();
            assert!(create_dir_symlink(&back_root, &back_root.join("link")));
            assert!(create_dir_symlink(&back_root, &sub.join("deep_link")));
            for via in [
                back_root.join("link").join("font.ttf"),
                sub.join("deep_link").join("font.ttf"),
            ] {
                let e0 = Catalog::builder()
                    .with_source(crate::FontSource::Directory(back_root.clone()))
                    .build(&NoopCheckpoint)
                    .unwrap();
                let e1 = e0.refresh_path(&via, &NoopCheckpoint).unwrap();
                assert!(e1.faces_by_family("RootReal").next().is_some());
                for lazy in [false, true] {
                    let s0 = Catalog::builder()
                        .with_system_scanner(
                            crate::SystemScanner::from_roots([&back_root]).with_lazy_hashing(lazy),
                        )
                        .build(&NoopCheckpoint)
                        .unwrap();
                    let s1 = s0.refresh_path(&via, &NoopCheckpoint).unwrap();
                    assert!(s1.faces_by_family("RootReal").next().is_some());
                }
            }

            // P1-2: Explicit Directory redirect enforces cumulative `max_files` & `max_bytes`
            // lazily during replay instead of reading all files upfront.
            let dir_small = dir.path().join("redir_small");
            let dir_many = dir.path().join("redir_many");
            let link_budget = dir.path().join("redir_link");
            std::fs::create_dir_all(&dir_small).unwrap();
            std::fs::create_dir_all(&dir_many).unwrap();
            let one_font = font("SmallOne", 400, &[('A', 1)]);
            std::fs::write(dir_small.join("00.ttf"), &one_font).unwrap();
            for i in 0..4usize {
                std::fs::write(
                    dir_many.join(format!("{i:02}.ttf")),
                    font(&format!("Many{i}"), 400, &[('A', 1)]),
                )
                .unwrap();
            }
            assert!(create_dir_symlink(&dir_small, &link_budget));
            let c_bytes = Catalog::builder()
                .with_limits(FontLimits {
                    max_bytes: one_font.len() * 2 + 32,
                    ..FontLimits::default()
                })
                .with_source(crate::FontSource::Directory(link_budget.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let c_files = Catalog::builder()
                .with_limits(FontLimits {
                    max_files: 2,
                    ..FontLimits::default()
                })
                .with_source(crate::FontSource::Directory(link_budget.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            remove_dir_symlink(&link_budget);
            assert!(create_dir_symlink(&dir_many, &link_budget));
            assert_eq!(
                c_bytes
                    .refresh_path(&link_budget.join("00.ttf"), &NoopCheckpoint)
                    .unwrap_err()
                    .resource_limit()
                    .map(|l| l.resource),
                Some(ResourceKind::FontBytes)
            );
            assert_eq!(
                c_files
                    .refresh_path(&link_budget.join("00.ttf"), &NoopCheckpoint)
                    .unwrap_err()
                    .resource_limit()
                    .map(|l| l.resource),
                Some(ResourceKind::Files)
            );

            // P2-3: Deleting explicit Directory symlink root revokes entries even when target
            // directory still exists, and recreating symlink root restores discovery.
            let target_a = dir.path().join("vanish_a");
            let target_b = dir.path().join("vanish_b");
            let vanish_link = dir.path().join("vanish_link");
            std::fs::create_dir_all(&target_a).unwrap();
            std::fs::create_dir_all(&target_b).unwrap();
            std::fs::write(target_a.join("f.ttf"), font("VanishA", 400, &[('A', 1)])).unwrap();
            std::fs::write(target_b.join("f.ttf"), font("VanishB", 400, &[('B', 1)])).unwrap();
            assert!(create_dir_symlink(&target_a, &vanish_link));
            let v0 = Catalog::builder()
                .with_source(crate::FontSource::Directory(vanish_link.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(v0.faces_by_family("VanishA").next().is_some());
            remove_dir_symlink(&vanish_link);
            let v1 = v0
                .refresh_path(&vanish_link.join("f.ttf"), &NoopCheckpoint)
                .unwrap();
            assert_eq!(v1.stats().initial_faces, 0);
            assert!(v1.faces_by_family("VanishA").next().is_none());
            assert!(create_dir_symlink(&target_b, &vanish_link));
            let v2 = v1
                .refresh_path(&vanish_link.join("f.ttf"), &NoopCheckpoint)
                .unwrap();
            assert_eq!(v2.stats().initial_faces, 1);
            assert!(v2.faces_by_family("VanishB").next().is_some());

            // P2-4: Redirecting a scan root after admitting a snapshot under `max_files = 1`
            // evicts the orphaned snapshot from `dir_a` so admitting `dir_b` succeeds.
            let scan_a = dir.path().join("scan_evict_a");
            let scan_b = dir.path().join("scan_evict_b");
            let scan_link = dir.path().join("scan_evict_link");
            std::fs::create_dir_all(&scan_a).unwrap();
            std::fs::create_dir_all(&scan_b).unwrap();
            std::fs::write(scan_a.join("f.ttf"), font("ScanEvictA", 400, &[('A', 1)])).unwrap();
            std::fs::write(scan_b.join("f.ttf"), font("ScanEvictB", 400, &[('B', 1)])).unwrap();
            assert!(create_dir_symlink(&scan_a, &scan_link));
            let sc0 = Catalog::builder()
                .with_limits(FontLimits {
                    max_files: 1,
                    ..FontLimits::default()
                })
                .with_system_scanner(crate::SystemScanner::from_roots([&scan_link]))
                .build(&NoopCheckpoint)
                .unwrap();
            let reg0 = FontRegistry::new(sc0);
            assert!(
                reg0.resolve(&FontQuery::new(["ScanEvictA"]), &NoopCheckpoint)
                    .unwrap()
                    .is_some()
            );
            assert_eq!(reg0.stats().snapshot_files, 1);
            remove_dir_symlink(&scan_link);
            assert!(create_dir_symlink(&scan_b, &scan_link));
            let reg1 = reg0
                .refresh_path(&scan_link.join("f.ttf"), &NoopCheckpoint)
                .unwrap();
            assert_eq!(
                reg1.stats().snapshot_files,
                0,
                "orphaned snapshot from redirected scan root must be evicted"
            );
            assert!(
                reg1.resolve(&FontQuery::new(["ScanEvictB"]), &NoopCheckpoint)
                    .unwrap()
                    .is_some()
            );
        }
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round5_long_control_queue_exact_order_and_selective_refresh_selection_retention() {
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicBool, Ordering};

    // P2-1: Queuing `trim_caches(false)` followed by > 64 increasing `set_resident_byte_limit`
    // calls while a registry operation is active must preserve the exact `TrimGentle` barrier
    // order (evicting 4B -> 2B, NOT 4B -> 2B -> B).
    {
        let dir = TempDir::new();
        let bytes_a = font("DynA", 400, &[('A', 1)]);
        let bytes_b = font("DynB", 400, &[('B', 1)]);
        let bytes_c = font("DynC", 400, &[('C', 1)]);
        let bytes_d = font("DynD", 400, &[('D', 1)]);
        let b = bytes_a.len();
        assert_eq!(bytes_b.len(), b);
        assert_eq!(bytes_c.len(), b);
        assert_eq!(bytes_d.len(), b);
        std::fs::write(dir.path().join("a.ttf"), &bytes_a).unwrap();
        std::fs::write(dir.path().join("b.ttf"), &bytes_b).unwrap();
        std::fs::write(dir.path().join("c.ttf"), &bytes_c).unwrap();
        std::fs::write(dir.path().join("d.ttf"), &bytes_d).unwrap();

        let catalog = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = FontRegistry::new(catalog);
        for fam in ["DynA", "DynB", "DynC", "DynD"] {
            assert!(
                reg.resolve(&FontQuery::new([fam]), &NoopCheckpoint)
                    .unwrap()
                    .is_some()
            );
        }
        assert_eq!(reg.stats().resident_font_bytes, 4 * b);

        // Inside an active operation on `reg`, queue `trim_caches(false)` followed by 65
        // ascending `set_resident_byte_limit` calls (2B..=66B).
        let fired = AtomicBool::new(false);
        let cp = CheckpointFn::new(|_| {
            if super::ACTIVE_REGISTRY_OPS.with(|d| d.get() > 0)
                && !fired.swap(true, Ordering::SeqCst)
            {
                reg.trim_caches(false);
                for mult in 2..=66 {
                    reg.set_resident_byte_limit(mult * b);
                }
            }
            Ok(())
        });
        assert!(
            reg.resolve(&FontQuery::new(["MissingTrigger"]), &cp)
                .unwrap()
                .is_none()
        );
        assert!(fired.load(Ordering::SeqCst));
        assert_eq!(
            reg.stats().resident_font_bytes,
            2 * b,
            "TrimGentle must run before subsequent ascending resident limits (4B -> 2B, not B)"
        );
        assert_eq!(reg.limits().max_bytes, 66 * b);

        // Verify reverse order (`set_resident_byte_limit(B)` before `trim_caches(false)`) also
        // runs in exact order: 2B -> B -> B/2 -> 0.
        let fired2 = AtomicBool::new(false);
        let cp2 = CheckpointFn::new(|_| {
            if super::ACTIVE_REGISTRY_OPS.with(|d| d.get() > 0)
                && !fired2.swap(true, Ordering::SeqCst)
            {
                reg.set_resident_byte_limit(b);
                reg.trim_caches(false);
                reg.set_resident_byte_limit(10 * b);
            }
            Ok(())
        });
        assert!(
            reg.resolve(&FontQuery::new(["MissingTrigger2"]), &cp2)
                .unwrap()
                .is_none()
        );
        assert!(fired2.load(Ordering::SeqCst));
        assert_eq!(reg.stats().resident_font_bytes, 0);
        assert_eq!(reg.limits().max_bytes, 10 * b);
    }

    // P2-6: Refreshing an unrelated family must preserve provably unaffected pinned explicit
    // named-family and PostScript selections, while adding a higher-priority copy of the same
    // family invalidates the affected selection.
    {
        let dir = TempDir::new();
        let alpha_path = dir.path().join("10-alpha.ttf");
        let beta_path = dir.path().join("20-beta.ttf");
        std::fs::write(&alpha_path, font("KeepAlpha", 400, &[('A', 1)])).unwrap();
        std::fs::write(&beta_path, font("MutBeta", 400, &[('B', 1)])).unwrap();

        let catalog = Catalog::builder()
            .with_source(crate::FontSource::Directory(dir.path().to_path_buf()))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = FontRegistry::new(catalog);
        let q_alpha = FontQuery::new(["KeepAlpha"]);
        let m_alpha = reg.resolve(&q_alpha, &NoopCheckpoint).unwrap().unwrap();
        let m_ps = reg
            .resolve_post_script_name("KeepAlpha-400", &NoopCheckpoint)
            .unwrap()
            .unwrap();
        let alpha_canon = std::fs::canonicalize(&alpha_path).unwrap();
        assert_eq!(
            m_alpha.face.provenance().path(),
            Some(alpha_canon.as_path())
        );
        assert_eq!(m_ps.face.provenance().path(), Some(alpha_canon.as_path()));
        assert_eq!(reg.stats().pinned_selections, 2);

        // Modify unrelated family `MutBeta` and refresh its path -> `KeepAlpha` selections survive.
        std::fs::write(
            &beta_path,
            font("MutBetaRenamed", 400, &[('B', 1), ('C', 2)]),
        )
        .unwrap();
        let reg2 = reg.refresh_path(&beta_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            reg2.stats().pinned_selections,
            2,
            "unrelated explicit named-family and PostScript selections must survive refresh_path"
        );

        // Add a higher-priority copy of `KeepAlpha` (lexicographically earlier filename) ->
        // `KeepAlpha` selections must be invalidated so the new provenance wins.
        let higher_alpha = dir.path().join("00-alpha-override.ttf");
        std::fs::write(&higher_alpha, font("KeepAlpha", 400, &[('A', 1)])).unwrap();
        let higher_canon = std::fs::canonicalize(&higher_alpha).unwrap();
        let reg3 = reg2.refresh_path(&higher_alpha, &NoopCheckpoint).unwrap();
        assert_eq!(reg3.stats().pinned_selections, 0);
        let m_alpha3 = reg3.resolve(&q_alpha, &NoopCheckpoint).unwrap().unwrap();
        assert_eq!(
            m_alpha3.face.provenance().path(),
            Some(higher_canon.as_path())
        );
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round5_backlink_parentdir_reprobed_shadowed_scan_multiroot_swap_and_budgets() {
    use crate::test_font::{TempDir, collection, sfnt, tables};

    // P1-1 (Unix): `root/link -> root` followed by `../a.ttf` resolves outside root to `/p/a.ttf`
    // and must NEVER delete untouched real `/p/root/a.ttf`.
    #[cfg(unix)]
    {
        let dir = TempDir::new();
        let root = dir.path().join("root");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.path().join("a.ttf"), font("OutsideA", 400, &[('X', 1)])).unwrap();
        std::fs::write(root.join("a.ttf"), font("InsideA", 400, &[('A', 1)])).unwrap();
        std::os::unix::fs::symlink(&root, root.join("link")).unwrap();
        std::os::unix::fs::symlink(&root, sub.join("deep")).unwrap();

        let bad_paths = [
            root.join("link").join("..").join("a.ttf"),
            sub.join("deep").join("..").join("a.ttf"),
        ];

        // Explicit Directory
        let exp0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        for bad in &bad_paths {
            let exp1 = exp0.refresh_path(bad, &NoopCheckpoint).unwrap();
            assert_eq!(
                exp1.stats().initial_faces,
                1,
                "explicit dir must keep untouched root/a.ttf for {}",
                bad.display()
            );
            assert!(exp1.faces_by_family("InsideA").next().is_some());
        }

        // Eager and lazy SystemScanner
        for lazy in [false, true] {
            let sc0 = Catalog::builder()
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&root]).with_lazy_hashing(lazy),
                )
                .build(&NoopCheckpoint)
                .unwrap();
            for bad in &bad_paths {
                let sc1 = sc0.refresh_path(bad, &NoopCheckpoint).unwrap();
                assert_eq!(
                    sc1.stats().scanned_faces,
                    1,
                    "scanner (lazy={lazy}) must keep untouched root/a.ttf for {}",
                    bad.display()
                );
                assert!(sc1.faces_by_family("InsideA").next().is_some());
            }
        }
    }

    // P1-2: A scanned file modified on disk while transiently shadowed by an explicit duplicate
    // digest must have its stale admitted snapshot invalidated when unshadowed, while an
    // untouched shadowed scanned file preserves its warm snapshot.
    for lazy in [false, true] {
        let dir = TempDir::new();
        let explicit_dir = dir.path().join("explicit");
        let scan_dir = dir.path().join("scan");
        std::fs::create_dir_all(&explicit_dir).unwrap();
        std::fs::create_dir_all(&scan_dir).unwrap();
        let a_path = explicit_dir.join("a.ttf");
        let s_path = scan_dir.join("s.ttf");
        let font_x = font("ExpX", 400, &[('X', 1)]);
        let font_y = font("ScanY", 400, &[('Y', 1)]);
        let font_w = font("ScanW", 400, &[('W', 1)]);
        let font_z = font("ExpZ", 400, &[('Z', 1)]);

        std::fs::write(&a_path, &font_x).unwrap();
        std::fs::write(&s_path, &font_y).unwrap();
        let c0 = Catalog::builder()
            .with_source(crate::FontSource::File(a_path.clone()))
            .with_system_scanner(
                crate::SystemScanner::from_roots([&scan_dir]).with_lazy_hashing(lazy),
            )
            .build(&NoopCheckpoint)
            .unwrap();
        let r0 = FontRegistry::new(c0);
        assert!(
            r0.resolve(&FontQuery::new(["ScanY"]), &NoopCheckpoint)
                .unwrap()
                .is_some()
        );
        assert_eq!(r0.stats().snapshot_files, 1);

        // Shadow S by writing Y into explicit A and refreshing A.
        std::fs::write(&a_path, &font_y).unwrap();
        let r1 = r0.refresh_path(&a_path, &NoopCheckpoint).unwrap();

        // Untouched S: unshadow by writing Z into A -> warm snapshot of S=Y survives.
        std::fs::write(&a_path, &font_z).unwrap();
        let r_warm = r1.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            r_warm.stats().snapshot_files,
            1,
            "untouched unshadowed scanned file should keep warm snapshot (lazy={lazy})"
        );
        assert!(
            r_warm
                .resolve(&FontQuery::new(["ScanY"]), &NoopCheckpoint)
                .unwrap()
                .is_some()
        );

        // Modified S while shadowed: write W into S and Z into A, then refresh A -> stale Y
        // snapshot for S must be invalidated so resolving W succeeds cleanly.
        std::fs::write(&s_path, &font_w).unwrap();
        std::fs::write(&a_path, &font_z).unwrap();
        let r2 = r1.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            r2.stats().snapshot_files,
            0,
            "re-probed scanned file whose content changed must evict stale snapshot (lazy={lazy})"
        );
        let matched_w = r2
            .resolve(&FontQuery::new(["ScanW"]), &NoopCheckpoint)
            .unwrap()
            .expect("resolving updated ScanW must succeed without SourceChanged");
        assert_eq!(matched_w.face.metadata().family(), Some("ScanW"));
    }

    // P1-3 (Unix non-root): Custom scan root `PermissionDenied` during `refresh_path` of another
    // root must return `Error::Io` rather than silently deleting the unreadable root's faces.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let locked_parent = dir.path().join("locked_parent");
        let root1 = locked_parent.join("r1");
        let root2 = dir.path().join("r2");
        std::fs::create_dir_all(&root1).unwrap();
        std::fs::create_dir_all(&root2).unwrap();
        std::fs::write(root1.join("f1.ttf"), font("PermOne", 400, &[('A', 1)])).unwrap();
        std::fs::write(root2.join("f2.ttf"), font("PermTwo", 400, &[('B', 1)])).unwrap();

        let sc0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root1, &root2]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(sc0.stats().scanned_faces, 2);

        std::fs::set_permissions(&locked_parent, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied_here = std::fs::canonicalize(&root1)
            .err()
            .is_some_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied);
        let refresh_res = if denied_here {
            Some(sc0.refresh_path(&root2.join("f2.ttf"), &NoopCheckpoint))
        } else {
            None
        };
        std::fs::set_permissions(&locked_parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(res) = refresh_res {
            let err = res.expect_err("custom scan root PermissionDenied must surface as Io error");
            assert!(
                matches!(err, Error::Io { ref source, .. } if source.kind() == std::io::ErrorKind::PermissionDenied),
                "expected PermissionDenied Io error, got {err:?}"
            );
        }
    }

    // P2-3: Ordinary explicit `refresh_path` target enforces `max_files` and cumulative
    // `max_bytes` before reading bytes from disk.
    {
        let dir = TempDir::new();
        let empty = dir.path().join("zero_files");
        std::fs::create_dir_all(&empty).unwrap();
        let c0 = Catalog::builder()
            .with_limits(FontLimits {
                max_files: 0,
                ..FontLimits::default()
            })
            .with_source(crate::FontSource::Directory(empty.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let added = empty.join("new.ttf");
        std::fs::write(&added, font("TooManyFiles", 400, &[('A', 1)])).unwrap();
        let err = c0.refresh_path(&added, &NoopCheckpoint).unwrap_err();
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::Files)
        );

        let tight = dir.path().join("tight_bytes");
        std::fs::create_dir_all(&tight).unwrap();
        let f_a = font("TightA", 400, &[('A', 1)]);
        let f_b = font("TightB", 400, &[('B', 1)]);
        std::fs::write(tight.join("a.ttf"), &f_a).unwrap();
        let c1 = Catalog::builder()
            .with_limits(FontLimits {
                max_bytes: f_a.len() + 32,
                ..FontLimits::default()
            })
            .with_source(crate::FontSource::Directory(tight.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let b_path = tight.join("b.ttf");
        std::fs::write(&b_path, &f_b).unwrap();
        let err = c1.refresh_path(&b_path, &NoopCheckpoint).unwrap_err();
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::FontBytes)
        );
    }

    // P2-4: Simultaneous multi-root redirect swapping entry counts `[1, 2] -> [2, 1]` under
    // exact `max_directory_entries = 3` succeeds for both explicit `Directory` and `SystemScanner`.
    {
        let dir = TempDir::new();
        let t1 = dir.path().join("swap_t1");
        let t2 = dir.path().join("swap_t2");
        let link = dir.path().join("swap_link");
        std::fs::create_dir_all(t1.join("one")).unwrap();
        std::fs::create_dir_all(t1.join("two")).unwrap();
        std::fs::write(t1.join("one/a.ttf"), font("SwapOld1", 400, &[('A', 1)])).unwrap();
        std::fs::write(t1.join("two/b.ttf"), font("SwapOld2", 400, &[('B', 1)])).unwrap();
        std::fs::write(t1.join("two/c.ttf"), font("SwapOld3", 400, &[('C', 1)])).unwrap();

        std::fs::create_dir_all(t2.join("one")).unwrap();
        std::fs::create_dir_all(t2.join("two")).unwrap();
        std::fs::write(t2.join("one/d.ttf"), font("SwapNew1", 400, &[('D', 1)])).unwrap();
        std::fs::write(t2.join("one/e.ttf"), font("SwapNew2", 400, &[('E', 1)])).unwrap();
        std::fs::write(t2.join("two/f.ttf"), font("SwapNew3", 400, &[('F', 1)])).unwrap();

        if create_dir_symlink(&t1, &link) {
            let r_one = link.join("one");
            let r_two = link.join("two");
            let exp0 = Catalog::builder()
                .with_limits(FontLimits {
                    max_directory_entries: 3,
                    ..FontLimits::default()
                })
                .with_source(crate::FontSource::Directory(r_one.clone()))
                .with_source(crate::FontSource::Directory(r_two.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let sc0 = Catalog::builder()
                .with_limits(FontLimits {
                    max_directory_entries: 3,
                    ..FontLimits::default()
                })
                .with_system_scanner(crate::SystemScanner::from_roots([&r_one, &r_two]))
                .build(&NoopCheckpoint)
                .unwrap();

            remove_dir_symlink(&link);
            assert!(create_dir_symlink(&t2, &link));

            let exp1 = exp0
                .refresh_path(&r_one.join("d.ttf"), &NoopCheckpoint)
                .unwrap();
            assert_eq!(exp1.stats().explicit_directory_entries, 3);
            assert!(exp1.faces_by_family("SwapNew1").next().is_some());
            assert!(exp1.faces_by_family("SwapNew3").next().is_some());

            let sc1 = sc0
                .refresh_path(&r_one.join("d.ttf"), &NoopCheckpoint)
                .unwrap();
            assert_eq!(sc1.stats().system_directory_entries, 3);
            assert!(sc1.faces_by_family("SwapNew1").next().is_some());
            assert!(sc1.faces_by_family("SwapNew3").next().is_some());
        }
    }

    // P2-5: Deleting an entire subtree containing two duplicate scanned fonts and refreshing the
    // first must prune the directory entry and reclaim its metadata when the second is removed on
    // deferred reprobe.
    for lazy in [false, true] {
        let dir = TempDir::new();
        let sub = dir.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let dup_bytes = font("DupSubtree", 400, &[('A', 1)]);
        std::fs::write(sub.join("a.ttf"), &dup_bytes).unwrap();
        std::fs::write(sub.join("b.ttf"), &dup_bytes).unwrap();

        let c0 = Catalog::builder()
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(lazy),
            )
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(c0.stats().system_directory_entries, 3);

        std::fs::remove_dir_all(&sub).unwrap();
        let c1 = c0
            .refresh_path(&sub.join("a.ttf"), &NoopCheckpoint)
            .unwrap();
        let c_empty = Catalog::builder()
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(lazy),
            )
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(
            c1.stats().system_directory_entries,
            0,
            "deferred duplicate removal must prune vanished directory (lazy={lazy})"
        );
        assert_eq!(c1.stats().scanned_faces, 0);
        assert_eq!(c1.stats().metadata_bytes, c_empty.stats().metadata_bytes);
    }

    // P2-11: Lazy scanning an over-`max_system_faces` TTC when only lazy probe digests exist in
    // `hashes` must reject immediately with `SystemFaces` without streaming the whole TTC, even
    // when `max_system_scan_bytes` is large enough to hold the entire file.
    {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = TempDir::new();
        std::fs::write(
            dir.path().join("00-first.ttf"),
            font("LazyFirst", 400, &[('A', 1)]),
        )
        .unwrap();
        let baseline_checks = AtomicUsize::new(0);
        let cp_base = CheckpointFn::new(|stage| {
            if stage == Stage::Discovery {
                baseline_checks.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        Catalog::builder()
            .with_limits(FontLimits {
                max_system_faces: 1,
                max_system_scan_bytes: 8 * 1024 * 1024,
                ..FontLimits::default()
            })
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true),
            )
            .build(&cp_base)
            .unwrap();
        let base_count = baseline_checks.load(Ordering::Relaxed);

        let mut t1 = tables("LazyTtc1", 400, &[('B', 1)]);
        for (tag, data) in &mut t1 {
            if tag == b"glyf" {
                data.resize(2 * 1024 * 1024, 0);
            }
        }
        let big_ttc = collection(&[sfnt(&t1), font("LazyTtc2", 400, &[('C', 1)])]);
        assert!(big_ttc.len() > 2 * 1024 * 1024);
        std::fs::write(dir.path().join("01-big.ttc"), &big_ttc).unwrap();

        let discovery_checks = AtomicUsize::new(0);
        let cp = CheckpointFn::new(|stage| {
            if stage == Stage::Discovery {
                discovery_checks.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        let err = Catalog::builder()
            .with_limits(FontLimits {
                max_system_faces: 1,
                max_system_scan_bytes: 8 * 1024 * 1024,
                ..FontLimits::default()
            })
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true),
            )
            .build(&cp)
            .unwrap_err();
        assert_eq!(
            err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemFaces)
        );
        // Streaming a 2 MiB TTC in 64 KiB chunks performs >= 33 extra `Stage::Discovery` checks
        // beyond the single-file baseline.
        let delta = discovery_checks
            .load(Ordering::Relaxed)
            .saturating_sub(base_count);
        assert!(
            delta < 15,
            "lazy scan with no full hashes must not stream-hash over-limit TTC (delta={delta})"
        );
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
fn create_dir_symlink(target: &std::path::Path, link: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        match std::os::unix::fs::symlink(target, link) {
            Ok(()) => true,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
                ) =>
            {
                false
            }
            Err(err) => panic!("unexpected unix symlink error ({target:?} -> {link:?}): {err}"),
        }
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_dir(target, link) {
            Ok(()) => true,
            // ERROR_PRIVILEGE_NOT_HELD (1314) when Windows Developer Mode / SeCreateSymbolicLinkPrivilege is absent.
            Err(err)
                if err.raw_os_error() == Some(1314)
                    || matches!(
                        err.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
                    ) =>
            {
                false
            }
            Err(err) => panic!("unexpected symlink_dir error ({target:?} -> {link:?}): {err}"),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
fn create_file_symlink(target: &std::path::Path, link: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        match std::os::unix::fs::symlink(target, link) {
            Ok(()) => true,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
                ) =>
            {
                false
            }
            Err(err) => panic!("unexpected unix symlink error ({target:?} -> {link:?}): {err}"),
        }
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_file(target, link) {
            Ok(()) => true,
            Err(err)
                if err.raw_os_error() == Some(1314)
                    || matches!(
                        err.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
                    ) =>
            {
                false
            }
            Err(err) => panic!("unexpected symlink_file error ({target:?} -> {link:?}): {err}"),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
fn remove_dir_symlink(link: &std::path::Path) {
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(link).unwrap();
    #[cfg(not(any(unix, windows)))]
    let _ = link;
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round6_missing_parentdir_redirect_with_delete_other_entries_and_file_symlink_guard() {
    use crate::test_font::TempDir;

    // P2-1: Non-existent intermediate directory (`root/missing/../a.ttf`) and file-as-dir
    // (`root/a.ttf/../a.ttf`) must NEVER lexically fold and delete untouched `root/a.ttf`.
    {
        let dir = TempDir::new();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let a_path = root.join("a.ttf");
        std::fs::write(&a_path, font("KeepRealA", 400, &[('A', 1)])).unwrap();

        let missing_parent = root.join("missing").join("..").join("a.ttf");
        let file_parent = root.join("a.ttf").join("..").join("a.ttf");

        let exp0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let exp1 = exp0.refresh_path(&missing_parent, &NoopCheckpoint).unwrap();
        assert_eq!(exp1.stats().initial_faces, 1);
        assert!(exp1.faces_by_family("KeepRealA").next().is_some());
        match exp0.refresh_path(&file_parent, &NoopCheckpoint) {
            Ok(exp2) => {
                assert_eq!(exp2.stats().initial_faces, 1);
                assert!(exp2.faces_by_family("KeepRealA").next().is_some());
            }
            Err(err) => assert_eq!(err.kind(), crate::ErrorKind::Io),
        }

        for lazy in [false, true] {
            let sc0 = Catalog::builder()
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&root]).with_lazy_hashing(lazy),
                )
                .build(&NoopCheckpoint)
                .unwrap();
            let sc1 = sc0.refresh_path(&missing_parent, &NoopCheckpoint).unwrap();
            assert_eq!(sc1.stats().scanned_faces, 1);
            assert!(sc1.faces_by_family("KeepRealA").next().is_some());
            match sc0.refresh_path(&file_parent, &NoopCheckpoint) {
                Ok(sc2) => {
                    assert_eq!(sc2.stats().scanned_faces, 1);
                    assert!(sc2.faces_by_family("KeepRealA").next().is_some());
                }
                Err(err) => assert_eq!(err.kind(), crate::ErrorKind::Io),
            }
        }
    }

    // P2-2: Simultaneous redirect of R1 (1 -> 2 fonts) and deletion of R2's 1 font under
    // `max_directory_entries = 2` must succeed regardless of `(R1, R2)` registration order.
    {
        let dir = TempDir::new();
        let r1_old = dir.path().join("r1_old");
        let r1_new = dir.path().join("r1_new");
        let r1_link = dir.path().join("r1_link");
        let r2 = dir.path().join("r2");
        std::fs::create_dir_all(&r1_old).unwrap();
        std::fs::create_dir_all(&r1_new).unwrap();
        std::fs::create_dir_all(&r2).unwrap();
        std::fs::write(r1_old.join("a.ttf"), font("R1Old", 400, &[('A', 1)])).unwrap();
        std::fs::write(r1_new.join("n1.ttf"), font("R1New1", 400, &[('B', 1)])).unwrap();
        std::fs::write(r1_new.join("n2.ttf"), font("R1New2", 400, &[('C', 1)])).unwrap();
        let r2_old = r2.join("old.ttf");
        std::fs::write(&r2_old, font("R2Old", 400, &[('D', 1)])).unwrap();

        if create_dir_symlink(&r1_old, &r1_link) {
            let exp0 = Catalog::builder()
                .with_limits(FontLimits {
                    max_directory_entries: 2,
                    ..FontLimits::default()
                })
                .with_source(crate::FontSource::Directory(r1_link.clone()))
                .with_source(crate::FontSource::Directory(r2.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let sc0 = Catalog::builder()
                .with_limits(FontLimits {
                    max_directory_entries: 2,
                    ..FontLimits::default()
                })
                .with_system_scanner(crate::SystemScanner::from_roots([&r1_link, &r2]))
                .build(&NoopCheckpoint)
                .unwrap();

            remove_dir_symlink(&r1_link);
            assert!(create_dir_symlink(&r1_new, &r1_link));
            std::fs::remove_file(&r2_old).unwrap();

            let exp1 = exp0.refresh_path(&r2_old, &NoopCheckpoint).unwrap();
            assert_eq!(exp1.stats().explicit_directory_entries, 2);
            assert!(exp1.faces_by_family("R1New1").next().is_some());
            assert!(exp1.faces_by_family("R1New2").next().is_some());
            assert!(exp1.faces_by_family("R2Old").next().is_none());

            let sc1 = sc0.refresh_path(&r2_old, &NoopCheckpoint).unwrap();
            assert_eq!(sc1.stats().system_directory_entries, 2);
            assert!(sc1.faces_by_family("R1New1").next().is_some());
            assert!(sc1.faces_by_family("R1New2").next().is_some());
            assert!(sc1.faces_by_family("R2Old").next().is_none());
        }
    }

    // P2-3: Deleting a subtree containing non-font entries (`README`) must reclaim all counted
    // directory entries so adding 3 new fonts under `max_directory_entries = 3` succeeds.
    {
        let dir = TempDir::new();
        let root = dir.path().join("nonfont_root");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let sub_font = sub.join("a.ttf");
        std::fs::write(&sub_font, font("SubFont", 400, &[('A', 1)])).unwrap();
        std::fs::write(sub.join("README"), b"not a font").unwrap();

        let exp0 = Catalog::builder()
            .with_limits(FontLimits {
                max_directory_entries: 3,
                ..FontLimits::default()
            })
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(exp0.stats().explicit_directory_entries, 3);

        let sc0 = Catalog::builder()
            .with_limits(FontLimits {
                max_directory_entries: 3,
                ..FontLimits::default()
            })
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(sc0.stats().system_directory_entries, 3);

        std::fs::remove_dir_all(&sub).unwrap();
        let mut exp = exp0.refresh_path(&sub_font, &NoopCheckpoint).unwrap();
        assert_eq!(exp.stats().explicit_directory_entries, 0);
        let mut sc = sc0.refresh_path(&sub_font, &NoopCheckpoint).unwrap();
        assert_eq!(sc.stats().system_directory_entries, 0);

        for (i, fam) in ["NewOne", "NewTwo", "NewThree"].into_iter().enumerate() {
            let p = root.join(format!("n{i}.ttf"));
            std::fs::write(&p, font(fam, 400, &[('A', 1)])).unwrap();
            exp = exp.refresh_path(&p, &NoopCheckpoint).unwrap();
            sc = sc.refresh_path(&p, &NoopCheckpoint).unwrap();
        }
        assert_eq!(exp.stats().explicit_directory_entries, 3);
        assert_eq!(exp.stats().initial_faces, 3);
        assert_eq!(sc.stats().system_directory_entries, 3);
        assert_eq!(sc.stats().scanned_faces, 3);
    }

    // P2-4: Replacing an explicit `FontSource::File(a.ttf)` with a leaf symlink to `b.ttf` and
    // calling `refresh_path(b.ttf)` must reject the leaf symlink just like a full build.
    {
        let dir = TempDir::new();
        let a_path = dir.path().join("a.ttf");
        let b_path = dir.path().join("b.ttf");
        std::fs::write(&a_path, font("OrigA", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("TargetB", 400, &[('B', 1)])).unwrap();

        let c0 = Catalog::builder()
            .with_source(crate::FontSource::File(a_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::remove_file(&a_path).unwrap();
        if create_file_symlink(&b_path, &a_path) {
            let err = c0
                .refresh_path(&b_path, &NoopCheckpoint)
                .expect_err("explicit FontSource::File replaced by leaf symlink must fail");
            assert_eq!(err.kind(), crate::ErrorKind::InvalidSource);
        }
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round7_dir_budget_reappear_deleted_shadowed_explicit_and_batch_cancel() {
    use crate::control::CheckpointFn;
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // P2-1: With `max_directory_entries = 1`, when absent `R1` reappears with 1 font while `R2`
    // retains its existing font `b.ttf`, `refresh_path(R2/b.ttf)` must fail with the directory
    // entry limit in BOTH `(R1, R2)` and `(R2, R1)` registration orders for both explicit
    // `Directory` and `SystemScanner`.
    for reverse_order in [false, true] {
        let dir = TempDir::new();
        let r1 = dir.path().join("r1");
        let r2 = dir.path().join("r2");
        std::fs::create_dir_all(&r1).unwrap();
        std::fs::create_dir_all(&r2).unwrap();
        let r2_font = r2.join("b.ttf");
        std::fs::write(&r2_font, font("R2Keep", 400, &[('B', 1)])).unwrap();

        let limits = FontLimits {
            max_directory_entries: 1,
            ..FontLimits::default()
        };

        // Explicit `Directory`: start with empty `R1` + `R2/b.ttf`, remove `R1`, refresh once so
        // `R1` is recorded as missing (canonical_root = None), then recreate `R1` with `a.ttf`.
        let mut exp_builder = Catalog::builder().with_limits(limits.clone());
        if reverse_order {
            exp_builder = exp_builder
                .with_source(crate::FontSource::Directory(r2.clone()))
                .with_source(crate::FontSource::Directory(r1.clone()));
        } else {
            exp_builder = exp_builder
                .with_source(crate::FontSource::Directory(r1.clone()))
                .with_source(crate::FontSource::Directory(r2.clone()));
        }
        let exp0 = exp_builder.build(&NoopCheckpoint).unwrap();
        std::fs::remove_dir_all(&r1).unwrap();
        let exp_missing = exp0
            .refresh_path(&r1.join("absent.ttf"), &NoopCheckpoint)
            .unwrap();
        assert_eq!(exp_missing.stats().explicit_directory_entries, 1);

        // `SystemScanner`: `R1` is already absent at build time.
        let scan_roots = if reverse_order {
            [&r2, &r1]
        } else {
            [&r1, &r2]
        };
        let sc0 = Catalog::builder()
            .with_limits(limits)
            .with_system_scanner(crate::SystemScanner::from_roots(scan_roots))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(sc0.stats().system_directory_entries, 1);

        // Recreate `R1` with `a.ttf` and refresh `R2/b.ttf`.
        std::fs::create_dir_all(&r1).unwrap();
        std::fs::write(r1.join("a.ttf"), font("R1New", 400, &[('A', 1)])).unwrap();

        let exp_err = exp_missing
            .refresh_path(&r2_font, &NoopCheckpoint)
            .expect_err(
                "reappeared explicit dir + existing dir must enforce max_directory_entries",
            );
        assert_eq!(
            exp_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::DirectoryEntries),
            "reverse_order={reverse_order}"
        );

        let sc_err = sc0.refresh_path(&r2_font, &NoopCheckpoint).expect_err(
            "reappeared scan root + existing scan root must enforce max_directory_entries",
        );
        assert_eq!(
            sc_err.resource_limit().map(|l| l.resource),
            Some(ResourceKind::SystemDirectoryEntries),
            "reverse_order={reverse_order}"
        );
    }

    // P2-2: Deleting a subdirectory containing both an active explicit `Directory` font (`a.ttf`)
    // and its unretained shadowed duplicate-descriptor backup (`b.ttf`), then refreshing only
    // `sub/a.ttf`, must drop the vanished backup cleanly, prune `sub`, and reclaim directory
    // entries and metadata bytes instead of failing with `Error::Io(NotFound)`.
    {
        let dir = TempDir::new();
        let root = dir.path().join("explicit_shadow_root");
        std::fs::create_dir_all(&root).unwrap();
        let empty_ref = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();

        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        std::fs::write(&a_path, font("ShadowDup", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("ShadowDup", 400, &[('A', 1), ('B', 2)])).unwrap();

        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat0.stats().initial_faces, 1);
        assert_eq!(cat0.stats().explicit_directory_entries, 3); // sub + a.ttf + b.ttf

        std::fs::remove_dir_all(&sub).unwrap();
        let cat1 = cat0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(cat1.stats().initial_faces, 0);
        assert_eq!(cat1.stats().input_files, 0);
        assert_eq!(cat1.stats().explicit_directory_entries, 0);
        assert_eq!(
            cat1.stats().metadata_bytes,
            empty_ref.stats().metadata_bytes,
            "vanished subtree directory metadata must be fully reclaimed"
        );
    }

    // P2-4: Batch path invalidation in `FontRegistry::refresh_path` honors cooperative
    // cancellation during `Stage::Admission` and preserves untouched pinned selections in a single
    // pass once allowed to complete.
    {
        let dir = TempDir::new();
        let scan_dir = dir.path().join("many_scan");
        std::fs::create_dir_all(&scan_dir).unwrap();
        for idx in 0..160u16 {
            std::fs::write(
                scan_dir.join(format!("s{idx:03}.ttf")),
                font(&format!("ScanMany{idx:03}"), 400, &[('A', 1)]),
            )
            .unwrap();
        }
        let cat0 = Catalog::builder()
            .with_source(font("UnaffectedPin", 400, &[('U', 1)]))
            .with_system_scanner(crate::SystemScanner::from_roots([&scan_dir]))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = FontRegistry::new(cat0.clone());
        for w in 100..260u16 {
            let q = FontQuery {
                families: vec![crate::FamilyName::Named("UnaffectedPin".into())],
                weight: FontWeight(w),
                ..FontQuery::default()
            };
            assert!(reg.resolve(&q, &NoopCheckpoint).unwrap().is_some());
        }
        assert_eq!(reg.stats().pinned_selections, 160);

        let first_scan = scan_dir.join("s000.ttf");
        std::fs::remove_dir_all(&scan_dir).unwrap();

        // Measure `Stage::Admission` checks inside `Catalog::refresh_path` alone, then cancel
        // shortly into `FontRegistry::refresh_path`'s batch invalidation phase.
        let catalog_checks = AtomicUsize::new(0);
        let measure_cp = CheckpointFn::new(|stage| {
            if stage == Stage::Admission {
                catalog_checks.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        let _ = cat0.refresh_path(&first_scan, &measure_cp).unwrap();
        let cat_admission_count = catalog_checks.load(Ordering::Relaxed);

        let seen_reg = AtomicUsize::new(0);
        let cancel_at = cat_admission_count + 3;
        let cancel_cp = CheckpointFn::new(|stage| {
            if stage == Stage::Admission && seen_reg.fetch_add(1, Ordering::Relaxed) >= cancel_at {
                return Err(crate::control::Abort::Cancelled);
            }
            Ok(())
        });
        let err = reg
            .refresh_path(&first_scan, &cancel_cp)
            .err()
            .expect("batch path invalidation must honor Stage::Admission cancellation");
        assert_eq!(err.kind(), crate::ErrorKind::Cancelled);
        assert_eq!(
            reg.stats().pinned_selections,
            160,
            "cancelled refresh_path must leave original registry intact"
        );

        let updated = reg.refresh_path(&first_scan, &NoopCheckpoint).unwrap();
        assert_eq!(updated.catalog().stats().scanned_faces, 0);
        assert_eq!(updated.stats().pinned_selections, 160);
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round8_identical_backup_delete_overlapping_redirect_reclaim_order_and_symlink_flip() {
    use crate::control::CheckpointFn;
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // P1-1: Identical-byte explicit `Directory` backups must NEVER resurrect deleted or stale
    // bytes from `old_blobs` without checking/reading the actual disk file.
    {
        let dir = TempDir::new();
        let root = dir.path().join("identical_backup_root");
        std::fs::create_dir_all(&root).unwrap();
        let empty_ref = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();

        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        let same_bytes = font("IdenticalDup", 400, &[('A', 1)]);
        std::fs::write(&a_path, &same_bytes).unwrap();
        std::fs::write(&b_path, &same_bytes).unwrap();

        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat0.stats().initial_faces, 1);
        assert_eq!(cat0.stats().explicit_directory_entries, 3);

        // Case A: Delete entire `sub/` and refresh `sub/a.ttf` -> `sub/b.ttf` must NOT resurrect.
        std::fs::remove_dir_all(&sub).unwrap();
        let cat_del = cat0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(cat_del.stats().initial_faces, 0);
        assert_eq!(cat_del.stats().input_files, 0);
        assert_eq!(cat_del.stats().explicit_directory_entries, 0);
        assert_eq!(
            cat_del.stats().metadata_bytes,
            empty_ref.stats().metadata_bytes
        );

        // Case B: Overwrite `sub/b.ttf` with new bytes, delete `sub/a.ttf`, refresh `sub/a.ttf`
        // -> must load `sub/b.ttf`'s NEW bytes instead of resurrecting `a.ttf`'s old bytes.
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(&a_path, &same_bytes).unwrap();
        std::fs::write(&b_path, &same_bytes).unwrap();
        let cat_mod0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::write(&b_path, font("ModifiedBackup", 400, &[('Z', 1)])).unwrap();
        std::fs::remove_file(&a_path).unwrap();
        let cat_mod1 = cat_mod0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert!(cat_mod1.faces_by_family("IdenticalDup").next().is_none());
        assert!(cat_mod1.faces_by_family("ModifiedBackup").next().is_some());
    }

    // P1-2: When a redirected root overlaps an existing root (`[B, L -> A]` redirected to
    // `[B, L -> B]` while `B/x.ttf` was modified and only `B/y.ttf` is refreshed), both roots must
    // observe the single current version of `B/x.ttf` across explicit and scanned sources.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::write(dir_a.join("a.ttf"), font("OnlyA", 400, &[('A', 1)])).unwrap();
        let bx = dir_b.join("x.ttf");
        let by = dir_b.join("y.ttf");
        std::fs::write(&bx, font("OverlapFam", 400, &[('A', 1)])).unwrap();
        std::fs::write(&by, font("SiblingY", 400, &[('Y', 1)])).unwrap();

        if create_dir_symlink(&dir_a, &link_l) {
            let exp0 = Catalog::builder()
                .with_source(crate::FontSource::Directory(dir_b.clone()))
                .with_source(crate::FontSource::Directory(link_l.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let file_and_dir0 = Catalog::builder()
                .with_source(crate::FontSource::File(bx.clone()))
                .with_source(crate::FontSource::Directory(link_l.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let scan0 = Catalog::builder()
                .with_system_scanner(crate::SystemScanner::from_roots([&dir_b, &link_l]))
                .build(&NoopCheckpoint)
                .unwrap();

            // Modify `B/x.ttf` (same descriptor, different coverage 'X') and redirect `L -> B`.
            std::fs::write(&bx, font("OverlapFam", 400, &[('X', 1), ('W', 2)])).unwrap();
            remove_dir_symlink(&link_l);
            assert!(create_dir_symlink(&dir_b, &link_l));

            let exp1 = exp0.refresh_path(&by, &NoopCheckpoint).unwrap();
            let exp_faces: Vec<_> = exp1.faces_by_family("OverlapFam").collect();
            assert_eq!(exp_faces.len(), 1);
            assert!(
                exp_faces[0].covers_scalar('X') && !exp_faces[0].covers_scalar('A'),
                "overlapping redirected explicit dir must publish only the new version of B/x.ttf"
            );

            let fd1 = file_and_dir0.refresh_path(&by, &NoopCheckpoint).unwrap();
            let fd_faces: Vec<_> = fd1.faces_by_family("OverlapFam").collect();
            assert_eq!(fd_faces.len(), 1);
            assert!(
                fd_faces[0].covers_scalar('X') && !fd_faces[0].covers_scalar('A'),
                "overlapping explicit File + redirected Directory must share the new version"
            );

            let scan1 = scan0.refresh_path(&by, &NoopCheckpoint).unwrap();
            let sc_faces: Vec<_> = scan1.faces_by_family("OverlapFam").collect();
            assert_eq!(sc_faces.len(), 1);
            assert!(
                sc_faces[0].covers_scalar('X') && !sc_faces[0].covers_scalar('A'),
                "overlapping redirected scan root must publish only the new version of B/x.ttf"
            );
            let reg = FontRegistry::new(scan1);
            let admitted = reg
                .resolve(&FontQuery::new(["OverlapFam"]), &NoopCheckpoint)
                .unwrap()
                .expect("admitting overlapping redirected scan face must succeed cleanly");
            assert_eq!(admitted.face.metadata().family(), Some("OverlapFam"));
        }
    }

    // P2-1: Deleting a subtree containing an active font + shadowed backup while a second root
    // reappears with 2 fonts under `max_directory_entries = 3` must reclaim the vanished backup
    // and ancestor dir BEFORE walking the reappeared root.
    {
        let dir = TempDir::new();
        let r1 = dir.path().join("r1");
        let r2 = dir.path().join("r2");
        let sub = r1.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&r2).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        std::fs::write(&a_path, font("SubShadow", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("SubShadow", 400, &[('A', 1), ('B', 2)])).unwrap();

        let limits = FontLimits {
            max_directory_entries: 3,
            ..FontLimits::default()
        };
        let exp0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::Directory(r1.clone()))
            .with_source(crate::FontSource::Directory(r2.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::remove_dir_all(&r2).unwrap();
        let exp_missing = exp0
            .refresh_path(&r2.join("gone.ttf"), &NoopCheckpoint)
            .unwrap();
        assert_eq!(exp_missing.stats().explicit_directory_entries, 3);

        let sc0 = Catalog::builder()
            .with_limits(limits)
            .with_system_scanner(crate::SystemScanner::from_roots([&r1, &r2]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(sc0.stats().system_directory_entries, 3);

        // Simultaneously delete `r1/sub` and recreate `r2` with 2 fonts.
        std::fs::remove_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&r2).unwrap();
        std::fs::write(r2.join("n1.ttf"), font("New1", 400, &[('1', 1)])).unwrap();
        std::fs::write(r2.join("n2.ttf"), font("New2", 400, &[('2', 1)])).unwrap();

        let exp1 = exp_missing.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(exp1.stats().explicit_directory_entries, 2);
        assert_eq!(exp1.stats().initial_faces, 2);

        let sc1 = sc0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(sc1.stats().system_directory_entries, 2);
        assert_eq!(sc1.stats().scanned_faces, 2);
    }

    // P2-2: Replacing a skipped font-extension symlink `a.ttf` with a regular font file under
    // `max_directory_entries = 1` must reuse its existing directory entry slot (entries == 1,
    // never 2), and deleting the skipped symlink must reclaim its slot (entries == 0).
    {
        let dir = TempDir::new();
        let outside = dir.path().join("outside.ttf");
        std::fs::write(&outside, font("Outside", 400, &[('O', 1)])).unwrap();
        let root = dir.path().join("symlink_flip_root");
        std::fs::create_dir_all(&root).unwrap();
        let link_font = root.join("a.ttf");

        if create_file_symlink(&outside, &link_font) {
            let limits = FontLimits {
                max_directory_entries: 1,
                ..FontLimits::default()
            };
            let exp0 = Catalog::builder()
                .with_limits(limits.clone())
                .with_source(crate::FontSource::Directory(root.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let sc0 = Catalog::builder()
                .with_limits(limits)
                .with_system_scanner(crate::SystemScanner::from_roots([&root]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(exp0.stats().explicit_directory_entries, 1);
            assert_eq!(sc0.stats().system_directory_entries, 1);

            // Replace symlink with regular font file in-place.
            std::fs::remove_file(&link_font).unwrap();
            std::fs::write(&link_font, font("RealNow", 400, &[('R', 1)])).unwrap();

            let exp1 = exp0.refresh_path(&link_font, &NoopCheckpoint).unwrap();
            assert_eq!(exp1.stats().explicit_directory_entries, 1);
            assert!(exp1.faces_by_family("RealNow").next().is_some());

            let sc1 = sc0.refresh_path(&link_font, &NoopCheckpoint).unwrap();
            assert_eq!(sc1.stats().system_directory_entries, 1);
            assert!(sc1.faces_by_family("RealNow").next().is_some());

            // Deleting a skipped symlink also reclaims its entry count back to 0.
            std::fs::remove_file(&link_font).unwrap();
            let exp_del = exp0.refresh_path(&link_font, &NoopCheckpoint).unwrap();
            assert_eq!(exp_del.stats().explicit_directory_entries, 0);
            let sc_del = sc0.refresh_path(&link_font, &NoopCheckpoint).unwrap();
            assert_eq!(sc_del.stats().system_directory_entries, 0);
        }
    }

    // P2-6: Selection revalidation after catalog change honors cooperative cancellation and
    // memoizes repeated family comparisons cleanly.
    {
        let dir = TempDir::new();
        let changed_file = dir.path().join("changed.ttf");
        std::fs::write(&changed_file, font("ChangedFam", 400, &[('C', 1)])).unwrap();
        let cat0 = Catalog::builder()
            .with_source(font("ManyWeights", 400, &[('A', 1)]))
            .with_source(crate::FontSource::File(changed_file.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg = FontRegistry::new(cat0);
        for w in 100..300u16 {
            let q = FontQuery {
                families: vec![crate::FamilyName::Named("ManyWeights".into())],
                weight: FontWeight(w),
                ..FontQuery::default()
            };
            assert!(reg.resolve(&q, &NoopCheckpoint).unwrap().is_some());
        }
        std::fs::remove_file(&changed_file).unwrap();

        // Measure total Stage::Admission checks on a successful refresh, then cancel on the final
        // check right before publication to prove the post-revalidation / final checkpoint fires.
        let total_checks = AtomicUsize::new(0);
        let measure_cp = CheckpointFn::new(|stage| {
            if stage == Stage::Admission {
                total_checks.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        let updated = reg.refresh_path(&changed_file, &measure_cp).unwrap();
        assert_eq!(updated.stats().pinned_selections, 200);
        let total = total_checks.load(Ordering::Relaxed);
        assert!(
            total >= 5,
            "expected multiple batched Admission checkpoints (got {total})"
        );

        let seen = AtomicUsize::new(0);
        let cancel_last = CheckpointFn::new(|stage| {
            if stage == Stage::Admission && seen.fetch_add(1, Ordering::Relaxed) + 1 == total {
                return Err(crate::control::Abort::Cancelled);
            }
            Ok(())
        });
        let err = reg
            .refresh_path(&changed_file, &cancel_last)
            .err()
            .expect("cancelling at final Stage::Admission checkpoint must abort refresh");
        assert_eq!(err.kind(), crate::ErrorKind::Cancelled);
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round9_alias_retarget_explicit_scan_toctou_dir_swap_reuse_paths_and_policy_invalidation() {
    use crate::control::CheckpointFn;
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicBool, Ordering};

    // P1-1: Parent-symlink alias retarget of `FontSource::File(L/x.ttf)` combined with a
    // directory redirect `R -> A` must judge overlap on `L/x.ttf`'s CURRENT canonical path and
    // must never poison `shared_reads[A/x.ttf]` with `B/x.ttf`'s bytes (tested in both directions).
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let dir_c = dir.path().join("dir_c");
        let link_l = dir.path().join("link_l");
        let link_r = dir.path().join("link_r");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        std::fs::write(dir_a.join("x.ttf"), font("FontFromA", 400, &[('A', 1)])).unwrap();
        std::fs::write(dir_a.join("y.ttf"), font("SiblingA", 400, &[('Y', 1)])).unwrap();
        std::fs::write(dir_b.join("x.ttf"), font("FontFromB", 400, &[('B', 1)])).unwrap();
        std::fs::write(dir_c.join("x.ttf"), font("FontFromC", 400, &[('C', 1)])).unwrap();

        if create_dir_symlink(&dir_a, &link_l) && create_dir_symlink(&dir_c, &link_r) {
            // Direction 1: `File(L/x.ttf)` initially `A/x.ttf`, `Directory(R)` initially `C`.
            // Retarget `L -> B` and `R -> A`, refresh `R/y.ttf`: `R` must publish `FontFromA`,
            // never `FontFromB`.
            let c0 = Catalog::builder()
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .with_source(crate::FontSource::Directory(link_r.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            remove_dir_symlink(&link_l);
            remove_dir_symlink(&link_r);
            assert!(create_dir_symlink(&dir_b, &link_l));
            assert!(create_dir_symlink(&dir_a, &link_r));
            let c1 = c0
                .refresh_path(&link_r.join("y.ttf"), &NoopCheckpoint)
                .unwrap();
            assert!(
                c1.faces_by_family("FontFromA").next().is_some(),
                "Directory(R -> A) must still publish A/x.ttf without cache poisoning from L -> B"
            );
            assert!(
                c1.faces_by_family("FontFromB").next().is_none(),
                "untouched File(L -> B) must not leak B/x.ttf into A/x.ttf's shared_reads"
            );

            // Direction 2: `File(L/x.ttf)` initially `C/x.ttf`, `Directory(R)` initially `B`.
            // Retarget BOTH `L -> A` and `R -> A` while modifying `A/x.ttf`, refresh `R/y.ttf`:
            // BOTH must observe the current `FontFromA_V2`.
            remove_dir_symlink(&link_l);
            remove_dir_symlink(&link_r);
            assert!(create_dir_symlink(&dir_c, &link_l));
            assert!(create_dir_symlink(&dir_b, &link_r));
            let d0 = Catalog::builder()
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .with_source(crate::FontSource::Directory(link_r.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            std::fs::write(dir_a.join("x.ttf"), font("FontFromA_V2", 400, &[('V', 1)])).unwrap();
            remove_dir_symlink(&link_l);
            remove_dir_symlink(&link_r);
            assert!(create_dir_symlink(&dir_a, &link_l));
            assert!(create_dir_symlink(&dir_a, &link_r));
            let d1 = d0
                .refresh_path(&link_r.join("y.ttf"), &NoopCheckpoint)
                .unwrap();
            assert!(d1.faces_by_family("FontFromC").next().is_none());
            assert_eq!(d1.faces_by_family("FontFromA_V2").count(), 1);
        }
    }

    // P1-2: Same physical file registered as BOTH `FontSource::File` and inside a `SystemScanner`
    // root must reuse the single read bytes from explicit replay during `refresh_path`, even if
    // the disk file is mutated during the first `Stage::Discovery` checkpoint.
    for lazy in [false, true] {
        let dir = TempDir::new();
        let scan_dir = dir.path().join("toctou_scan");
        std::fs::create_dir_all(&scan_dir).unwrap();
        let x_path = scan_dir.join("x.ttf");
        std::fs::write(&x_path, font("SharedV0", 400, &[('A', 1)])).unwrap();

        let c0 = Catalog::builder()
            .with_source(crate::FontSource::File(x_path.clone()))
            .with_system_scanner(
                crate::SystemScanner::from_roots([&scan_dir]).with_lazy_hashing(lazy),
            )
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::write(&x_path, font("SharedV1", 400, &[('B', 1)])).unwrap();

        let mutated = AtomicBool::new(false);
        let x_for_cp = x_path.clone();
        let cp = CheckpointFn::new(|stage| {
            if stage == Stage::Discovery && !mutated.swap(true, Ordering::SeqCst) {
                std::fs::write(&x_for_cp, font("SharedV2_Raced", 400, &[('C', 1)])).unwrap();
            }
            Ok(())
        });
        let c1 = c0.refresh_path(&x_path, &cp).unwrap();
        assert!(mutated.load(Ordering::SeqCst));
        assert_eq!(c1.stats().initial_faces, 1);
        assert_eq!(c1.stats().scanned_faces, 0);
        assert!(c1.faces_by_family("SharedV1").next().is_some());
        assert!(
            c1.faces_by_family("SharedV2_Raced").next().is_none(),
            "scanner must reuse explicit replay bytes rather than publishing a raced V2 (lazy={lazy})"
        );
        let reg = FontRegistry::new(c1);
        assert!(
            reg.resolve(&FontQuery::new(["SharedV1"]), &NoopCheckpoint)
                .unwrap()
                .is_some()
        );
    }

    // P1-3: A font-extension directory `root/swap.ttf/child.ttf` replaced by a regular font file
    // `root/swap.ttf` must drop `child.ttf`, reclaim directory budgets, and publish only `swap.ttf`
    // across explicit `Directory`, eager `SystemScanner`, and lazy `SystemScanner`.
    {
        let dir = TempDir::new();
        let root = dir.path().join("dir_swap_root");
        let swap_dir = root.join("swap.ttf");
        std::fs::create_dir_all(&swap_dir).unwrap();
        std::fs::write(
            swap_dir.join("child.ttf"),
            font("OldChild", 400, &[('C', 1)]),
        )
        .unwrap();

        let exp0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let eager0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root]).with_lazy_hashing(false))
            .build(&NoopCheckpoint)
            .unwrap();
        let lazy0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root]).with_lazy_hashing(true))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_dir_all(&swap_dir).unwrap();
        std::fs::write(&swap_dir, font("NewRegularSwap", 400, &[('N', 1)])).unwrap();

        let exp1 = exp0.refresh_path(&swap_dir, &NoopCheckpoint).unwrap();
        assert!(exp1.faces_by_family("OldChild").next().is_none());
        assert!(exp1.faces_by_family("NewRegularSwap").next().is_some());
        assert_eq!(exp1.stats().initial_faces, 1);
        assert_eq!(exp1.stats().explicit_directory_entries, 1);

        for (label, sc0) in [("eager", eager0), ("lazy", lazy0)] {
            let sc1 = sc0.refresh_path(&swap_dir, &NoopCheckpoint).unwrap();
            assert!(
                sc1.faces_by_family("OldChild").next().is_none(),
                "stale child under replaced dir must vanish ({label})"
            );
            assert!(sc1.faces_by_family("NewRegularSwap").next().is_some());
            assert_eq!(sc1.stats().scanned_faces, 1);
            assert_eq!(sc1.stats().system_directory_entries, 1);
        }
    }

    // P2-1: Mounting an unrelated empty `SystemScanner` (`reuse_paths = true`) must not cause a
    // deleted identical-byte explicit `Directory` backup to resurrect from `retained_blob`.
    {
        let dir = TempDir::new();
        let root = dir.path().join("reuse_backup_root");
        let empty_scan = dir.path().join("empty_scan");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&empty_scan).unwrap();
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        let same_bytes = font("ReuseIdenticalDup", 400, &[('A', 1)]);
        std::fs::write(&a_path, &same_bytes).unwrap();
        std::fs::write(&b_path, &same_bytes).unwrap();

        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([&empty_scan]))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::remove_dir_all(&sub).unwrap();
        let cat1 = cat0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(cat1.stats().initial_faces, 0);
        assert_eq!(cat1.stats().input_files, 0);
        assert_eq!(cat1.stats().explicit_directory_entries, 0);
    }

    // P2-3: Selections produced via `HostSelectionPolicy::explicit_face` (such as custom aliases
    // outside `family_index` when a native platform service is attached) must be invalidated
    // whenever catalog faces or order change.
    #[cfg(all(
        feature = "platform-query",
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        )
    ))]
    {
        struct FirstFacePolicy;
        impl super::HostSelectionPolicy for FirstFacePolicy {
            fn explicit_face(
                &self,
                family: &crate::FamilyName,
                _query: &FontQuery,
            ) -> Option<usize> {
                matches!(family, crate::FamilyName::Named(name) if name == "HostAliasFirst")
                    .then_some(0)
            }

            fn selection_bytes(
                &self,
                _charge: super::SelectionCharge<'_>,
                _control: &dyn crate::Checkpoint,
            ) -> Result<usize, crate::Error> {
                Ok(1)
            }
        }

        match crate::PlatformCatalog::open(&NoopCheckpoint) {
            Ok(platform) => {
                let dir = TempDir::new();
                let root = dir.path().join("policy_dir");
                std::fs::create_dir_all(&root).unwrap();
                std::fs::write(
                    root.join("02-second.ttf"),
                    font("SecondFace", 400, &[('B', 1)]),
                )
                .unwrap();

                let cat0 = Catalog::builder()
                    .with_source(crate::FontSource::Directory(root.clone()))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg0 = FontRegistry::new(cat0);
                let q = FontQuery::new(["HostAliasFirst"]);
                let first = reg0
                    .resolve_with_policy(&q, &NoopCheckpoint, &FirstFacePolicy)
                    .unwrap()
                    .expect("host policy should map custom alias to initial_faces[0]");
                assert_eq!(first.face.metadata().family(), Some("SecondFace"));

                // Add a lexicographically earlier file `01-first.ttf` and refresh.
                let earlier = root.join("01-first.ttf");
                std::fs::write(&earlier, font("FirstFace", 400, &[('A', 1)])).unwrap();
                let reg1 = reg0.refresh_path(&earlier, &NoopCheckpoint).unwrap();
                let after = reg1
                    .resolve_with_policy(&q, &NoopCheckpoint, &FirstFacePolicy)
                    .unwrap()
                    .expect("host policy should resolve new initial_faces[0] after refresh");
                assert_eq!(
                    after.face.metadata().family(),
                    Some("FirstFace"),
                    "policy-produced selection must not survive catalog order/face changes"
                );
            }
            Err(error) if matches!(error, crate::Error::PlatformDiscoveryUnavailable { .. }) => {
                eprintln!("skipping host policy invalidation test: {error}");
            }
            Err(error) => panic!("unexpected PlatformCatalog::open error: {error}"),
        }
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round10_audit_directory_refresh_and_build_invariants() {
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicBool, Ordering};

    // P1-2: Unshadowing a completely shadowed explicit `Directory` backup must verify on-disk file
    // identity and read current disk bytes regardless of `reuse_paths` (whether or not an
    // unrelated `SystemScanner` is mounted).
    for reuse_paths in [false, true] {
        let dir = TempDir::new();
        let root = dir.path().join("root");
        let empty_scan = dir.path().join("empty_scan");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&empty_scan).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        let same_bytes = font("R10IdenticalDup", 400, &[('A', 1)]);
        std::fs::write(&a_path, &same_bytes).unwrap();
        std::fs::write(&b_path, &same_bytes).unwrap();

        let build_cat = || {
            let builder =
                Catalog::builder().with_source(crate::FontSource::Directory(root.clone()));
            let builder = if reuse_paths {
                builder.with_system_scanner(crate::SystemScanner::from_roots([&empty_scan]))
            } else {
                builder
            };
            builder.build(&NoopCheckpoint).unwrap()
        };

        // Case 1: Overwrite backup `b.ttf` with a different font, delete `a.ttf`, refresh `a.ttf`.
        let cat0 = build_cat();
        std::fs::write(&b_path, font("R10ModifiedBackup", 400, &[('Z', 1)])).unwrap();
        std::fs::remove_file(&a_path).unwrap();
        let cat1 = cat0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert!(
            cat1.faces_by_family("R10IdenticalDup").next().is_none(),
            "old shadowed bytes must not resurrect (reuse_paths={reuse_paths})"
        );
        assert!(
            cat1.faces_by_family("R10ModifiedBackup").next().is_some(),
            "modified backup bytes must be published (reuse_paths={reuse_paths})"
        );

        // Case 2: Replace backup `b.ttf` with a directory, delete `a.ttf`, refresh `a.ttf`
        // -> must never resurrect old `R10IdenticalDup` bytes via stale `retained_blob`.
        std::fs::write(&a_path, &same_bytes).unwrap();
        std::fs::write(&b_path, &same_bytes).unwrap();
        let cat_dir0 = build_cat();
        std::fs::remove_file(&b_path).unwrap();
        std::fs::create_dir_all(&b_path).unwrap();
        std::fs::remove_file(&a_path).unwrap();
        let err = cat_dir0
            .refresh_path(&a_path, &NoopCheckpoint)
            .expect_err("directory-replaced backup must not resurrect old retained bytes");
        assert_eq!(err.kind(), ErrorKind::InvalidSource);
    }

    // P1-3: Replacing a regular font file `root/swap.ttf` with a same-named directory
    // `root/swap.ttf/child.ttf` and refreshing `child.ttf` must drop the obsolete parent file slot
    // and match a full rebuild's face and directory-entry counts across explicit, eager, and lazy.
    {
        let dir = TempDir::new();
        let root = dir.path().join("reverse_swap_root");
        std::fs::create_dir_all(&root).unwrap();
        let swap_path = root.join("swap.ttf");
        std::fs::write(&swap_path, font("R10OldSwapFile", 400, &[('A', 1)])).unwrap();

        let exp0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let eager0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();
        let lazy0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root]).with_lazy_hashing(true))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_file(&swap_path).unwrap();
        std::fs::create_dir_all(&swap_path).unwrap();
        let child_path = swap_path.join("child.ttf");
        std::fs::write(&child_path, font("R10ChildUnderSwapDir", 400, &[('B', 1)])).unwrap();

        let exp1 = exp0.refresh_path(&child_path, &NoopCheckpoint).unwrap();
        let exp_full = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert!(exp1.faces_by_family("R10OldSwapFile").next().is_none());
        assert!(
            exp1.faces_by_family("R10ChildUnderSwapDir")
                .next()
                .is_some()
        );
        assert_eq!(exp1.stats().initial_faces, 1);
        assert_eq!(
            exp1.stats().explicit_directory_entries,
            exp_full.stats().explicit_directory_entries
        );
        assert_eq!(exp1.stats().explicit_directory_entries, 2);

        for (label, sc0, lazy) in [("eager", eager0, false), ("lazy", lazy0, true)] {
            let sc1 = sc0.refresh_path(&child_path, &NoopCheckpoint).unwrap();
            let sc_full = Catalog::builder()
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&root]).with_lazy_hashing(lazy),
                )
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(
                sc1.faces_by_family("R10OldSwapFile").next().is_none(),
                "obsolete parent file must vanish ({label})"
            );
            assert!(
                sc1.faces_by_family("R10ChildUnderSwapDir").next().is_some(),
                "new child under swapped dir must publish ({label})"
            );
            assert_eq!(sc1.stats().scanned_faces, 1, "{label}");
            assert_eq!(
                sc1.stats().system_directory_entries,
                sc_full.stats().system_directory_entries,
                "{label}"
            );
            assert_eq!(sc1.stats().system_directory_entries, 2, "{label}");
        }
    }

    // P1-4: Retargeting a symlinked root during a `DirectoryWalk` checkpoint after canonical root
    // resolution must not traverse the new target C while tagging entries under canonical root B.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let dir_c = dir.path().join("dir_c");
        let link_r = dir.path().join("link_r");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        std::fs::write(dir_a.join("a.ttf"), font("R10RootA", 400, &[('A', 1)])).unwrap();
        std::fs::write(dir_b.join("b.ttf"), font("R10RootB", 400, &[('B', 1)])).unwrap();
        std::fs::write(dir_c.join("c.ttf"), font("R10RootC", 400, &[('C', 1)])).unwrap();

        if create_dir_symlink(&dir_a, &link_r) {
            let scan0 = Catalog::builder()
                .with_system_scanner(crate::SystemScanner::from_roots([&link_r]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(scan0.faces_by_family("R10RootA").next().is_some());

            // Retarget `link_r` A -> B before refresh, then retarget B -> C on the very first
            // `Stage::Discovery` checkpoint when Pass 2 starts walking the redirected scan root.
            remove_dir_symlink(&link_r);
            assert!(create_dir_symlink(&dir_b, &link_r));
            let retargeted = AtomicBool::new(false);
            let race_cp = CheckpointFn::new(|stage| {
                if stage == Stage::Discovery && !retargeted.swap(true, Ordering::SeqCst) {
                    remove_dir_symlink(&link_r);
                    assert!(create_dir_symlink(&dir_c, &link_r));
                }
                Ok(())
            });
            let scan1 = scan0
                .refresh_path(&dir.path().join("trigger.ttf"), &race_cp)
                .unwrap();
            assert!(retargeted.load(Ordering::SeqCst));
            assert!(
                scan1.faces_by_family("R10RootB").next().is_some(),
                "walk must stay anchored to recorded canonical root B"
            );
            assert!(
                scan1.faces_by_family("R10RootC").next().is_none(),
                "retargeting symlink during walk must not mix root C under root B"
            );
            // Restoring link_r -> B and removing B/b.ttf must cleanly remove B/b.ttf (proving
            // relative keys were not corrupted to absolute paths).
            remove_dir_symlink(&link_r);
            assert!(create_dir_symlink(&dir_b, &link_r));
            let b_file = dir_b.join("b.ttf");
            std::fs::remove_file(&b_file).unwrap();
            let scan2 = scan1.refresh_path(&b_file, &NoopCheckpoint).unwrap();
            assert_eq!(scan2.stats().scanned_faces, 0);
            assert_eq!(scan2.stats().system_directory_entries, 0);
        }
    }

    // P2-1: Initial `CatalogBuilder::build` must reuse explicit file bytes during `SystemScanner`
    // indexing so an on-disk rewrite at `Stage::Discovery` cannot produce a dual-version snapshot.
    {
        let dir = TempDir::new();
        let x_path = dir.path().join("x.ttf");
        std::fs::write(&x_path, font("R10BuildExplicitA", 400, &[('A', 1)])).unwrap();
        let mutated = AtomicBool::new(false);
        let mutate_on_discovery = CheckpointFn::new(|stage| {
            if stage == Stage::Discovery && !mutated.swap(true, Ordering::SeqCst) {
                std::fs::write(&x_path, font("R10BuildMutatedB", 700, &[('B', 1)])).unwrap();
            }
            Ok(())
        });
        let cat = Catalog::builder()
            .with_source(crate::FontSource::File(x_path.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]))
            .build(&mutate_on_discovery)
            .unwrap();
        assert!(mutated.load(Ordering::SeqCst));
        assert!(cat.faces_by_family("R10BuildExplicitA").next().is_some());
        assert!(
            cat.faces_by_family("R10BuildMutatedB").next().is_none(),
            "SystemScanner::index must reuse Loader's explicit bytes instead of re-opening disk"
        );
        assert_eq!(cat.stats().scanned_faces, 0);
    }

    // P2-2: Deleting an entire subdirectory containing independent published fonts (or an
    // oversized scanned file) and refreshing only `sub/a.ttf` must evict the vanished subtree and
    // reclaim its directory entry budget before walking a reappeared second root.
    {
        let dir = TempDir::new();
        let r1 = dir.path().join("r1");
        let r2 = dir.path().join("r2");
        let sub = r1.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&r2).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        std::fs::write(&a_path, font("R10SubIndepA", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("R10SubIndepB", 700, &[('B', 1)])).unwrap();

        let limits = FontLimits {
            max_directory_entries: 3,
            ..FontLimits::default()
        };
        let exp0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::Directory(r1.clone()))
            .with_source(crate::FontSource::Directory(r2.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::remove_dir_all(&r2).unwrap();
        let exp_missing = exp0
            .refresh_path(&r2.join("gone.ttf"), &NoopCheckpoint)
            .unwrap();
        std::fs::remove_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&r2).unwrap();
        std::fs::write(r2.join("c.ttf"), font("R10ReappearC", 400, &[('C', 1)])).unwrap();
        std::fs::write(r2.join("d.ttf"), font("R10ReappearD", 400, &[('D', 1)])).unwrap();
        let exp1 = exp_missing
            .refresh_path(&a_path, &NoopCheckpoint)
            .expect("vanished subtree with independent fonts must reclaim dir budget before r2");
        assert!(exp1.faces_by_family("R10SubIndepA").next().is_none());
        assert!(exp1.faces_by_family("R10SubIndepB").next().is_none());
        assert!(exp1.faces_by_family("R10ReappearC").next().is_some());
        assert!(exp1.faces_by_family("R10ReappearD").next().is_some());
        assert_eq!(exp1.stats().explicit_directory_entries, 2);

        // Scanner variant with valid `a.ttf` + oversized `b.ttf` under `max_directory_entries = 3`.
        let small_bytes = font("R10ScanSmall", 400, &[('A', 1)]);
        let oversized_len = small_bytes.len() + 256;
        let scan_limits = FontLimits {
            max_directory_entries: 3,
            max_single_source_bytes: small_bytes.len() + 32,
            ..FontLimits::default()
        };
        for lazy in [false, true] {
            let sdir = TempDir::new();
            let sr1 = sdir.path().join("sr1");
            let sr2 = sdir.path().join("sr2");
            let ssub = sr1.join("sub");
            std::fs::create_dir_all(&ssub).unwrap();
            std::fs::create_dir_all(&sr2).unwrap();
            let sa = ssub.join("a.ttf");
            let sb = ssub.join("b.ttf");
            std::fs::write(&sa, &small_bytes).unwrap();
            std::fs::write(&sb, vec![0u8; oversized_len]).unwrap();

            let sc0 = Catalog::builder()
                .with_limits(scan_limits.clone())
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&sr1, &sr2]).with_lazy_hashing(lazy),
                )
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(sc0.stats().skipped_oversized_files, 1);
            assert_eq!(sc0.stats().system_directory_entries, 3);

            std::fs::remove_dir_all(&sr2).unwrap();
            let sc_missing = sc0
                .refresh_path(&sr2.join("gone.ttf"), &NoopCheckpoint)
                .unwrap();
            std::fs::remove_dir_all(&ssub).unwrap();
            std::fs::create_dir_all(&sr2).unwrap();
            std::fs::write(sr2.join("c.ttf"), font("R10ScanC", 400, &[('C', 1)])).unwrap();
            std::fs::write(sr2.join("d.ttf"), font("R10ScanD", 400, &[('D', 1)])).unwrap();

            let sc1 = sc_missing
                .refresh_path(&sa, &NoopCheckpoint)
                .expect("vanished subtree with oversized file must reclaim budget before sr2");
            assert!(sc1.faces_by_family("R10ScanSmall").next().is_none());
            assert!(sc1.faces_by_family("R10ScanC").next().is_some());
            assert!(sc1.faces_by_family("R10ScanD").next().is_some());
            assert_eq!(sc1.stats().skipped_oversized_files, 0);
            assert_eq!(sc1.stats().system_directory_entries, 2);
        }
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round11_audit_alias_retarget_symlink_subtree_build_toctou_and_budgets() {
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    // P1-1: When `File(L/x.ttf)` (`L -> A`) is mounted alongside a `SystemScanner` on `A`,
    // retargeting `L -> B` and replacing `A/x.ttf` with a new family then calling
    // `refresh_path(A/x.ttf)` must NOT let `File(L/x.ttf)`'s old snapshot overwrite `files[A/x.ttf]`
    // and hide `A/x.ttf`'s updated font (both eager and lazy, direct refresh and redirected root).
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let dir_c = dir.path().join("dir_c");
        let link_l = dir.path().join("link_l");
        let scan_link = dir.path().join("scan_link");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        std::fs::write(dir_b.join("x.ttf"), font("R11DirBFont", 400, &[('B', 1)])).unwrap();
        std::fs::write(dir_c.join("c.ttf"), font("R11DirCFont", 400, &[('C', 1)])).unwrap();

        if create_dir_symlink(&dir_a, &link_l) {
            for lazy in [false, true] {
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                let ax = dir_a.join("x.ttf");
                std::fs::write(&ax, font("R11OrigAFont", 400, &[('A', 1)])).unwrap();

                let cat0 = Catalog::builder()
                    .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                    .with_system_scanner(
                        crate::SystemScanner::from_roots([&dir_a]).with_lazy_hashing(lazy),
                    )
                    .build(&NoopCheckpoint)
                    .unwrap();
                assert!(cat0.faces_by_family("R11OrigAFont").next().is_some());

                // Retarget `link_l` A -> B and overwrite `A/x.ttf` with a brand-new family.
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_b, &link_l));
                std::fs::write(&ax, font("R11UpdatedAFont", 700, &[('U', 1)])).unwrap();

                let cat1 = cat0.refresh_path(&ax, &NoopCheckpoint).unwrap();
                assert!(
                    cat1.faces_by_family("R11UpdatedAFont").next().is_some(),
                    "refresh_path(A/x.ttf) must discover new A/x.ttf after L retargeted away (lazy={lazy})"
                );
                // Untouched `File(L/x.ttf)` retains its immutable snapshot until refreshed directly.
                assert!(cat1.faces_by_family("R11OrigAFont").next().is_some());

                // Also verify a scan root redirecting into `A` discovers `R11UpdatedAFont`.
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                std::fs::write(&ax, font("R11OrigAFont", 400, &[('A', 1)])).unwrap();
                if scan_link.symlink_metadata().is_ok() {
                    remove_dir_symlink(&scan_link);
                }
                assert!(create_dir_symlink(&dir_c, &scan_link));
                let cat_redir0 = Catalog::builder()
                    .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                    .with_system_scanner(
                        crate::SystemScanner::from_roots([&scan_link]).with_lazy_hashing(lazy),
                    )
                    .build(&NoopCheckpoint)
                    .unwrap();
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_b, &link_l));
                std::fs::write(&ax, font("R11RedirUpdatedA", 700, &[('R', 1)])).unwrap();
                remove_dir_symlink(&scan_link);
                assert!(create_dir_symlink(&dir_a, &scan_link));
                let cat_redir1 = cat_redir0
                    .refresh_path(&dir.path().join("unrelated.ttf"), &NoopCheckpoint)
                    .unwrap();
                assert!(
                    cat_redir1
                        .faces_by_family("R11RedirUpdatedA")
                        .next()
                        .is_some(),
                    "redirected scan root into A must read updated A/x.ttf (lazy={lazy})"
                );
            }
        }
    }

    // P1-2: Replacing `root/sub` (containing `a.ttf` and `b.ttf`) with a symlink `root/sub -> ext`
    // where `ext/a.ttf` STILL exists (`file_exists == true`) and calling `refresh_path(root/sub/a.ttf)`
    // must revoke the ENTIRE old `sub` subtree (dropping BOTH `a.ttf` and `b.ttf`) while keeping an
    // independent root indexing `ext/a.ttf` completely intact.
    {
        let dir = TempDir::new();
        let root = dir.path().join("root");
        let ext = dir.path().join("ext");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        let a_path = sub.join("a.ttf");
        let b_path = sub.join("b.ttf");
        std::fs::write(&a_path, font("R11SubOldA", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("R11SubOldB", 700, &[('B', 1)])).unwrap();
        std::fs::write(ext.join("a.ttf"), font("R11ExtRealA", 400, &[('E', 1)])).unwrap();

        let exp0 = Catalog::builder()
            .with_source(crate::FontSource::Directory(root.clone()))
            .with_source(crate::FontSource::Directory(ext.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan0 = Catalog::builder()
            .with_system_scanner(crate::SystemScanner::from_roots([&root, &ext]))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_dir_all(&sub).unwrap();
        if create_dir_symlink(&ext, &sub) {
            let exp1 = exp0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
            let exp_full = Catalog::builder()
                .with_source(crate::FontSource::Directory(root.clone()))
                .with_source(crate::FontSource::Directory(ext.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(exp1.faces_by_family("R11SubOldA").next().is_none());
            assert!(
                exp1.faces_by_family("R11SubOldB").next().is_none(),
                "sibling b.ttf under symlink-replaced subdir must also be revoked"
            );
            assert!(
                exp1.faces_by_family("R11ExtRealA").next().is_some(),
                "independent root ext/a.ttf must remain untouched"
            );
            assert_eq!(
                exp1.stats().explicit_directory_entries,
                exp_full.stats().explicit_directory_entries
            );

            let scan1 = scan0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
            let scan_full = Catalog::builder()
                .with_system_scanner(crate::SystemScanner::from_roots([&root, &ext]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(scan1.faces_by_family("R11SubOldA").next().is_none());
            assert!(scan1.faces_by_family("R11SubOldB").next().is_none());
            assert!(scan1.faces_by_family("R11ExtRealA").next().is_some());
            assert_eq!(
                scan1.stats().system_directory_entries,
                scan_full.stats().system_directory_entries
            );
        }
    }

    // P1-3: Retargeting parent symlink `L` (`A -> B`) during `Stage::Admission` inside
    // `Loader::file_slot` (between `open_font_file` and post-read canonical check) must return
    // `ErrorKind::SourceChanged` instead of binding A's bytes to `B/x.ttf`.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::write(dir_a.join("x.ttf"), font("R11ToctouA", 400, &[('A', 1)])).unwrap();
        std::fs::write(dir_b.join("x.ttf"), font("R11ToctouB", 700, &[('B', 1)])).unwrap();

        if create_dir_symlink(&dir_a, &link_l) {
            let checks = AtomicUsize::new(0);
            let switched = AtomicBool::new(false);
            let race_cp = CheckpointFn::new(|stage| {
                if stage == Stage::Admission {
                    let n = checks.fetch_add(1, Ordering::SeqCst);
                    // Retarget right inside `read_bounded_file` after `open_font_file` opened A/x.ttf.
                    if n == 4 && !switched.swap(true, Ordering::SeqCst) {
                        remove_dir_symlink(&link_l);
                        assert!(create_dir_symlink(&dir_b, &link_l));
                    }
                }
                Ok(())
            });
            let err = Catalog::builder()
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .with_system_scanner(crate::SystemScanner::from_roots([&dir_b]))
                .build(&race_cp)
                .expect_err("retargeting parent symlink mid-read must fail with SourceChanged");
            assert!(switched.load(Ordering::SeqCst));
            assert_eq!(err.kind(), ErrorKind::SourceChanged);
        }
    }

    // P2-3: Overlapping scan roots (`[root, root]`) during initial build AND during `refresh_path`
    // `needs_reprobe` must never publish two versions of the same canonical path.
    {
        let dir = TempDir::new();
        let root = dir.path().join("overlap_scan");
        std::fs::create_dir_all(&root).unwrap();
        let x_path = root.join("x.ttf");

        for lazy in [false, true] {
            std::fs::write(&x_path, font("R11OverlapBuildV1", 400, &[('A', 1)])).unwrap();
            let single_root_checks = AtomicUsize::new(0);
            let count_cp = CheckpointFn::new(|stage| {
                if stage == Stage::Discovery {
                    single_root_checks.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            });
            let _ = Catalog::builder()
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&root]).with_lazy_hashing(lazy),
                )
                .build(&count_cp)
                .unwrap();
            let root1_start = single_root_checks.load(Ordering::SeqCst);
            assert!(root1_start > 0);

            let discovery_hits = AtomicUsize::new(0);
            let mutated = AtomicBool::new(false);
            let mutate_between_roots = CheckpointFn::new(|stage| {
                if stage == Stage::Discovery {
                    // Mutate `x.ttf` right as root 1 starts, after root 0 already probed V1.
                    let n = discovery_hits.fetch_add(1, Ordering::SeqCst);
                    if n == root1_start && !mutated.swap(true, Ordering::SeqCst) {
                        std::fs::write(&x_path, font("R11OverlapBuildV2", 700, &[('B', 1)]))
                            .unwrap();
                    }
                }
                Ok(())
            });
            let cat = Catalog::builder()
                .with_system_scanner(
                    crate::SystemScanner::from_roots([&root, &root]).with_lazy_hashing(lazy),
                )
                .build(&mutate_between_roots)
                .unwrap();
            assert!(mutated.load(Ordering::SeqCst));
            assert!(cat.faces_by_family("R11OverlapBuildV1").next().is_some());
            assert!(
                cat.faces_by_family("R11OverlapBuildV2").next().is_none(),
                "overlapping scan roots must reuse first canonical probe during initial build (lazy={lazy})"
            );
            assert_eq!(cat.stats().scanned_faces, 1);
            assert_eq!(cat.stats().system_files, 2);
        }

        // `refresh_path` `needs_reprobe` with `[File(exp.ttf)]` shadowing `[root, root]` where
        // `exp.ttf` is deleted, `x.ttf` has changed to V2 (so both entries have `needs_reprobe`),
        // and `x.ttf` mutates to V3 right between entry 0 and entry 1.
        let exp_path = dir.path().join("exp.ttf");
        let v1 = font("R11ReprobeV1", 400, &[('A', 1)]);
        std::fs::write(&exp_path, &v1).unwrap();
        std::fs::write(&x_path, &v1).unwrap();
        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::File(exp_path.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots([&root, &root]))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat0.stats().initial_faces, 1);
        assert_eq!(cat0.stats().scanned_faces, 0);

        std::fs::remove_file(&exp_path).unwrap();
        std::fs::write(&x_path, font("R11ReprobeV2", 500, &[('B', 1)])).unwrap();
        let saw_discovery = AtomicBool::new(false);
        let mutated_reprobe = AtomicBool::new(false);
        let reprobe_cp = CheckpointFn::new(|stage| {
            if stage == Stage::Discovery {
                saw_discovery.store(true, Ordering::SeqCst);
            } else if stage == Stage::Admission
                && saw_discovery.load(Ordering::SeqCst)
                && !mutated_reprobe.swap(true, Ordering::SeqCst)
            {
                // Right after entry 0's `scan_single_file_entry` (`Stage::Discovery`), at the
                // `Stage::Admission` check at the top of entry 1's loop iteration, mutate to V3.
                std::fs::write(&x_path, font("R11ReprobeV3", 700, &[('Z', 1)])).unwrap();
            }
            Ok(())
        });
        let cat1 = cat0.refresh_path(&exp_path, &reprobe_cp).unwrap();
        assert!(mutated_reprobe.load(Ordering::SeqCst));
        assert!(cat1.faces_by_family("R11ReprobeV2").next().is_some());
        assert!(
            cat1.faces_by_family("R11ReprobeV3").next().is_none(),
            "needs_reprobe across overlapping scan roots must reuse first canonical probe"
        );
        assert_eq!(
            cat1.stats().scanned_faces,
            1,
            "needs_reprobe across overlapping scan roots must publish only one version"
        );
    }

    // P2-4: Replacing a directory that contains ONLY non-font files (`swap.ttf/README`) with a
    // regular font file `swap.ttf` while another root reappears under `max_directory_entries = 2`
    // must reclaim the non-font children in Pass 1 regardless of root registration order.
    for reversed_order in [false, true] {
        let dir = TempDir::new();
        let r1 = dir.path().join("r1");
        let r2 = dir.path().join("r2");
        let swap_dir = r2.join("swap.ttf");
        std::fs::create_dir_all(&r1).unwrap();
        std::fs::create_dir_all(&swap_dir).unwrap();
        std::fs::write(swap_dir.join("README"), b"non-font").unwrap();

        let limits = FontLimits {
            max_directory_entries: 2,
            ..FontLimits::default()
        };
        let (first, second) = if reversed_order {
            (r2.clone(), r1.clone())
        } else {
            (r1.clone(), r2.clone())
        };
        let exp0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::Directory(first.clone()))
            .with_source(crate::FontSource::Directory(second.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([&first, &second]))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_dir_all(&r1).unwrap();
        let exp_mid = exp0
            .refresh_path(&r1.join("gone.ttf"), &NoopCheckpoint)
            .unwrap();
        let scan_mid = scan0
            .refresh_path(&r1.join("gone.ttf"), &NoopCheckpoint)
            .unwrap();

        // Now recreate `r1` with 1 font AND replace `r2/swap.ttf/` with regular font file `r2/swap.ttf`.
        std::fs::create_dir_all(&r1).unwrap();
        std::fs::write(r1.join("one.ttf"), font("R11ReappearOne", 400, &[('A', 1)])).unwrap();
        std::fs::remove_dir_all(&swap_dir).unwrap();
        std::fs::write(&swap_dir, font("R11SwappedFile", 700, &[('B', 1)])).unwrap();

        let exp1 = exp_mid
            .refresh_path(&swap_dir, &NoopCheckpoint)
            .expect("explicit non-font dir replacement must reclaim budget in Pass 1");
        assert_eq!(exp1.stats().explicit_directory_entries, 2);
        assert!(exp1.faces_by_family("R11ReappearOne").next().is_some());
        assert!(exp1.faces_by_family("R11SwappedFile").next().is_some());

        let scan1 = scan_mid
            .refresh_path(&swap_dir, &NoopCheckpoint)
            .expect("scanned non-font dir replacement must reclaim budget in Pass 1");
        assert_eq!(scan1.stats().system_directory_entries, 2);
        assert!(scan1.faces_by_family("R11ReappearOne").next().is_some());
        assert!(scan1.faces_by_family("R11SwappedFile").next().is_some());
    }

    // P2-5: Replacing a non-font regular file (`sub` at root or `parent/sub` nested) with a real
    // directory containing `child.ttf` must transfer the single entry slot without double-charging.
    for nested in [false, true] {
        let dir = TempDir::new();
        let root = dir.path().join("nonfont_swap");
        let parent = if nested {
            root.join("parent")
        } else {
            root.clone()
        };
        std::fs::create_dir_all(&parent).unwrap();
        let sub_path = parent.join("sub");
        std::fs::write(&sub_path, b"plain non-font file").unwrap();

        let exact_limit = if nested { 3 } else { 2 };
        let limits = FontLimits {
            max_directory_entries: exact_limit,
            ..FontLimits::default()
        };
        let exp0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_file(&sub_path).unwrap();
        std::fs::create_dir_all(&sub_path).unwrap();
        let child = sub_path.join("child.ttf");
        std::fs::write(&child, font("R11NonFontToDir", 400, &[('C', 1)])).unwrap();

        let exp1 = exp0
            .refresh_path(&child, &NoopCheckpoint)
            .expect("non-font file replaced by dir must not double-count (explicit)");
        assert_eq!(exp1.stats().explicit_directory_entries, exact_limit);
        assert!(exp1.faces_by_family("R11NonFontToDir").next().is_some());

        let scan1 = scan0
            .refresh_path(&child, &NoopCheckpoint)
            .expect("non-font file replaced by dir must not double-count (scan)");
        assert_eq!(scan1.stats().system_directory_entries, exact_limit);
        assert!(scan1.faces_by_family("R11NonFontToDir").next().is_some());
    }
}

#[cfg(all(target_vendor = "apple", feature = "platform-query"))]
#[test]
fn macos_refresh_platform_evicts_reappeared_post_script_and_family_misses() {
    let platform = crate::PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let catalog = Catalog::builder()
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Find a genuinely installed PostScript name on this macOS host (e.g. Helvetica).
    let baseline_face = registry
        .resolve(&FontQuery::new(["Helvetica"]), &NoopCheckpoint)
        .unwrap()
        .expect("macOS provides Helvetica");
    let ps_name = baseline_face
        .face
        .metadata()
        .post_script_name
        .clone()
        .expect("Helvetica has a PostScript name");

    // Simulate a negative miss recorded while the font was temporarily unregistered, after which
    // the exact same file was re-registered (leaving `inventory_stamp` identical to open time).
    let ps_key = super::SelectionKey::PostScript(ps_name.clone().into_boxed_str());
    registry
        .with_state(|state| {
            let own_bytes = ps_key.post_script_charge();
            let tick = state.next_tick();
            state.misses.insert(
                ps_key.clone(),
                super::MissRecord {
                    own_bytes,
                    last_used: tick,
                    recheck_native_absence: true,
                },
            );
            state.stats.cached_misses = state.misses.len();
            state.stats.cached_miss_bytes = state.stats.cached_miss_bytes.saturating_add(own_bytes);
            Ok(())
        })
        .unwrap();
    assert!(
        registry
            .resolve_post_script_name(&ps_name, &NoopCheckpoint)
            .unwrap()
            .is_none(),
        "stale miss should initially shadow the PostScript query"
    );

    let gen_before = registry.generation();
    let changed = registry.refresh_platform(&NoopCheckpoint).unwrap();
    assert!(
        changed,
        "refresh_platform must detect that a previously missed PostScript font is now available"
    );
    assert!(registry.generation() > gen_before);
    assert_eq!(registry.stats().cached_misses, 0);
    let resolved = registry
        .resolve_post_script_name(&ps_name, &NoopCheckpoint)
        .unwrap()
        .expect("reappeared PostScript font must resolve immediately after refresh_platform");
    assert_eq!(
        resolved.face.metadata().post_script_name.as_deref(),
        Some(ps_name.as_str())
    );

    // Round 12 P2-1: An installed family (`Helvetica`) whose cluster fallback misses due to an
    // uncoverable codepoint (`U+10FFFF`) must NOT be misclassified as a reappeared missing font
    // on `refresh_platform`.
    let fallback_font = FontQuery::new(["Helvetica"]);
    let fallback_query = crate::ClusterQuery {
        text: "\u{10FFFF}",
        font: Some(&fallback_font),
        ..crate::ClusterQuery::new("\u{10FFFF}")
    };
    assert!(
        registry
            .resolve_fallback(&fallback_query, &NoopCheckpoint)
            .unwrap()
            .is_none(),
        "uncoverable noncharacter cluster should return None and record a fallback miss"
    );
    let misses_before = registry.stats().cached_misses;
    assert!(misses_before >= 1);
    let gen_after_fallback = registry.generation();
    assert!(
        !registry.refresh_platform(&NoopCheckpoint).unwrap(),
        "installed family missing a glyph must not cause false refresh_platform reloads"
    );
    assert_eq!(registry.generation(), gen_after_fallback);
    assert_eq!(registry.stats().cached_misses, misses_before);
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round12_audit_retarget_aba_nested_symlink_dir_budget_reuse_paths_and_scan_bytes() {
    use crate::test_font::TempDir;

    // P1-1: Parent directory symlink `L` moved `A -> B -> A` across two refreshes must NEVER
    // re-attach `File(L/x.ttf)`'s old V1 bytes under `files[A/x.ttf]` and cause `SourceChanged`
    // when a new `FontRegistry` resolves and admits scanned V2.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::write(dir_b.join("x.ttf"), font("R12DirB", 400, &[('B', 1)])).unwrap();

        if create_dir_symlink(&dir_a, &link_l) {
            for lazy in [false, true] {
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                let ax = dir_a.join("x.ttf");
                std::fs::write(&ax, font("R12AbaV1", 400, &[('A', 1)])).unwrap();

                let cat0 = Catalog::builder()
                    .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                    .with_system_scanner(
                        crate::SystemScanner::from_roots([&dir_a]).with_lazy_hashing(lazy),
                    )
                    .build(&NoopCheckpoint)
                    .unwrap();

                // Retarget `L: A -> B`, overwrite `A/x.ttf` with V2, refresh `A/x.ttf`.
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_b, &link_l));
                let v2_bytes = font("R12AbaV2", 700, &[('U', 1)]);
                std::fs::write(&ax, &v2_bytes).unwrap();
                let cat1 = cat0.refresh_path(&ax, &NoopCheckpoint).unwrap();

                // Retarget `L: B -> A` back to `A`, refresh an unrelated path.
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                let cat2 = cat1
                    .refresh_path(&dir.path().join("unrelated.ttf"), &NoopCheckpoint)
                    .unwrap();

                // Actually admit V2 through a fresh FontRegistry — must succeed with V2 bytes!
                let reg = FontRegistry::new(cat2);
                let hit = reg
                    .resolve(&FontQuery::new(["R12AbaV2"]), &NoopCheckpoint)
                    .expect("A -> B -> A must not poison files[A/x.ttf] with stale V1")
                    .expect("scanned V2 must resolve");
                assert_eq!(hit.face.metadata().family(), Some("R12AbaV2"));
                assert_eq!(hit.face.bytes(), v2_bytes.as_slice());
            }
        }
    }

    // P1-2: Nested overlapping roots (`[root, root/real]` and `[root/real, root]`) with interior
    // symlink `root/link -> root/real`: refreshing `root/link/x.ttf` after replacing `root/real/x.ttf`
    // V1 -> V2 must publish ONLY V2 (never both V1 and V2) across both SystemScanner (eager/lazy)
    // and explicit Directory registrations, while `[root]` alone still ignores interior symlink refreshes.
    {
        let dir = TempDir::new();
        let root = dir.path().join("nested_root");
        let real = root.join("real");
        let link = root.join("link");
        std::fs::create_dir_all(&real).unwrap();
        let real_x = real.join("x.ttf");
        let link_x = link.join("x.ttf");

        if create_dir_symlink(&real, &link) {
            for reversed in [false, true] {
                let (first, second) = if reversed {
                    (real.clone(), root.clone())
                } else {
                    (root.clone(), real.clone())
                };
                for lazy in [false, true] {
                    std::fs::write(&real_x, font("R12NestedV1", 400, &[('A', 1)])).unwrap();
                    let cat0 = Catalog::builder()
                        .with_system_scanner(
                            crate::SystemScanner::from_roots([&first, &second])
                                .with_lazy_hashing(lazy),
                        )
                        .build(&NoopCheckpoint)
                        .unwrap();
                    assert_eq!(cat0.face_count(), 1);

                    let v2 = font("R12NestedV2", 700, &[('B', 1)]);
                    std::fs::write(&real_x, &v2).unwrap();
                    let cat1 = cat0.refresh_path(&link_x, &NoopCheckpoint).unwrap();
                    assert_eq!(
                        cat1.face_count(),
                        1,
                        "nested scan roots must never publish both V1 and V2 (reversed={reversed}, lazy={lazy})"
                    );
                    assert!(cat1.faces_by_family("R12NestedV1").next().is_none());
                    assert!(cat1.faces_by_family("R12NestedV2").next().is_some());
                    let reg = FontRegistry::new(cat1);
                    let hit = reg
                        .resolve(&FontQuery::new(["R12NestedV2"]), &NoopCheckpoint)
                        .unwrap()
                        .unwrap();
                    assert_eq!(hit.face.bytes(), v2.as_slice());
                }

                // Explicit Directory roots `[first, second]`:
                std::fs::write(&real_x, font("R12NestedDirV1", 400, &[('A', 1)])).unwrap();
                let exp0 = Catalog::builder()
                    .with_source(crate::FontSource::Directory(first.clone()))
                    .with_source(crate::FontSource::Directory(second.clone()))
                    .build(&NoopCheckpoint)
                    .unwrap();
                assert_eq!(exp0.face_count(), 1);
                let v2 = font("R12NestedDirV2", 700, &[('B', 1)]);
                std::fs::write(&real_x, &v2).unwrap();
                let exp1 = exp0.refresh_path(&link_x, &NoopCheckpoint).unwrap();
                assert_eq!(
                    exp1.face_count(),
                    1,
                    "nested explicit dirs must never publish both V1 and V2 (reversed={reversed})"
                );
                assert!(exp1.faces_by_family("R12NestedDirV1").next().is_none());
                assert!(exp1.faces_by_family("R12NestedDirV2").next().is_some());
            }

            // Single root `[root]` alone must NOT treat interior symlink `root/link/x.ttf` as a
            // refresh target for untouched `root/real/x.ttf` nor add new entries through `link`.
            std::fs::write(&real_x, font("R12SoloV1", 400, &[('A', 1)])).unwrap();
            let solo0 = Catalog::builder()
                .with_system_scanner(crate::SystemScanner::from_roots([&root]))
                .build(&NoopCheckpoint)
                .unwrap();
            std::fs::write(&real_x, font("R12SoloV2", 700, &[('B', 1)])).unwrap();
            let solo1 = solo0.refresh_path(&link_x, &NoopCheckpoint).unwrap();
            assert!(solo1.faces_by_family("R12SoloV1").next().is_some());
            assert!(solo1.faces_by_family("R12SoloV2").next().is_none());
        }
    }

    // P2-2: Replacing a non-font file (`sub` at root or `parent/sub` nested) with an empty
    // directory `sub/` and calling `refresh_path(sub/deleted.ttf)` BEFORE adding `x.ttf` must
    // transfer `sub/` into `known_dirs` so directory entry budgets are never undercounted.
    for nested in [false, true] {
        let dir = TempDir::new();
        let root = dir.path().join("empty_dir_swap");
        let parent = if nested {
            root.join("parent")
        } else {
            root.clone()
        };
        std::fs::create_dir_all(&parent).unwrap();
        let sub = parent.join("sub");
        std::fs::write(&sub, b"plain non-font file").unwrap();

        let exact_limit = if nested { 2 } else { 1 };
        let limits = FontLimits {
            max_directory_entries: exact_limit,
            ..FontLimits::default()
        };
        let exp0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([&root]))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_file(&sub).unwrap();
        std::fs::create_dir_all(&sub).unwrap();

        let deleted_child = sub.join("deleted.ttf");
        let exp1 = exp0.refresh_path(&deleted_child, &NoopCheckpoint).unwrap();
        assert_eq!(exp1.stats().explicit_directory_entries, exact_limit);
        let scan1 = scan0.refresh_path(&deleted_child, &NoopCheckpoint).unwrap();
        assert_eq!(scan1.stats().system_directory_entries, exact_limit);

        let x_path = root.join("x.ttf");
        std::fs::write(&x_path, font("R12OverBudget", 400, &[('X', 1)])).unwrap();
        let exp_err = exp1.refresh_path(&x_path, &NoopCheckpoint).expect_err(
            "adding x.ttf alongside empty sub/ must exceed max_directory_entries (explicit)",
        );
        assert_eq!(exp_err.kind(), ErrorKind::LimitExceeded);
        let scan_err = scan1.refresh_path(&x_path, &NoopCheckpoint).expect_err(
            "adding x.ttf alongside empty sub/ must exceed max_directory_entries (scan)",
        );
        assert_eq!(scan_err.kind(), ErrorKind::LimitExceeded);
    }

    // P2-3: With two explicit files A & B sharing the same descriptor (so B is completely
    // shadowed by A), corrupting B on disk and refreshing an unrelated file C must NOT read or
    // fail on B whether `reuse_paths` is false (no scanner) or true (empty scanner attached).
    for attach_scanner in [false, true] {
        let dir = TempDir::new();
        let empty_scan = dir.path().join("empty_scan");
        std::fs::create_dir_all(&empty_scan).unwrap();
        let a_path = dir.path().join("a.ttf");
        let b_path = dir.path().join("b.ttf");
        let c_path = dir.path().join("c.ttf");
        std::fs::write(&a_path, font("R12ShadowedFam", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("R12ShadowedFam", 400, &[('A', 1), ('B', 2)])).unwrap();
        std::fs::write(&c_path, font("R12UnrelatedC", 400, &[('C', 1)])).unwrap();

        #[cfg_attr(not(feature = "platform-query"), allow(unused_mut))]
        let mut builder = Catalog::builder()
            .with_source(crate::FontSource::File(a_path.clone()))
            .with_source(crate::FontSource::File(b_path.clone()))
            .with_source(crate::FontSource::File(c_path.clone()));
        if attach_scanner {
            builder = builder.with_system_scanner(crate::SystemScanner::from_roots([&empty_scan]));
        }
        let cat0 = builder.build(&NoopCheckpoint).unwrap();
        assert_eq!(cat0.stats().initial_faces, 2);

        // Corrupt still-shadowed B on disk and update unrelated C.
        std::fs::write(&b_path, b"corrupt-not-a-font").unwrap();
        std::fs::write(&c_path, font("R12UnrelatedC2", 700, &[('D', 1)])).unwrap();

        let cat1 = cat0
            .refresh_path(&c_path, &NoopCheckpoint)
            .expect("unrelated refresh must not re-read descriptor-shadowed B");
        assert!(cat1.faces_by_family("R12ShadowedFam").next().is_some());
        assert!(cat1.faces_by_family("R12UnrelatedC2").next().is_some());
    }

    // P2-4: Overlapping eager scan roots `[root, root]` must charge identical `system_scan_bytes`
    // (2N) on BOTH full `build` and incremental `refresh_path`, rejecting `max_system_scan_bytes = N`
    // and accepting `max_system_scan_bytes = 2N` consistently.
    {
        let dir = TempDir::new();
        let root = dir.path().join("eager_scan_bytes");
        std::fs::create_dir_all(&root).unwrap();
        let font_bytes = font("R12ScanBytes", 400, &[('S', 1)]);
        let n = font_bytes.len();
        let x_path = root.join("x.ttf");

        let limits_n = FontLimits {
            max_system_scan_bytes: n,
            ..FontLimits::default()
        };
        let limits_2n = FontLimits {
            max_system_scan_bytes: 2 * n,
            ..FontLimits::default()
        };

        let empty_n = Catalog::builder()
            .with_limits(limits_n.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([&root, &root]))
            .build(&NoopCheckpoint)
            .unwrap();
        let empty_2n = Catalog::builder()
            .with_limits(limits_2n.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([&root, &root]))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::write(&x_path, &font_bytes).unwrap();

        let build_err = Catalog::builder()
            .with_limits(limits_n)
            .with_system_scanner(crate::SystemScanner::from_roots([&root, &root]))
            .build(&NoopCheckpoint)
            .expect_err("build([root, root]) must reject max_system_scan_bytes = N");
        assert_eq!(build_err.kind(), ErrorKind::LimitExceeded);
        let refresh_err = empty_n
            .refresh_path(&x_path, &NoopCheckpoint)
            .expect_err("refresh_path([root, root]) must reject max_system_scan_bytes = N");
        assert_eq!(refresh_err.kind(), ErrorKind::LimitExceeded);

        let build_ok = Catalog::builder()
            .with_limits(limits_2n)
            .with_system_scanner(crate::SystemScanner::from_roots([&root, &root]))
            .build(&NoopCheckpoint)
            .expect("build([root, root]) must succeed at max_system_scan_bytes = 2N");
        let refresh_ok = empty_2n
            .refresh_path(&x_path, &NoopCheckpoint)
            .expect("refresh_path([root, root]) must succeed at max_system_scan_bytes = 2N");
        assert_eq!(build_ok.stats().system_scan_bytes, 2 * n);
        assert_eq!(refresh_ok.stats().system_scan_bytes, 2 * n);
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round13_audit_unshadow_overlap_symlink_budget_and_nonfont_redirect() {
    use crate::test_font::TempDir;

    // P1-1: Unshadowing `File(L/x.ttf)` after retargeting `L: A -> B` and replacing `B/x.ttf`
    // V1 -> V2 on `refresh_path(P)` must propagate `B/x.ttf` to overlapping `SystemScanner(B)`
    // AND earlier/later explicit `Directory(B)` so two versions of `B/x.ttf` never coexist.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        let p_path = dir.path().join("p.ttf");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let ax = dir_a.join("x.ttf");
        let bx = dir_b.join("x.ttf");

        if create_dir_symlink(&dir_a, &link_l) {
            for lazy in [false, true] {
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                std::fs::write(&p_path, font("R13ShadowShared", 400, &[('P', 1)])).unwrap();
                std::fs::write(&ax, font("R13ShadowShared", 400, &[('A', 1)])).unwrap();
                std::fs::write(&bx, font("R13DirBV1", 400, &[('B', 1)])).unwrap();

                let cat0 = Catalog::builder()
                    .with_source(crate::FontSource::File(p_path.clone()))
                    .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                    .with_system_scanner(
                        crate::SystemScanner::from_roots([&dir_b]).with_lazy_hashing(lazy),
                    )
                    .build(&NoopCheckpoint)
                    .unwrap();
                assert_eq!(cat0.face_count(), 2);

                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_b, &link_l));
                let v2 = font("R13DirBV2", 700, &[('V', 1)]);
                std::fs::write(&bx, &v2).unwrap();
                std::fs::remove_file(&p_path).unwrap();

                let cat1 = cat0.refresh_path(&p_path, &NoopCheckpoint).unwrap();
                assert_eq!(
                    cat1.face_count(),
                    1,
                    "unshadowing into B/x.ttf must refresh SystemScanner(B) too (lazy={lazy})"
                );
                assert!(cat1.faces_by_family("R13DirBV1").next().is_none());
                assert!(cat1.faces_by_family("R13DirBV2").next().is_some());
                let reg = FontRegistry::new(cat1);
                let hit = reg
                    .resolve(&FontQuery::new(["R13DirBV2"]), &NoopCheckpoint)
                    .unwrap()
                    .unwrap();
                assert_eq!(hit.face.bytes(), v2.as_slice());
            }

            // Explicit `Directory(B)` both BEFORE and AFTER `File(L/x.ttf)`:
            for dir_first in [false, true] {
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                std::fs::write(&p_path, font("R13ShadowShared", 400, &[('P', 1)])).unwrap();
                std::fs::write(&ax, font("R13ShadowShared", 400, &[('A', 1)])).unwrap();
                std::fs::write(&bx, font("R13ExpBV1", 400, &[('B', 1)])).unwrap();

                let builder = if dir_first {
                    Catalog::builder()
                        .with_source(crate::FontSource::Directory(dir_b.clone()))
                        .with_source(crate::FontSource::File(p_path.clone()))
                        .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                } else {
                    Catalog::builder()
                        .with_source(crate::FontSource::File(p_path.clone()))
                        .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                        .with_source(crate::FontSource::Directory(dir_b.clone()))
                };
                let exp0 = builder.build(&NoopCheckpoint).unwrap();
                assert_eq!(exp0.face_count(), 2);

                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_b, &link_l));
                let v2 = font("R13ExpBV2", 700, &[('V', 1)]);
                std::fs::write(&bx, &v2).unwrap();
                std::fs::remove_file(&p_path).unwrap();

                let exp1 = exp0.refresh_path(&p_path, &NoopCheckpoint).unwrap();
                assert_eq!(
                    exp1.face_count(),
                    1,
                    "unshadowing into B/x.ttf must refresh Directory(B) too (dir_first={dir_first})"
                );
                assert!(exp1.faces_by_family("R13ExpBV1").next().is_none());
                assert!(exp1.faces_by_family("R13ExpBV2").next().is_some());
            }
        }
    }

    // P2-1: Refreshing a child under a skipped directory symlink (`root/link/x.ttf`) must NOT
    // drop `link` from `other_entry_names`; deleting `link` and calling `refresh_path(root/link)`
    // must then reclaim its slot so adding a normal font fits under `max_directory_entries = 1`.
    {
        let dir = TempDir::new();
        let root = dir.path().join("sym_budget");
        let ext = dir.path().join("ext");
        let link = root.join("link");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&ext).unwrap();

        if create_dir_symlink(&ext, &link) {
            let limits = FontLimits {
                max_directory_entries: 1,
                ..FontLimits::default()
            };
            let exp0 = Catalog::builder()
                .with_limits(limits.clone())
                .with_source(crate::FontSource::Directory(root.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let scan0 = Catalog::builder()
                .with_limits(limits)
                .with_system_scanner(crate::SystemScanner::from_roots([&root]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(exp0.stats().explicit_directory_entries, 1);
            assert_eq!(scan0.stats().system_directory_entries, 1);

            let exp1 = exp0
                .refresh_path(&link.join("x.ttf"), &NoopCheckpoint)
                .unwrap();
            let scan1 = scan0
                .refresh_path(&link.join("x.ttf"), &NoopCheckpoint)
                .unwrap();
            assert_eq!(exp1.stats().explicit_directory_entries, 1);
            assert_eq!(scan1.stats().system_directory_entries, 1);

            remove_dir_symlink(&link);
            let exp2 = exp1.refresh_path(&link, &NoopCheckpoint).unwrap();
            let scan2 = scan1.refresh_path(&link, &NoopCheckpoint).unwrap();
            assert_eq!(exp2.stats().explicit_directory_entries, 0);
            assert_eq!(scan2.stats().system_directory_entries, 0);

            let real_font = root.join("real.ttf");
            std::fs::write(&real_font, font("R13Reclaimed", 400, &[('R', 1)])).unwrap();
            let exp3 = exp2
                .refresh_path(&real_font, &NoopCheckpoint)
                .expect("reclaimed symlink slot must allow adding real.ttf (explicit)");
            let scan3 = scan2
                .refresh_path(&real_font, &NoopCheckpoint)
                .expect("reclaimed symlink slot must allow adding real.ttf (scan)");
            assert_eq!(exp3.stats().explicit_directory_entries, 1);
            assert_eq!(scan3.stats().system_directory_entries, 1);
            assert!(exp3.faces_by_family("R13Reclaimed").next().is_some());
            assert!(scan3.faces_by_family("R13Reclaimed").next().is_some());
        }
    }

    // P2-2: Redirecting a `SystemScanner` root into directory `B` containing an explicit non-font
    // extension file (`B/custom.bin`) must NOT force-reread `B/custom.bin` because `DirectoryWalk`
    // skips non-font extensions.
    {
        let dir = TempDir::new();
        let dir_other = dir.path().join("other");
        let dir_b = dir.path().join("dir_b");
        let scan_link = dir.path().join("scan_link");
        std::fs::create_dir_all(&dir_other).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let custom_bin = dir_b.join("custom.bin");
        std::fs::write(&custom_bin, font("R13CustomBin", 400, &[('C', 1)])).unwrap();

        if create_dir_symlink(&dir_other, &scan_link) {
            let cat0 = Catalog::builder()
                .with_source(crate::FontSource::File(custom_bin.clone()))
                .with_system_scanner(crate::SystemScanner::from_roots([&scan_link]))
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(cat0.faces_by_family("R13CustomBin").next().is_some());

            // Corrupt `custom.bin` on disk, redirect scanner to `dir_b`, refresh unrelated path.
            std::fs::write(&custom_bin, b"corrupt-nonfont-bin").unwrap();
            remove_dir_symlink(&scan_link);
            assert!(create_dir_symlink(&dir_b, &scan_link));

            let cat1 = cat0
                .refresh_path(&dir.path().join("unrelated.ttf"), &NoopCheckpoint)
                .expect("redirecting scan root must not force-reread non-font explicit custom.bin");
            assert!(cat1.faces_by_family("R13CustomBin").next().is_some());
        }
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round14_audit_unshadow_face_budget_font_to_symlink_and_policy_ps_retention() {
    use crate::test_font::TempDir;

    // P2-1: With `max_faces = 2`, replacing `P` with `Q` while retargeting shadowed `L/x.ttf`
    // (`A -> B`) onto modified `B/x.ttf` (`V1 -> V2`) must restart replay BEFORE enforcing
    // `max_faces` on Q + stale V1 + V2, succeeding cleanly and matching full rebuild for both
    // `Directory(B)` orders.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        let p_path = dir.path().join("p.ttf");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let ax = dir_a.join("x.ttf");
        let bx = dir_b.join("x.ttf");

        if create_dir_symlink(&dir_a, &link_l) {
            let limits = FontLimits {
                max_faces: 2,
                ..FontLimits::default()
            };
            for dir_before_link in [true, false] {
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_a, &link_l));
                std::fs::write(&p_path, font("R14ShadowP", 400, &[('P', 1)])).unwrap();
                std::fs::write(&ax, font("R14ShadowP", 400, &[('A', 1)])).unwrap();
                std::fs::write(&bx, font("R14DirBV1", 400, &[('B', 1)])).unwrap();

                let builder = if dir_before_link {
                    Catalog::builder()
                        .with_limits(limits.clone())
                        .with_source(crate::FontSource::File(p_path.clone()))
                        .with_source(crate::FontSource::Directory(dir_b.clone()))
                        .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                } else {
                    Catalog::builder()
                        .with_limits(limits.clone())
                        .with_source(crate::FontSource::File(p_path.clone()))
                        .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                        .with_source(crate::FontSource::Directory(dir_b.clone()))
                };
                let cat0 = builder.build(&NoopCheckpoint).unwrap();
                assert_eq!(cat0.face_count(), 2);

                // Replace P -> Q, retarget L: A -> B, replace B/x.ttf V1 -> V2, refresh P only.
                remove_dir_symlink(&link_l);
                assert!(create_dir_symlink(&dir_b, &link_l));
                std::fs::write(&p_path, font("R14NewQ", 600, &[('Q', 1)])).unwrap();
                std::fs::write(&bx, font("R14DirBV2", 700, &[('V', 1)])).unwrap();

                let cat1 = cat0
                    .refresh_path(&p_path, &NoopCheckpoint)
                    .expect("early restart on unshadow overlap must fit within max_faces=2");
                let full_builder = if dir_before_link {
                    Catalog::builder()
                        .with_limits(limits.clone())
                        .with_source(crate::FontSource::File(p_path.clone()))
                        .with_source(crate::FontSource::Directory(dir_b.clone()))
                        .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                } else {
                    Catalog::builder()
                        .with_limits(limits.clone())
                        .with_source(crate::FontSource::File(p_path.clone()))
                        .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                        .with_source(crate::FontSource::Directory(dir_b.clone()))
                };
                let full = full_builder.build(&NoopCheckpoint).unwrap();
                assert_eq!(cat1.face_count(), full.face_count());
                assert_eq!(cat1.face_count(), 2);
                assert!(cat1.faces_by_family("R14NewQ").next().is_some());
                assert!(cat1.faces_by_family("R14DirBV2").next().is_some());
                assert!(cat1.faces_by_family("R14DirBV1").next().is_none());
            }
        }
    }

    // P2-2: Replacing an indexed font file `swap.ttf` with a directory symlink `swap.ttf -> ext`
    // containing `child.ttf` and calling `refresh_path(swap.ttf/child.ttf)` under
    // `max_directory_entries = 1` must transfer `swap.ttf` into `other_entry_names` so adding
    // `real.ttf` is rejected identically to a full rebuild across explicit Directory + eager/lazy scan.
    {
        let dir = TempDir::new();
        let root = dir.path().join("font_to_sym");
        let ext = dir.path().join("ext");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("child.ttf"), font("R14ExtChild", 400, &[('E', 1)])).unwrap();
        let swap = root.join("swap.ttf");
        std::fs::write(&swap, font("R14OrigSwap", 400, &[('S', 1)])).unwrap();

        let limits = FontLimits {
            max_directory_entries: 1,
            ..FontLimits::default()
        };
        let exp0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::Directory(root.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan_eager0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_system_scanner(crate::SystemScanner::from_roots([&root]).with_lazy_hashing(false))
            .build(&NoopCheckpoint)
            .unwrap();
        let scan_lazy0 = Catalog::builder()
            .with_limits(limits)
            .with_system_scanner(crate::SystemScanner::from_roots([&root]).with_lazy_hashing(true))
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::remove_file(&swap).unwrap();
        if create_dir_symlink(&ext, &swap) {
            let child = swap.join("child.ttf");
            let exp1 = exp0.refresh_path(&child, &NoopCheckpoint).unwrap();
            let eager1 = scan_eager0.refresh_path(&child, &NoopCheckpoint).unwrap();
            let lazy1 = scan_lazy0.refresh_path(&child, &NoopCheckpoint).unwrap();
            assert_eq!(exp1.stats().explicit_directory_entries, 1);
            assert_eq!(eager1.stats().system_directory_entries, 1);
            assert_eq!(lazy1.stats().system_directory_entries, 1);

            let real = root.join("real.ttf");
            std::fs::write(&real, font("R14RealOver", 400, &[('R', 1)])).unwrap();
            assert_eq!(
                exp1.refresh_path(&real, &NoopCheckpoint)
                    .expect_err("explicit dir must retain symlink budget slot")
                    .kind(),
                ErrorKind::LimitExceeded
            );
            assert_eq!(
                eager1
                    .refresh_path(&real, &NoopCheckpoint)
                    .expect_err("eager scan must retain symlink budget slot")
                    .kind(),
                ErrorKind::LimitExceeded
            );
            assert_eq!(
                lazy1
                    .refresh_path(&real, &NoopCheckpoint)
                    .expect_err("lazy scan must retain symlink budget slot")
                    .kind(),
                ErrorKind::LimitExceeded
            );
        }
    }

    // P2-3 & P2-4: Exact local PostScript selection pinned via `resolve_post_script_name_with_policy`
    // must survive `refresh_path` on a modified unrelated file (when catalog fingerprint changes!),
    // AND survive `invalidate_path` on an unrelated file even when a platform service is attached.
    {
        struct NoopPolicy;
        impl super::HostSelectionPolicy for NoopPolicy {
            fn explicit_face(&self, _: &crate::FamilyName, _: &FontQuery) -> Option<usize> {
                None
            }
            fn selection_bytes(
                &self,
                _: super::SelectionCharge<'_>,
                _: &dyn crate::control::Checkpoint,
            ) -> Result<usize, crate::Error> {
                Ok(0)
            }
        }

        let dir = TempDir::new();
        let other = dir.path().join("other.ttf");
        std::fs::write(&other, font("R14OtherV1", 400, &[('O', 1)])).unwrap();
        let mut mem_tbls = crate::test_font::tables("R14PolicyPs", 400, &[('P', 1)]);
        for (tag, data) in &mut mem_tbls {
            if tag == b"name" {
                *data = crate::test_font::names(&[
                    (1, "R14PolicyPs"),
                    (2, "Regular"),
                    (6, "R14PolicyPs-Exact"),
                ]);
            }
        }
        #[cfg_attr(not(feature = "platform-query"), allow(unused_mut))]
        let mut builder = Catalog::builder()
            .with_source(crate::FontSource::Bytes(crate::test_font::sfnt(&mem_tbls)))
            .with_source(crate::FontSource::File(other.clone()));
        #[cfg(feature = "platform-query")]
        if let Ok(platform) = crate::PlatformCatalog::open(&NoopCheckpoint) {
            builder = builder.with_platform(platform);
        }
        let reg = FontRegistry::new(builder.build(&NoopCheckpoint).unwrap());
        let hit = reg
            .resolve_post_script_name_with_policy("R14PolicyPs-Exact", &NoopCheckpoint, &NoopPolicy)
            .unwrap()
            .expect("exact local PostScript face should resolve with policy");
        assert_eq!(hit.source, MatchSource::Explicit);
        assert_eq!(reg.stats().pinned_selections, 1);

        // Modify unrelated explicit file so catalog fingerprint actually changes.
        std::fs::write(&other, font("R14OtherV2", 700, &[('Q', 1)])).unwrap();
        let refreshed = reg.refresh_path(&other, &NoopCheckpoint).unwrap();
        assert_eq!(
            refreshed.stats().pinned_selections,
            1,
            "with_policy exact local PostScript selection must survive unrelated refresh_path"
        );

        // Calling invalidate_path on an unrelated file must also retain the unaffected local PS selection.
        let _ = refreshed
            .invalidate_path(&dir.path().join("unrelated.ttf"))
            .unwrap();
        assert_eq!(
            refreshed.stats().pinned_selections,
            1,
            "unaffected local exact PostScript selection must survive invalidate_path"
        );
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round15_audit_byte_and_ttc_budget_convergence_race_and_dual_delete() {
    use crate::test_font::{TempDir, collection};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    // P2-1a: Tight `max_bytes` convergence when `Q + old_B + new_B > max_bytes >= Q + 2 * new_B`.
    // `File(P)`, `Directory(B)`, `File(L/x.ttf)` (`L -> A`). Moving `L: A -> B` and shrinking
    // `B/x.ttf` while refreshing `P -> Q` must restart BEFORE reading `new_B` against stale `old_B`.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        let p_path = dir.path().join("p.ttf");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let ax = dir_a.join("x.ttf");
        let bx = dir_b.join("x.ttf");

        if create_dir_symlink(&dir_a, &link_l) {
            let p_bytes = font("R15ByteP", 400, &[('P', 1)]);
            let a_bytes = font("R15ByteP", 400, &[('A', 1)]);
            // Make `old_B` noticeably larger (~6 KiB) than `new_B` (~1 KiB) using many glyph mappings.
            let big_mappings: Vec<(char, u16)> = (0..180u16)
                .map(|i| (char::from_u32(0x0100 + u32::from(i)).unwrap(), i + 1))
                .collect();
            let old_b_bytes = font("R15ByteOldB", 400, &big_mappings);
            let q_bytes = font("R15ByteQ", 600, &[('Q', 1)]);
            let new_b_bytes = font("R15ByteNewB", 700, &[('N', 1)]);
            let initial_total = p_bytes.len() + old_b_bytes.len() + a_bytes.len();
            let final_total = q_bytes.len() + 2 * new_b_bytes.len();
            let transient_total = q_bytes.len() + old_b_bytes.len() + new_b_bytes.len();
            assert!(
                final_total < transient_total,
                "fixture must satisfy final_total ({final_total}) < transient_total ({transient_total})"
            );
            let tight_max_bytes = initial_total.max(final_total);
            assert!(
                tight_max_bytes < transient_total,
                "fixture must satisfy tight_max_bytes ({tight_max_bytes}) < transient_total ({transient_total})"
            );

            std::fs::write(&p_path, &p_bytes).unwrap();
            std::fs::write(&ax, &a_bytes).unwrap();
            std::fs::write(&bx, &old_b_bytes).unwrap();

            let limits = FontLimits {
                max_bytes: tight_max_bytes,
                ..FontLimits::default()
            };
            let cat0 = Catalog::builder()
                .with_limits(limits.clone())
                .with_source(crate::FontSource::File(p_path.clone()))
                .with_source(crate::FontSource::Directory(dir_b.clone()))
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .build(&NoopCheckpoint)
                .unwrap();

            remove_dir_symlink(&link_l);
            assert!(create_dir_symlink(&dir_b, &link_l));
            std::fs::write(&p_path, &q_bytes).unwrap();
            std::fs::write(&bx, &new_b_bytes).unwrap();

            let cat1 = cat0
                .refresh_path(&p_path, &NoopCheckpoint)
                .expect("early RestartForOverlap before reading must fit tight max_bytes");
            let full = Catalog::builder()
                .with_limits(limits)
                .with_source(crate::FontSource::File(p_path.clone()))
                .with_source(crate::FontSource::Directory(dir_b.clone()))
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(cat1.stats().input_bytes, full.stats().input_bytes);
            assert!(cat1.faces_by_family("R15ByteQ").next().is_some());
            assert!(cat1.faces_by_family("R15ByteNewB").next().is_some());
            assert!(cat1.faces_by_family("R15ByteOldB").next().is_none());
        }
    }

    // P2-1b: Tight `max_faces = 2` when `P` is replaced by a 2-face TTC `Q` (`Q1`, `Q2`) and
    // `B/x.ttf` is replaced by `V2` sharing descriptor with `Q2` while `L` moves `A -> B`.
    // Pass 1 hits transient `max_faces` at untouched `Directory(B)` before reaching `L/x.ttf`,
    // must detect the overlapping unshadowing backup and converge to match full rebuild.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        let p_path = dir.path().join("p.ttc");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let ax = dir_a.join("x.ttf");
        let bx = dir_b.join("x.ttf");

        if create_dir_symlink(&dir_a, &link_l) {
            std::fs::write(&p_path, font("R15TtcOrigP", 400, &[('P', 1)])).unwrap();
            std::fs::write(&ax, font("R15TtcOrigP", 400, &[('A', 1)])).unwrap();
            std::fs::write(&bx, font("R15TtcOldB", 400, &[('B', 1)])).unwrap();

            let limits = FontLimits {
                max_faces: 2,
                ..FontLimits::default()
            };
            let cat0 = Catalog::builder()
                .with_limits(limits.clone())
                .with_source(crate::FontSource::File(p_path.clone()))
                .with_source(crate::FontSource::Directory(dir_b.clone()))
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .build(&NoopCheckpoint)
                .unwrap();

            let ttc_q = collection(&[
                font("R15TtcQ1", 400, &[('1', 1)]),
                font("R15TtcQ2", 700, &[('2', 1)]),
            ]);
            let v2_same_as_q2 = font("R15TtcQ2", 700, &[('2', 1), ('3', 2)]);
            remove_dir_symlink(&link_l);
            assert!(create_dir_symlink(&dir_b, &link_l));
            std::fs::write(&p_path, &ttc_q).unwrap();
            std::fs::write(&bx, &v2_same_as_q2).unwrap();

            let cat1 = cat0.refresh_path(&p_path, &NoopCheckpoint).expect(
                "transient TTC max_faces before overlap convergence must retry and succeed",
            );
            let full = Catalog::builder()
                .with_limits(limits)
                .with_source(crate::FontSource::File(p_path.clone()))
                .with_source(crate::FontSource::Directory(dir_b.clone()))
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(cat1.face_count(), full.face_count());
            assert_eq!(cat1.face_count(), 2);
            assert!(cat1.faces_by_family("R15TtcQ1").next().is_some());
            assert!(cat1.faces_by_family("R15TtcQ2").next().is_some());
            assert!(cat1.faces_by_family("R15TtcOldB").next().is_none());
        }
    }

    // P2-2: Concurrent deletion of overlapping backup `B` right after `RestartForOverlap` triggers
    // must NEVER commit a partial catalog dropping trailing unrelated `File(T)`.
    {
        let dir = TempDir::new();
        let p_path = dir.path().join("p.ttf");
        let b_path = dir.path().join("b.ttf");
        let t_path = dir.path().join("t.ttf");
        std::fs::write(&p_path, font("R15RaceShared", 400, &[('P', 1)])).unwrap();
        std::fs::write(&b_path, font("R15RaceShared", 400, &[('B', 1)])).unwrap();
        std::fs::write(&t_path, font("R15TrailingT", 400, &[('T', 1)])).unwrap();

        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::File(p_path.clone()))
            .with_source(crate::FontSource::File(b_path.clone()))
            .with_source(crate::FontSource::File(b_path.clone()))
            .with_source(crate::FontSource::File(t_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        std::fs::remove_file(&p_path).unwrap();

        // Sweep deletion across checkpoints: either the refresh returns Err OR if it succeeds,
        // trailing `R15TrailingT` MUST ALWAYS be present (never silently dropped!).
        let saw_error = AtomicBool::new(false);
        for trigger_at in 0..20usize {
            std::fs::write(&b_path, font("R15RaceShared", 400, &[('B', 1)])).unwrap();
            let hits = AtomicUsize::new(0);
            let deleted = AtomicBool::new(false);
            let cp = CheckpointFn::new(|stage| {
                if stage == Stage::Admission
                    && hits.fetch_add(1, Ordering::SeqCst) == trigger_at
                    && !deleted.swap(true, Ordering::SeqCst)
                {
                    let _ = std::fs::remove_file(&b_path);
                }
                Ok(())
            });
            match cat0.refresh_path(&p_path, &cp) {
                Ok(cat1) => {
                    assert!(
                        cat1.faces_by_family("R15TrailingT").next().is_some(),
                        "refresh_path must never commit a partial catalog missing trailing T (trigger_at={trigger_at})"
                    );
                }
                Err(_) => {
                    saw_error.store(true, Ordering::SeqCst);
                }
            }
        }
        assert!(
            saw_error.load(Ordering::SeqCst),
            "deleting overlapping backup mid-convergence should fail cleanly rather than truncating"
        );
    }

    // P2-3: Simultaneously deleting primary `File(A)` and shadowed explicit `File(B)` must mark B
    // absent (not abort refresh) and cleanly recover subsequent valid backup `File(C)`, while
    // keeping B's slot so recreating B later still takes precedence over C.
    {
        let dir = TempDir::new();
        let a_path = dir.path().join("a.ttf");
        let b_path = dir.path().join("b.ttf");
        let c_path = dir.path().join("c.ttf");
        let a_bytes = font("R15ChainFam", 400, &[('A', 1)]);
        let b_bytes = font("R15ChainFam", 400, &[('B', 1)]);
        let c_bytes = font("R15ChainFam", 400, &[('C', 1)]);
        std::fs::write(&a_path, &a_bytes).unwrap();
        std::fs::write(&b_path, &b_bytes).unwrap();
        std::fs::write(&c_path, &c_bytes).unwrap();

        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::File(a_path.clone()))
            .with_source(crate::FontSource::File(b_path.clone()))
            .with_source(crate::FontSource::File(c_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat0.initial_faces()[0].bytes(), a_bytes.as_slice());

        // Delete BOTH A and B together, then refresh only A -> C must recover!
        std::fs::remove_file(&a_path).unwrap();
        std::fs::remove_file(&b_path).unwrap();
        let cat1 = cat0.refresh_path(&a_path, &NoopCheckpoint).expect(
            "missing shadowed File(B) during unshadowing must not block recovery of File(C)",
        );
        assert_eq!(cat1.face_count(), 1);
        assert_eq!(cat1.initial_faces()[0].bytes(), c_bytes.as_slice());

        // Recreate B and refresh B -> B reclaims its original precedence slot ahead of C!
        std::fs::write(&b_path, &b_bytes).unwrap();
        let cat2 = cat1.refresh_path(&b_path, &NoopCheckpoint).unwrap();
        assert_eq!(cat2.face_count(), 1);
        assert_eq!(cat2.initial_faces()[0].bytes(), b_bytes.as_slice());
    }
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round16_audit_lazy_fallback_budget_replay_and_policy_provenance() {
    use crate::test_font::{TempDir, collection};
    use std::sync::atomic::{AtomicUsize, Ordering};

    // P1-1: Lazy-hashed scanned file whose unprobed bytes change with identical length, table
    // directory, and probe digest changes its full-file SHA-256 (`InstanceKey`). `refresh_path`
    // MUST invalidate cached fallback selections (`excluded` and `base`) even when
    // `catalog.fingerprint()` and face provenance stay identical, while preserving unrelated
    // `Primary` selections.
    {
        let dir = TempDir::new();
        let scan_dir = dir.path().join("scan");
        std::fs::create_dir_all(&scan_dir).unwrap();
        let a_path = scan_dir.join("01_a.ttf");
        let b_path = scan_dir.join("02_b.ttf");

        let mut a_v1 = font("R16LazyA", 400, &[('Z', 1)]);
        let mut a_v2 = a_v1.clone();
        a_v1.extend_from_slice(&[0x11u8; 16]);
        a_v2.extend_from_slice(&[0x22u8; 16]);
        let b_bytes = font("R16LazyB", 400, &[('Z', 1)]);
        std::fs::write(&a_path, &a_v1).unwrap();
        std::fs::write(&b_path, &b_bytes).unwrap();

        let scanner = crate::SystemScanner::from_roots([scan_dir.clone()]).with_lazy_hashing(true);
        let cat0 = Catalog::builder()
            .with_system_scanner(scanner.clone())
            .build(&NoopCheckpoint)
            .unwrap();
        let reg0 = FontRegistry::new(cat0);

        // Admit A to obtain its full InstanceKey, and also pin an unrelated Primary selection on B.
        let a_hit = reg0
            .resolve(
                &FontQuery::new([crate::FamilyName::from("R16LazyA")]),
                &NoopCheckpoint,
            )
            .unwrap()
            .expect("R16LazyA should resolve");
        let a_key_v1 = a_hit.face.instance_key().clone();
        let b_primary = reg0
            .resolve(
                &FontQuery::new([crate::FamilyName::from("R16LazyB")]),
                &NoopCheckpoint,
            )
            .unwrap()
            .expect("R16LazyB should resolve");
        assert_eq!(b_primary.face.metadata().family(), Some("R16LazyB"));

        // Pin fallback excluding old A (selects B), and fallback using old A as base (also excludes
        // old A and selects B).
        let excluded_list = [a_key_v1.clone()];
        let q_excl = crate::ClusterQuery {
            excluded: &excluded_list,
            ..crate::ClusterQuery::new("Z")
        };
        let fb_excl = reg0
            .resolve_fallback(&q_excl, &NoopCheckpoint)
            .unwrap()
            .expect("fallback excluding old A should select B");
        assert_eq!(fb_excl.face.metadata().family(), Some("R16LazyB"));

        let q_base = crate::ClusterQuery {
            base: Some(&a_hit.face),
            ..crate::ClusterQuery::new("Z")
        };
        let fb_base = reg0
            .resolve_fallback(&q_base, &NoopCheckpoint)
            .unwrap()
            .expect("fallback with base old A should select B");
        assert_eq!(fb_base.face.metadata().family(), Some("R16LazyB"));

        // Replace A with equal-length bytes differing only in unprobed trailing padding -> identical
        // probe digest, changed full SHA-256 content digest.
        let old_fp = reg0.catalog().fingerprint();
        std::fs::write(&a_path, &a_v2).unwrap();
        let reg1 = reg0.refresh_path(&a_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            reg1.catalog().fingerprint(),
            old_fp,
            "fixture must keep identical lazy probe fingerprint"
        );
        // Unrelated Primary(R16LazyB) survived, while Primary(R16LazyA) + both Fallback selections
        // were invalidated.
        assert_eq!(
            reg1.stats().pinned_selections,
            1,
            "only unrelated Primary(R16LazyB) should survive lazy A reprobe"
        );

        let fresh = FontRegistry::new(
            Catalog::builder()
                .with_system_scanner(scanner)
                .build(&NoopCheckpoint)
                .unwrap(),
        );
        let after_excl = reg1
            .resolve_fallback(&q_excl, &NoopCheckpoint)
            .unwrap()
            .expect("fallback after refresh must re-evaluate against new A");
        let fresh_excl = fresh
            .resolve_fallback(&q_excl, &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(after_excl.face.metadata().family(), Some("R16LazyA"));
        assert_eq!(
            after_excl.face.instance_key(),
            fresh_excl.face.instance_key()
        );
        assert_ne!(after_excl.face.instance_key(), &a_key_v1);

        let after_base = reg1
            .resolve_fallback(&q_base, &NoopCheckpoint)
            .unwrap()
            .unwrap();
        assert_eq!(after_base.face.metadata().family(), Some("R16LazyA"));
        assert_eq!(
            after_base.face.instance_key(),
            fresh_excl.face.instance_key()
        );
    }

    // P2-1: Transient `max_faces = 3` recovery during TTC convergence must NOT falsely promote an
    // unrelated duplicate registration `File(U)` (still shadowed by `P2`, currently corrupted on
    // disk) just because Pass 1 aborted at `Directory(B)` before visiting `U`.
    {
        let dir = TempDir::new();
        let dir_a = dir.path().join("dir_a");
        let dir_b = dir.path().join("dir_b");
        let link_l = dir.path().join("link_l");
        let p_path = dir.path().join("p.ttc");
        let u_path = dir.path().join("u.ttf");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let ax = dir_a.join("x.ttf");
        let bx = dir_b.join("x.ttf");

        if create_dir_symlink(&dir_a, &link_l) {
            let ttc_p_old = collection(&[
                font("R16TtcP1", 400, &[('1', 1)]),
                font("R16TtcP2", 400, &[('2', 1)]),
            ]);
            let a_shadowed_by_p1 = font("R16TtcP1", 400, &[('A', 1)]);
            let old_b = font("R16TtcOldB", 400, &[('B', 1)]);
            let u_shadowed_by_p2 = font("R16TtcP2", 400, &[('U', 1)]);

            std::fs::write(&p_path, &ttc_p_old).unwrap();
            std::fs::write(&ax, &a_shadowed_by_p1).unwrap();
            std::fs::write(&bx, &old_b).unwrap();
            std::fs::write(&u_path, &u_shadowed_by_p2).unwrap();

            let limits = FontLimits {
                max_faces: 3,
                ..FontLimits::default()
            };
            let cat0 = Catalog::builder()
                .with_limits(limits)
                .with_source(crate::FontSource::File(p_path.clone()))
                .with_source(crate::FontSource::Directory(dir_b.clone()))
                .with_source(crate::FontSource::File(link_l.join("x.ttf")))
                .with_source(crate::FontSource::File(u_path.clone()))
                .with_source(crate::FontSource::File(u_path.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            assert_eq!(cat0.face_count(), 3);

            // Replace P with `[Q1, Q2, P2]`, move L `A -> B`, replace B with descriptor equal to
            // Q2, and corrupt unrelated shadowed U on disk.
            let ttc_p_new = collection(&[
                font("R16TtcQ1", 400, &[('Q', 1)]),
                font("R16TtcQ2", 700, &[('R', 1)]),
                font("R16TtcP2", 400, &[('2', 1)]),
            ]);
            let new_b_same_as_q2 = font("R16TtcQ2", 700, &[('R', 1), ('S', 2)]);
            remove_dir_symlink(&link_l);
            assert!(create_dir_symlink(&dir_b, &link_l));
            std::fs::write(&p_path, &ttc_p_new).unwrap();
            std::fs::write(&bx, &new_b_same_as_q2).unwrap();
            std::fs::write(&u_path, b"not-a-valid-font-anymore").unwrap();

            let cat1 = cat0.refresh_path(&p_path, &NoopCheckpoint).expect(
                "transient max_faces convergence must not force-read still-shadowed unrelated duplicate U",
            );
            assert_eq!(cat1.face_count(), 3);
            assert!(cat1.faces_by_family("R16TtcQ1").next().is_some());
            assert!(cat1.faces_by_family("R16TtcQ2").next().is_some());
            assert!(cat1.faces_by_family("R16TtcP2").next().is_some());
            assert!(cat1.faces_by_family("R16TtcOldB").next().is_none());
        }
    }

    // P2-2: Tight `max_files = 2` with empty `Directory(D)`, `File(A)`, `File(B)` (same descriptor).
    // Remove D + refresh -> recreate D with 2 distinct fonts while deleting BOTH A and B ->
    // `refresh_path(A)` must confirm B is missing BEFORE charging `max_files`.
    {
        let dir = TempDir::new();
        let dir_d = dir.path().join("dir_d");
        let a_path = dir.path().join("a.ttf");
        let b_path = dir.path().join("b.ttf");
        std::fs::create_dir_all(&dir_d).unwrap();
        std::fs::write(&a_path, font("R16MaxFilesShared", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("R16MaxFilesShared", 400, &[('B', 1)])).unwrap();

        let limits = FontLimits {
            max_files: 2,
            ..FontLimits::default()
        };
        let cat0 = Catalog::builder()
            .with_limits(limits)
            .with_source(crate::FontSource::Directory(dir_d.clone()))
            .with_source(crate::FontSource::File(a_path.clone()))
            .with_source(crate::FontSource::File(b_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat0.stats().input_files, 2);

        // Make D vanish and refresh once so its canonical_root becomes None.
        std::fs::remove_dir(&dir_d).unwrap();
        let cat1 = cat0
            .refresh_path(&dir_d.join("missing.ttf"), &NoopCheckpoint)
            .unwrap();

        // Recreate D with 2 distinct fonts while deleting both A and B.
        std::fs::create_dir_all(&dir_d).unwrap();
        std::fs::write(dir_d.join("d1.ttf"), font("R16DirOne", 400, &[('1', 1)])).unwrap();
        std::fs::write(dir_d.join("d2.ttf"), font("R16DirTwo", 400, &[('2', 1)])).unwrap();
        std::fs::remove_file(&a_path).unwrap();
        std::fs::remove_file(&b_path).unwrap();

        let cat2 = cat1.refresh_path(&a_path, &NoopCheckpoint).expect(
            "deleted unforced shadowed File(B) must be confirmed missing before max_files check",
        );
        assert_eq!(cat2.stats().input_files, 2);
        assert_eq!(cat2.face_count(), 2);
        assert!(cat2.faces_by_family("R16DirOne").next().is_some());
        assert!(cat2.faces_by_family("R16DirTwo").next().is_some());
    }

    // P2-5: Without a native PlatformCatalog attached, `resolve_with_policy` only uses
    // `HostSelectionPolicy` for `selection_bytes` accounting (never `explicit_face` matching), so
    // an unaffected named-family selection MUST survive `refresh_path` on an unrelated family and
    // avoid re-invoking `selection_bytes`.
    {
        struct CountingPolicy {
            charges: AtomicUsize,
        }
        impl super::HostSelectionPolicy for CountingPolicy {
            fn explicit_face(&self, _: &crate::FamilyName, _: &FontQuery) -> Option<usize> {
                None
            }
            fn selection_bytes(
                &self,
                _: super::SelectionCharge<'_>,
                _: &dyn crate::control::Checkpoint,
            ) -> Result<usize, crate::Error> {
                self.charges.fetch_add(1, Ordering::SeqCst);
                Ok(64)
            }
        }

        let dir = TempDir::new();
        let a_path = dir.path().join("fam_a.ttf");
        let b_path = dir.path().join("fam_b.ttf");
        std::fs::write(&a_path, font("R16PolicyA", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("R16PolicyB", 400, &[('B', 1)])).unwrap();

        let cat0 = Catalog::builder()
            .with_source(crate::FontSource::File(a_path.clone()))
            .with_source(crate::FontSource::File(b_path.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let reg0 = FontRegistry::new(cat0);
        let policy = CountingPolicy {
            charges: AtomicUsize::new(0),
        };
        let query_a = FontQuery::new([crate::FamilyName::from("R16PolicyA")]);
        let hit0 = reg0
            .resolve_with_policy(&query_a, &NoopCheckpoint, &policy)
            .unwrap()
            .expect("R16PolicyA should resolve");
        assert_eq!(hit0.source, MatchSource::Explicit);
        assert_eq!(policy.charges.load(Ordering::SeqCst), 1);

        // Modify unrelated family B and refresh B.
        std::fs::write(&b_path, font("R16PolicyB", 700, &[('C', 1)])).unwrap();
        let reg1 = reg0.refresh_path(&b_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            reg1.stats().pinned_selections,
            1,
            "local resolve_with_policy selection for A must survive refresh_path(B) when no platform is attached"
        );
        let hit1 = reg1
            .resolve_with_policy(&query_a, &NoopCheckpoint, &policy)
            .unwrap()
            .unwrap();
        assert_eq!(hit1.face.instance_key(), hit0.face.instance_key());
        assert_eq!(
            policy.charges.load(Ordering::SeqCst),
            1,
            "retained selection must hit cache without re-running HostSelectionPolicy::selection_bytes"
        );
    }
}

#[cfg(all(
    feature = "fs",
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
#[test]
fn round16_platform_ranking_reusing_explicit_bytes_invalidates_on_refresh() {
    use crate::test_font::TempDir;

    struct RejectExplicitPolicy;
    impl super::HostSelectionPolicy for RejectExplicitPolicy {
        fn explicit_face(&self, _: &crate::FamilyName, _: &FontQuery) -> Option<usize> {
            None
        }
        fn selection_bytes(
            &self,
            _: super::SelectionCharge<'_>,
            _: &dyn crate::control::Checkpoint,
        ) -> Result<usize, crate::Error> {
            Ok(0)
        }
    }

    let Ok(platform) = crate::PlatformCatalog::open(&NoopCheckpoint) else {
        return;
    };
    let probe_families = [
        "Arial",
        "Segoe UI",
        "Helvetica",
        "DejaVu Sans",
        "Liberation Sans",
        "Noto Sans",
        "Times New Roman",
    ];
    let mut target: Option<(String, std::path::PathBuf)> = None;
    for family in probe_families {
        if let Ok(faces) = platform.family_faces(family, &NoopCheckpoint)
            && let Some(path) = faces.into_iter().find_map(|info| {
                let p = info.path?;
                std::fs::symlink_metadata(&p)
                    .ok()
                    .filter(|m| m.is_file())
                    .map(|_| p)
            })
        {
            target = Some((family.to_owned(), path));
            break;
        }
    }
    let Some((family, installed_path)) = target else {
        return;
    };

    let cat = Catalog::builder()
        .with_source(crate::FontSource::File(installed_path.clone()))
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let reg = FontRegistry::new(cat);

    // Reject explicit matching via `HostSelectionPolicy::explicit_face -> None` so native platform
    // ranking resolves the installed family and reuses the explicit `catalog.files` bytes.
    let query = FontQuery::new([crate::FamilyName::from(family.as_str())]);
    let hit = reg
        .resolve_with_policy(&query, &NoopCheckpoint, &RejectExplicitPolicy)
        .unwrap()
        .expect("native platform should resolve installed host family");
    assert!(
        hit.face.metadata().family().is_some(),
        "resolved host face should carry metadata"
    );
    #[cfg(not(target_vendor = "apple"))]
    if hit
        .face
        .provenance()
        .path()
        .and_then(|p| std::fs::canonicalize(p).ok())
        == std::fs::canonicalize(&installed_path).ok()
    {
        assert_eq!(
            hit.source,
            MatchSource::Explicit,
            "native candidate reusing explicit catalog.files bytes carries MatchSource::Explicit"
        );
    }
    assert_eq!(reg.stats().pinned_selections, 1);

    // Calling `refresh_path` on a path outside explicit scope resets native caches while leaving
    // catalog fingerprint and provenance unchanged; the native-ranked selection MUST be evicted.
    let dir = TempDir::new();
    let outside = dir.path().join("outside_installed_bold.ttf");
    let refreshed = reg.refresh_path(&outside, &NoopCheckpoint).unwrap();
    assert_eq!(
        refreshed.stats().pinned_selections,
        0,
        "native-ranked selection reusing explicit bytes must not survive platform cache reset in refresh_path"
    );

    // Re-pin and confirm `invalidate_path` also evicts the native-ranked selection.
    let _ = refreshed
        .resolve_with_policy(&query, &NoopCheckpoint, &RejectExplicitPolicy)
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.stats().pinned_selections, 1);
    let _ = refreshed.invalidate_path(&outside).unwrap();
    assert_eq!(
        refreshed.stats().pinned_selections,
        0,
        "native-ranked selection reusing explicit bytes must not survive platform cache reset in invalidate_path"
    );
}

#[cfg(all(
    feature = "fs",
    feature = "system-scan",
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
#[test]
fn round17_scanned_faces_zero_transition_invalidates_policy_primary() {
    use crate::test_font::TempDir;

    struct RemapAToBPolicy;
    impl super::HostSelectionPolicy for RemapAToBPolicy {
        fn explicit_face(&self, family: &crate::FamilyName, _: &FontQuery) -> Option<usize> {
            match family {
                crate::FamilyName::Named(name) if name.eq_ignore_ascii_case("R17PolicyA") => {
                    Some(1)
                }
                _ => None,
            }
        }
        fn selection_bytes(
            &self,
            _: super::SelectionCharge<'_>,
            _: &dyn crate::control::Checkpoint,
        ) -> Result<usize, crate::Error> {
            Ok(0)
        }
    }

    let Ok(platform) = crate::PlatformCatalog::open(&NoopCheckpoint) else {
        return;
    };
    let dir = TempDir::new();
    let a_path = dir.path().join("a.ttf");
    let b_path = dir.path().join("b.ttf");
    let scan_dir = dir.path().join("scan");
    std::fs::create_dir_all(&scan_dir).unwrap();
    let c_path = scan_dir.join("c.ttf");

    let mut a_tbls = crate::test_font::tables("R17PolicyA", 400, &[('A', 1)]);
    for (tag, data) in &mut a_tbls {
        if tag == b"name" {
            *data = crate::test_font::names(&[
                (1, "R17PolicyA"),
                (2, "Regular"),
                (6, "R17PolicyA-Exact"),
            ]);
        }
    }
    std::fs::write(&a_path, crate::test_font::sfnt(&a_tbls)).unwrap();
    std::fs::write(&b_path, font("R17PolicyB", 400, &[('B', 1)])).unwrap();
    std::fs::write(&c_path, font("R17ScanC", 400, &[('C', 1)])).unwrap();

    let scanner = crate::SystemScanner::from_roots([scan_dir.clone()]);
    let cat0 = Catalog::builder()
        .with_source(crate::FontSource::File(a_path.clone()))
        .with_source(crate::FontSource::File(b_path.clone()))
        .with_system_scanner(scanner.clone())
        .with_platform(platform.clone())
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(cat0.stats().scanned_faces, 1);
    let reg0 = FontRegistry::new(cat0);

    let q_a = FontQuery::new([crate::FamilyName::from("R17PolicyA")]);
    let hit0 = reg0
        .resolve_with_policy(&q_a, &NoopCheckpoint, &RemapAToBPolicy)
        .unwrap()
        .expect("should resolve R17PolicyA locally while scanned_faces > 0");
    assert_eq!(hit0.face.metadata().family(), Some("R17PolicyA"));

    // Also pin an exact local PostScript selection that MUST survive the 1 -> 0 transition.
    let ps_hit = reg0
        .resolve_post_script_name("R17PolicyA-Exact", &NoopCheckpoint)
        .unwrap()
        .expect("exact local PostScript should resolve");
    assert_eq!(ps_hit.face.metadata().family(), Some("R17PolicyA"));

    // Remove last scanned font C and refresh C -> scanned_faces transitions 1 -> 0.
    std::fs::remove_file(&c_path).unwrap();
    let reg1 = reg0.refresh_path(&c_path, &NoopCheckpoint).unwrap();
    assert_eq!(reg1.catalog().stats().scanned_faces, 0);
    assert_eq!(
        reg1.stats().pinned_selections,
        1,
        "Primary selection must be evicted on scanned_faces >0 -> 0 transition while local PostScript survives"
    );

    let hit1 = reg1
        .resolve_with_policy(&q_a, &NoopCheckpoint, &RemapAToBPolicy)
        .unwrap()
        .unwrap();
    let cold = FontRegistry::new(
        Catalog::builder()
            .with_source(crate::FontSource::File(a_path))
            .with_source(crate::FontSource::File(b_path))
            .with_system_scanner(scanner)
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let cold_hit = cold
        .resolve_with_policy(&q_a, &NoopCheckpoint, &RemapAToBPolicy)
        .unwrap()
        .unwrap();
    assert_eq!(hit1.face.metadata().family(), Some("R17PolicyB"));
    assert_eq!(hit1.face.instance_key(), cold_hit.face.instance_key());
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn round17_audit_cross_root_vanished_metadata_order_and_nonfont_restore() {
    use crate::test_font::TempDir;

    // P2-3: Explicit `File(A)` shadows scanned `B` in `R2`, with scan roots `[R1, R2]` where `R1`
    // is initially absent and `max_system_files = 1, max_directory_entries = 1`. Create `R1` with
    // a new font, delete `B` from `R2`, and replace `A` with another descriptor (so `file_exists`
    // is true and `A` is outside both scan roots). `refresh_path(A)` must proactively reclaim
    // vanished `B` across roots and check existence before charging `SystemFiles`.
    for lazy in [false, true] {
        let dir = TempDir::new();
        let a_path = dir.path().join("a.ttf");
        let r1 = dir.path().join("r1");
        let r2 = dir.path().join("r2");
        std::fs::create_dir_all(&r2).unwrap();
        let b_path = r2.join("b.ttf");

        std::fs::write(&a_path, font("R17Shared", 400, &[('A', 1)])).unwrap();
        std::fs::write(&b_path, font("R17Shared", 400, &[('B', 1)])).unwrap();

        let limits = FontLimits {
            max_system_files: 1,
            max_directory_entries: 1,
            ..FontLimits::default()
        };
        let scanner = crate::SystemScanner::from_roots([&r1, &r2]).with_lazy_hashing(lazy);
        let cat0 = Catalog::builder()
            .with_limits(limits.clone())
            .with_source(crate::FontSource::File(a_path.clone()))
            .with_system_scanner(scanner.clone())
            .build(&NoopCheckpoint)
            .unwrap();

        std::fs::create_dir_all(&r1).unwrap();
        std::fs::write(r1.join("n.ttf"), font("R17NewR1", 400, &[('N', 1)])).unwrap();
        std::fs::remove_file(&b_path).unwrap();
        std::fs::write(&a_path, font("R17ReplacedA", 700, &[('R', 1)])).unwrap();

        let cat1 = cat0.refresh_path(&a_path, &NoopCheckpoint).expect(
            "cross-root vanished shadowed backup must be reclaimed before dir/system-file limits",
        );
        let full = Catalog::builder()
            .with_limits(limits)
            .with_source(crate::FontSource::File(a_path))
            .with_system_scanner(scanner)
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(cat1.fingerprint(), full.fingerprint());
        assert_eq!(cat1.stats().system_files, 1);
        assert_eq!(cat1.stats().system_directory_entries, 1);
    }

    // P2-4: Exact `max_metadata_bytes` equal to initial build's `stats().metadata_bytes` when a
    // directory contains two descriptor-identical fonts (the shadowed second font having large
    // localized name metadata) plus non-font files. In-place `refresh_path(f2)` with identical
    // disk bytes MUST succeed for both explicit `Directory` and eager `SystemScanner`.
    {
        let dir = TempDir::new();
        let font_dir = dir.path().join("fonts");
        std::fs::create_dir_all(&font_dir).unwrap();
        let f1_path = font_dir.join("01_primary.ttf");
        let f2_path = font_dir.join("02_shadowed_bigname.ttf");

        std::fs::write(&f1_path, font("R17MetaDup", 400, &[('A', 1)])).unwrap();
        let long_alias = format!("R17LongAlias_{}", "X".repeat(600));
        let mut f2_tbls = crate::test_font::tables("R17MetaDup", 400, &[('B', 1)]);
        for (tag, data) in &mut f2_tbls {
            if tag == b"name" {
                // Keep primary English name equal to R17MetaDup (same descriptor) while adding a
                // large extra localized alias so parsing `f2` temporarily exceeds retained delta.
                *data = crate::test_font::names(&[
                    (1, "R17MetaDup"),
                    (2, "Regular"),
                    (6, &long_alias),
                    (16, "R17MetaDup"),
                ]);
            }
        }
        std::fs::write(&f2_path, crate::test_font::sfnt(&f2_tbls)).unwrap();
        for i in 0..12 {
            std::fs::write(
                font_dir.join(format!("non_font_padding_entry_{i:02}_abcdef.txt")),
                b"pad",
            )
            .unwrap();
        }

        // Explicit Directory exact-budget in-place refresh.
        let probe_exp = Catalog::builder()
            .with_source(crate::FontSource::Directory(font_dir.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let exact_exp_meta = probe_exp.stats().metadata_bytes;
        let exp_limits = FontLimits {
            max_metadata_bytes: exact_exp_meta,
            ..FontLimits::default()
        };
        let exp0 = Catalog::builder()
            .with_limits(exp_limits)
            .with_source(crate::FontSource::Directory(font_dir.clone()))
            .build(&NoopCheckpoint)
            .unwrap();
        let exp1 = exp0
            .refresh_path(&f2_path, &NoopCheckpoint)
            .expect("explicit Directory identical refresh_path must succeed at exact build max_metadata_bytes");
        assert_eq!(exp1.stats().metadata_bytes, exact_exp_meta);

        // Eager SystemScanner exact-budget in-place refresh.
        let scanner = crate::SystemScanner::from_roots([&font_dir]).with_lazy_hashing(false);
        let probe_scan = Catalog::builder()
            .with_system_scanner(scanner.clone())
            .build(&NoopCheckpoint)
            .unwrap();
        let exact_scan_meta = probe_scan.stats().metadata_bytes;
        let scan_limits = FontLimits {
            max_metadata_bytes: exact_scan_meta,
            ..FontLimits::default()
        };
        let scan0 = Catalog::builder()
            .with_limits(scan_limits)
            .with_system_scanner(scanner)
            .build(&NoopCheckpoint)
            .unwrap();
        let scan1 = scan0
            .refresh_path(&f2_path, &NoopCheckpoint)
            .expect("eager SystemScanner identical refresh_path must succeed at exact build max_metadata_bytes");
        assert_eq!(scan1.stats().metadata_bytes, exact_scan_meta);
    }

    // P2-5: Restoring a non-font-extension regular file (`custom.bin`) inside a registered
    // `Directory` or scan root must restore its `other_entry_names` directory entry charge so a
    // subsequent `.ttf` cannot bypass `max_directory_entries = 1`.
    for use_scanner in [false, true] {
        let dir = TempDir::new();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let bin_path = root.join("custom.bin");
        let extra_ttf = root.join("extra.ttf");
        let bin_bytes = font("R17CustomBin", 400, &[('B', 1)]);
        std::fs::write(&bin_path, &bin_bytes).unwrap();

        let limits = FontLimits {
            max_directory_entries: 1,
            ..FontLimits::default()
        };
        let mut builder = Catalog::builder()
            .with_limits(limits)
            .with_source(crate::FontSource::File(bin_path.clone()));
        if use_scanner {
            builder = builder.with_system_scanner(crate::SystemScanner::from_roots([&root]));
        } else {
            builder = builder.with_source(crate::FontSource::Directory(root.clone()));
        }
        let cat0 = builder.build(&NoopCheckpoint).unwrap();
        assert_eq!(
            if use_scanner {
                cat0.stats().system_directory_entries
            } else {
                cat0.stats().explicit_directory_entries
            },
            1
        );

        // Delete custom.bin and refresh -> entry count drops 1 -> 0.
        std::fs::remove_file(&bin_path).unwrap();
        let cat1 = cat0.refresh_path(&bin_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            if use_scanner {
                cat1.stats().system_directory_entries
            } else {
                cat1.stats().explicit_directory_entries
            },
            0
        );

        // Recreate custom.bin and refresh -> entry count MUST restore 0 -> 1.
        std::fs::write(&bin_path, &bin_bytes).unwrap();
        let cat2 = cat1.refresh_path(&bin_path, &NoopCheckpoint).unwrap();
        assert_eq!(
            if use_scanner {
                cat2.stats().system_directory_entries
            } else {
                cat2.stats().explicit_directory_entries
            },
            1,
            "recreating non-font file custom.bin must restore its directory entry charge (use_scanner={use_scanner})"
        );

        // Adding a second entry (`extra.ttf`) must now fail `max_directory_entries = 1`.
        std::fs::write(&extra_ttf, font("R17ExtraTtf", 400, &[('E', 1)])).unwrap();
        match cat2.refresh_path(&extra_ttf, &NoopCheckpoint) {
            Err(err) => assert_eq!(err.kind(), ErrorKind::LimitExceeded),
            Ok(_) => panic!("second entry in directory must fail max_directory_entries = 1"),
        }
    }
}

#[cfg(all(
    feature = "fs",
    feature = "system-scan",
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
#[test]
fn round18_mixed_platform_and_scanner_retains_unaffected_named_selection() {
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingPolicy {
        charges: AtomicUsize,
    }
    impl super::HostSelectionPolicy for CountingPolicy {
        fn explicit_face(&self, _: &crate::FamilyName, _: &FontQuery) -> Option<usize> {
            None
        }
        fn selection_bytes(
            &self,
            _: super::SelectionCharge<'_>,
            _: &dyn crate::control::Checkpoint,
        ) -> Result<usize, crate::Error> {
            self.charges.fetch_add(1, Ordering::SeqCst);
            Ok(64)
        }
    }

    let Ok(platform) = crate::PlatformCatalog::open(&NoopCheckpoint) else {
        return;
    };
    let dir = TempDir::new();
    let scan_dir = dir.path().join("scan");
    std::fs::create_dir_all(&scan_dir).unwrap();
    let a_path = scan_dir.join("a.ttf");
    let b_path = scan_dir.join("b.ttf");
    std::fs::write(&a_path, font("R18MixedA", 400, &[('A', 1)])).unwrap();
    std::fs::write(&b_path, font("R18MixedB", 400, &[('B', 1)])).unwrap();

    let cat0 = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([&scan_dir]))
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(cat0.stats().scanned_faces, 2);
    let reg0 = FontRegistry::new(cat0);

    let policy = CountingPolicy {
        charges: AtomicUsize::new(0),
    };
    let query_a = FontQuery::new([crate::FamilyName::from("R18MixedA")]);
    let hit0 = reg0
        .resolve_with_policy(&query_a, &NoopCheckpoint, &policy)
        .unwrap()
        .expect("R18MixedA should resolve from local SystemScanner");
    assert_eq!(hit0.source, MatchSource::SystemScan);
    assert_eq!(reg0.stats().pinned_selections, 1);
    assert_eq!(policy.charges.load(Ordering::SeqCst), 1);

    // Modify unrelated scanned family B and refresh B while scanned_faces remains > 0.
    std::fs::write(&b_path, font("R18MixedB", 700, &[('C', 1)])).unwrap();
    let reg1 = reg0.refresh_path(&b_path, &NoopCheckpoint).unwrap();
    assert_eq!(reg1.catalog().stats().scanned_faces, 2);
    assert_eq!(
        reg1.stats().pinned_selections,
        1,
        "unaffected single-family SystemScan selection must survive unrelated refresh_path with PlatformCatalog attached"
    );
    let hit1 = reg1
        .resolve_with_policy(&query_a, &NoopCheckpoint, &policy)
        .unwrap()
        .unwrap();
    assert_eq!(hit1.face.instance_key(), hit0.face.instance_key());
    assert_eq!(
        policy.charges.load(Ordering::SeqCst),
        1,
        "retained SystemScan selection must hit cache without re-running HostSelectionPolicy::selection_bytes"
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn auto_lru_resident_eviction_makes_room_without_rejecting_or_invalidating_held_faces() {
    use crate::ResidentEvictionPolicy;
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let explicit_bytes = font("ExplicitBase", 400, &[('A', 1)]);
    let alpha_bytes = font("AlphaDyn", 400, &[('A', 1)]);
    let beta_bytes = font("BetaDyn1", 400, &[('B', 1)]);
    let gamma_bytes = font("GammaDyn", 400, &[('C', 1)]);
    assert_eq!(alpha_bytes.len(), beta_bytes.len());
    assert_eq!(beta_bytes.len(), gamma_bytes.len());
    std::fs::write(dir.path().join("AlphaDyn.ttf"), &alpha_bytes).unwrap();
    std::fs::write(dir.path().join("BetaDyn1.ttf"), &beta_bytes).unwrap();
    std::fs::write(dir.path().join("GammaDyn.ttf"), &gamma_bytes).unwrap();

    let two_dynamic_limit = explicit_bytes.len() + alpha_bytes.len() + beta_bytes.len();
    let catalog = Catalog::builder()
        .with_source(explicit_bytes.clone())
        .with_limits(FontLimits {
            max_bytes: two_dynamic_limit,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();

    let registry = FontRegistry::new(catalog);
    assert_eq!(
        registry.resident_eviction_policy(),
        ResidentEvictionPolicy::Reject
    );
    let _alpha = registry
        .resolve(&FontQuery::new(["AlphaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaDyn");
    let held_beta = registry
        .resolve(&FontQuery::new(["BetaDyn1"]), &NoopCheckpoint)
        .unwrap()
        .expect("BetaDyn1");
    // Touch AlphaDyn so BetaDyn becomes the LRU dynamic source.
    let _ = registry
        .resolve(&FontQuery::new(["AlphaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaDyn cache hit");

    // Default Reject policy fails with ResidentBytes when a 3rd dynamic source is requested.
    let err = registry
        .resolve(&FontQuery::new(["GammaDyn"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|limit| limit.resource),
        Some(ResourceKind::ResidentBytes)
    );
    assert_eq!(registry.stats().snapshot_files, 2);

    // Enabling EvictLru automatically evicts BetaDyn (LRU) to admit GammaDyn on the first call,
    // without bumping generation or invalidating caller-held faces.
    let gen_before = registry.generation();
    registry.set_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    assert_eq!(
        registry.resident_eviction_policy(),
        ResidentEvictionPolicy::EvictLru
    );
    let gamma = registry
        .resolve(&FontQuery::new(["GammaDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("GammaDyn should auto-evict BetaDyn and succeed");
    assert_eq!(gamma.face.bytes(), gamma_bytes.as_slice());
    assert_eq!(registry.generation(), gen_before);
    assert_eq!(registry.stats().snapshot_files, 2);
    assert_eq!(registry.stats().pinned_selections, 2);
    assert!(registry.stats().resident_font_bytes <= two_dynamic_limit);

    // Caller-held ResolvedFace for evicted BetaDyn stays intact and parseable.
    assert_eq!(held_beta.face.bytes(), beta_bytes.as_slice());
    assert!(held_beta.face.parser_face().is_some());

    // Explicit catalog source is never evicted.
    let explicit = registry
        .resolve(&FontQuery::new(["ExplicitBase"]), &NoopCheckpoint)
        .unwrap()
        .expect("ExplicitBase must stay resident");
    assert_eq!(explicit.source, MatchSource::Explicit);

    // Re-resolving BetaDyn1 now automatically evicts AlphaDyn (the new LRU) while keeping GammaDyn.
    let reloaded_beta = registry
        .resolve(&FontQuery::new(["BetaDyn1"]), &NoopCheckpoint)
        .unwrap()
        .expect("BetaDyn1 re-admission should auto-evict AlphaDyn");
    assert_eq!(reloaded_beta.face.face_key(), held_beta.face.face_key());
    assert_eq!(registry.stats().snapshot_files, 2);
    assert!(registry.stats().resident_font_bytes <= two_dynamic_limit);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn auto_lru_resident_eviction_rejects_oversized_source_without_evicting_resident_cache() {
    use crate::ResidentEvictionPolicy;
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let explicit_bytes = font("ExplicitFloor", 400, &[('A', 1)]);
    let small_bytes = font("SmallDyn", 400, &[('B', 1)]);
    let huge_glyphs: Vec<(char, u16)> = (0u32..400)
        .map(|idx| (char::from_u32(0x4E00 + idx).unwrap(), (idx + 1) as u16))
        .collect();
    let huge_bytes = font("HugeDyn", 400, &huge_glyphs);
    assert!(huge_bytes.len() > small_bytes.len() * 2);

    std::fs::write(dir.path().join("SmallDyn.ttf"), &small_bytes).unwrap();
    std::fs::write(dir.path().join("HugeDyn.ttf"), &huge_bytes).unwrap();

    // Limit fits ExplicitFloor + SmallDyn, but CANNOT fit ExplicitFloor + HugeDyn even if
    // SmallDyn were evicted.
    let limit = explicit_bytes.len() + small_bytes.len() + 64;
    assert!(explicit_bytes.len() + huge_bytes.len() > limit);
    let catalog = Catalog::builder()
        .with_source(explicit_bytes.clone())
        .with_limits(FontLimits {
            max_bytes: limit,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();

    let registry =
        FontRegistry::new(catalog).with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    let _small = registry
        .resolve(&FontQuery::new(["SmallDyn"]), &NoopCheckpoint)
        .unwrap()
        .expect("SmallDyn");
    let before = registry.stats();
    assert_eq!(before.snapshot_files, 1);
    assert_eq!(before.pinned_selections, 1);

    let err = registry
        .resolve(&FontQuery::new(["HugeDyn"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|limit| limit.resource),
        Some(ResourceKind::ResidentBytes)
    );
    // SmallDyn must NOT have been evicted because HugeDyn could not fit anyway.
    let after = registry.stats();
    assert_eq!(after.snapshot_files, before.snapshot_files);
    assert_eq!(after.resident_font_bytes, before.resident_font_bytes);
    assert_eq!(after.pinned_selections, before.pinned_selections);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn auto_lru_resident_eviction_frees_file_slot_and_works_for_admit_and_fallback() {
    use crate::ResidentEvictionPolicy;
    use crate::test_font::TempDir;

    let dir = TempDir::new();
    let alpha_bytes = font("AlphaSlot", 400, &[('A', 1)]);
    let beta_bytes = font("BetaSlot", 400, &[('B', 1)]);
    std::fs::write(dir.path().join("AlphaSlot.ttf"), &alpha_bytes).unwrap();
    std::fs::write(dir.path().join("BetaSlot.ttf"), &beta_bytes).unwrap();

    let single_limit = alpha_bytes.len().max(beta_bytes.len());
    let catalog = Catalog::builder()
        .with_limits(FontLimits {
            max_files: 1,
            max_bytes: single_limit,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();

    let registry = FontRegistry::new(catalog.clone())
        .with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    let alpha = registry
        .resolve(&FontQuery::new(["AlphaSlot"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaSlot");
    assert_eq!(registry.stats().snapshot_files, 1);

    // Fallback for 'B' needs BetaSlot while both max_files=1 and max_bytes=single_limit are full.
    // Evicting AlphaSlot for ResidentBytes frees both its bytes and its snapshot file slot.
    let fallback = registry
        .resolve_fallback(
            &ClusterQuery {
                base: Some(&alpha.face),
                ..ClusterQuery::new("B")
            },
            &NoopCheckpoint,
        )
        .unwrap()
        .expect("BetaSlot fallback should succeed via auto LRU eviction");
    assert_eq!(fallback.face.metadata().family(), Some("BetaSlot"));
    assert_eq!(registry.stats().snapshot_files, 1);

    // Explicit `admit()` also auto-evicts BetaSlot to admit AlphaSlot.
    let alpha_candidate = catalog
        .faces()
        .find(|face| face.metadata().family() == Some("AlphaSlot"))
        .expect("AlphaSlot catalog face");
    let admitted = registry.admit(alpha_candidate, &NoopCheckpoint).unwrap();
    assert_eq!(admitted.metadata().family(), Some("AlphaSlot"));
    assert_eq!(registry.stats().snapshot_files, 1);
    assert!(registry.stats().resident_font_bytes <= single_limit);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn auto_lru_resident_eviction_propagates_across_forks_clear_caches_and_busy_controls() {
    use crate::ResidentEvictionPolicy;
    use crate::test_font::TempDir;
    use std::sync::Arc;

    let dir = TempDir::new();
    let alpha_bytes = font("AlphaProp", 400, &[('A', 1)]);
    std::fs::write(dir.path().join("AlphaProp.ttf"), &alpha_bytes).unwrap();
    let catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();

    let reg = Arc::new(
        FontRegistry::new(catalog).with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru),
    );
    assert_eq!(
        reg.for_operation().resident_eviction_policy(),
        ResidentEvictionPolicy::EvictLru
    );
    assert_eq!(
        reg.fork_snapshot().unwrap().resident_eviction_policy(),
        ResidentEvictionPolicy::EvictLru
    );
    reg.clear_caches();
    assert_eq!(
        reg.resident_eviction_policy(),
        ResidentEvictionPolicy::EvictLru,
        "clear_caches must preserve resident_eviction_policy"
    );

    // Queue set_resident_eviction_policy from inside an active operation checkpoint so
    // `PendingControls` carries it across `clear_caches` and commits it when the operation ends.
    let queued = std::sync::atomic::AtomicBool::new(false);
    let checkpoint = CheckpointFn::new(|stage| {
        if stage == Stage::Load && !queued.swap(true, std::sync::atomic::Ordering::SeqCst) {
            reg.set_resident_eviction_policy(ResidentEvictionPolicy::Reject);
            assert_eq!(
                reg.resident_eviction_policy(),
                ResidentEvictionPolicy::Reject
            );
            reg.clear_caches();
            reg.set_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
            assert_eq!(
                reg.resident_eviction_policy(),
                ResidentEvictionPolicy::EvictLru
            );
        }
        Ok(())
    });
    reg.resolve(&FontQuery::new(["AlphaProp"]), &checkpoint)
        .unwrap()
        .expect("AlphaProp");
    assert!(queued.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        reg.resident_eviction_policy(),
        ResidentEvictionPolicy::EvictLru
    );
    assert_eq!(reg.stats().snapshot_files, 0);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn auto_lru_resident_eviction_handles_refresh_path_catalog_growth() {
    use crate::ResidentEvictionPolicy;
    use crate::test_font::TempDir;

    let explicit_dir = TempDir::new();
    let scan_dir = TempDir::new();
    let explicit_path = explicit_dir.path().join("ExplicitGrow.ttf");
    let small_explicit = font("ExplicitGrow", 400, &[('A', 1)]);
    let dyn_bytes = font("DynWarm", 400, &[('B', 1)]);
    let big_glyphs: Vec<(char, u16)> = (0u32..120)
        .map(|idx| (char::from_u32(0x4E00 + idx).unwrap(), (idx + 1) as u16))
        .collect();
    let grown_explicit = font("ExplicitGrow", 400, &big_glyphs);
    assert!(grown_explicit.len() > small_explicit.len());

    std::fs::write(&explicit_path, &small_explicit).unwrap();
    std::fs::write(scan_dir.path().join("DynWarm.ttf"), &dyn_bytes).unwrap();

    // Limit fits small_explicit + dyn_bytes, and fits grown_explicit alone, but NOT grown_explicit + dyn_bytes.
    let limit = (small_explicit.len() + dyn_bytes.len()).max(grown_explicit.len() + 32);
    assert!(grown_explicit.len() + dyn_bytes.len() > limit);
    let catalog = Catalog::builder()
        .with_source(crate::FontSource::File(explicit_path.clone()))
        .with_limits(FontLimits {
            max_bytes: limit,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([scan_dir
            .path()
            .to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();

    let reject_reg = FontRegistry::new(catalog.clone());
    reject_reg
        .resolve(&FontQuery::new(["DynWarm"]), &NoopCheckpoint)
        .unwrap()
        .expect("DynWarm");

    let evict_reg =
        FontRegistry::new(catalog).with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    evict_reg
        .resolve(&FontQuery::new(["DynWarm"]), &NoopCheckpoint)
        .unwrap()
        .expect("DynWarm");

    // Grow the explicit font on disk so new_explicit + DynWarm > limit.
    std::fs::write(&explicit_path, &grown_explicit).unwrap();

    let reject_err = reject_reg
        .refresh_path(&explicit_path, &NoopCheckpoint)
        .err()
        .expect("Reject policy must report ResidentBytes on catalog growth");
    assert_eq!(
        reject_err.resource_limit().map(|limit| limit.resource),
        Some(ResourceKind::ResidentBytes)
    );

    let refreshed = evict_reg
        .refresh_path(&explicit_path, &NoopCheckpoint)
        .expect("EvictLru policy should evict warm dynamic sources during refresh_path");
    assert_eq!(
        refreshed.resident_eviction_policy(),
        ResidentEvictionPolicy::EvictLru
    );
    assert_eq!(refreshed.stats().snapshot_files, 0);
    assert_eq!(refreshed.stats().pinned_selections, 0);
    assert_eq!(refreshed.stats().resident_font_bytes, grown_explicit.len());
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn auto_lru_resident_eviction_is_atomic_on_cancel_selection_limit_source_changed_and_dup_digest() {
    use crate::ResidentEvictionPolicy;
    use crate::test_font::TempDir;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = TempDir::new();
    let alpha_bytes = font("AlphaAtm", 400, &[('A', 1)]);
    let beta_bytes = font("BetaAtom", 400, &[('B', 1)]);
    assert_eq!(alpha_bytes.len(), beta_bytes.len());
    let alpha_path = dir.path().join("AlphaAtm.ttf");
    let beta_path = dir.path().join("BetaAtom.ttf");
    std::fs::write(&alpha_path, &alpha_bytes).unwrap();
    std::fs::write(&beta_path, &beta_bytes).unwrap();

    let single_limit = alpha_bytes.len();
    let catalog = Catalog::builder()
        .with_limits(FontLimits {
            max_bytes: single_limit,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();

    let reg = FontRegistry::new(catalog.clone())
        .with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    let _alpha = reg
        .resolve(&FontQuery::new(["AlphaAtm"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaAtm");
    let before = reg.stats();
    assert_eq!(before.snapshot_files, 1);
    assert_eq!(before.pinned_selections, 1);

    // 1. Cancellation after loading BetaAtom (at final Stage::Query) must leave AlphaAtm intact.
    let saw_load = AtomicBool::new(false);
    let cancel_after_load = CheckpointFn::new(|stage| {
        if stage == Stage::Load {
            saw_load.store(true, Ordering::SeqCst);
            Ok(())
        } else if stage == Stage::Query && saw_load.load(Ordering::SeqCst) {
            Err(Abort::Cancelled)
        } else {
            Ok(())
        }
    });
    assert!(matches!(
        reg.resolve(&FontQuery::new(["BetaAtom"]), &cancel_after_load),
        Err(Error::Aborted(Abort::Cancelled))
    ));
    assert!(saw_load.load(Ordering::SeqCst));
    assert_eq!(reg.stats().snapshot_files, before.snapshot_files);
    assert_eq!(reg.stats().resident_font_bytes, before.resident_font_bytes);
    assert_eq!(reg.stats().pinned_selections, before.pinned_selections);

    // 2. Equal-length on-disk tampering causing SourceChanged must leave AlphaAtm intact.
    let mut tampered = beta_bytes.clone();
    *tampered.last_mut().unwrap() ^= 0xFF;
    std::fs::write(&beta_path, &tampered).unwrap();
    assert!(matches!(
        reg.resolve(&FontQuery::new(["BetaAtom"]), &NoopCheckpoint),
        Err(Error::SourceChanged { .. })
    ));
    assert_eq!(reg.stats().snapshot_files, before.snapshot_files);
    assert_eq!(reg.stats().resident_font_bytes, before.resident_font_bytes);
    assert_eq!(reg.stats().pinned_selections, before.pinned_selections);
    std::fs::write(&beta_path, &beta_bytes).unwrap();

    // 3. SelectionBytes limit failure during standalone pin must leave AlphaAtm intact.
    let tight_sel_catalog = Catalog::builder()
        .with_limits(FontLimits {
            max_bytes: single_limit,
            max_selection_bytes: before.pinned_selection_bytes,
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path().to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let tight_reg = FontRegistry::new(tight_sel_catalog)
        .with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    tight_reg
        .resolve(&FontQuery::new(["AlphaAtm"]), &NoopCheckpoint)
        .unwrap()
        .expect("AlphaAtm fits exactly");
    // Longer query name makes the replacement selection exceed max_selection_bytes even after
    // AlphaAtm's selection would be evicted.
    let err = tight_reg
        .resolve(
            &FontQuery::new(["MissingPrefixNameToInflateSelectionKeySize", "BetaAtom"]),
            &NoopCheckpoint,
        )
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|l| l.resource),
        Some(ResourceKind::SelectionBytes)
    );
    assert_eq!(tight_reg.stats().snapshot_files, 1);
    assert_eq!(tight_reg.stats().pinned_selections, 1);
    assert_eq!(tight_reg.stats().resident_font_bytes, single_limit);

    // 4. Duplicate-digest dynamic sources (for example distinct paths offered by native backends
    //    with identical bytes): evicting DupA to admit DupB must keep `unique_resident_font_bytes`
    //    accurate rather than dropping the shared blob.
    let dup_a_dir = TempDir::new();
    let dup_b_dir = TempDir::new();
    std::fs::write(dup_a_dir.path().join("DupA.ttf"), &alpha_bytes).unwrap();
    std::fs::write(dup_b_dir.path().join("DupB.ttf"), &alpha_bytes).unwrap();
    let dup_a_catalog = Catalog::builder()
        .with_limits(FontLimits {
            max_bytes: alpha_bytes.len(),
            ..FontLimits::default()
        })
        .with_system_scanner(crate::SystemScanner::from_roots([dup_a_dir
            .path()
            .to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let dup_b_catalog = Catalog::builder()
        .with_system_scanner(crate::SystemScanner::from_roots([dup_b_dir
            .path()
            .to_path_buf()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let dup_reg = FontRegistry::new(dup_a_catalog.clone())
        .with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    let _ = dup_reg
        .admit(dup_a_catalog.faces().next().unwrap(), &NoopCheckpoint)
        .unwrap();
    assert_eq!(
        dup_reg.stats().unique_resident_font_bytes,
        alpha_bytes.len()
    );
    let dup_b_record = dup_b_catalog.faces().next().unwrap().scanned().unwrap();
    let _ = dup_reg
        .with_state(|state| {
            let pending = state
                .prepare_scanned(
                    &dup_a_catalog,
                    dup_b_record,
                    &super::CandidateRequest::new(None, false),
                    false,
                    &crate::MaterializeOptions::full_cached(),
                    &NoopCheckpoint,
                )?
                .unwrap();
            Ok(state.publish(&dup_a_catalog, pending).selected.face)
        })
        .unwrap();
    assert_eq!(dup_reg.stats().snapshot_files, 1);
    assert_eq!(dup_reg.stats().resident_font_bytes, alpha_bytes.len());
    assert_eq!(
        dup_reg.stats().unique_resident_font_bytes,
        alpha_bytes.len()
    );
}
