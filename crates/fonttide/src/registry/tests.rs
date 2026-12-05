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

#[cfg(all(feature = "platform-query", target_os = "macos"))]
#[test]
#[ignore = "requires the macOS system Han fallback"]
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
    target_os = "macos"
))]
#[test]
#[ignore = "requires the macOS Helvetica family"]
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

#[cfg(all(feature = "platform-query", target_os = "macos"))]
#[test]
#[ignore = "requires the macOS Helvetica and Courier families"]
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
