use std::{cell::Cell, fs, sync::Arc};

use crate::registry::CandidateRequest;
use crate::{
    Abort, Catalog, CatalogBuilder, CheckpointFn, ClusterQuery, ErrorKind, FaceProvenance,
    FontLimits, FontQuery, FontRegistry, FontSource, LimitExceeded, MatchSource, NoopCheckpoint,
    ResourceKind, Stage, SystemScanner,
    test_font::{TempDir, collection, font},
};

fn builder(directory: &TempDir) -> CatalogBuilder {
    Catalog::builder().with_system_scanner(SystemScanner::from_roots([directory.path()]))
}

#[test]
fn scans_metadata_and_retains_collection_bytes_only_after_selection() {
    let directory = TempDir::new();
    let bytes = collection(&[
        font("West", 400, &[('a', 1)]),
        font("East", 400, &[('絵', 1)]),
    ]);
    let path = directory.path().join("collection.ttc");
    fs::write(&path, &bytes).unwrap();
    let catalog = builder(&directory).build(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(catalog.clone());
    assert_eq!(catalog.face_count(), 2);
    assert!(catalog.initial_faces().is_empty());
    assert_eq!(registry.resident_font_bytes(), 0);
    assert!(catalog.faces().nth(1).unwrap().covers_scalar('絵'));
    let query = FontQuery::new(["East"]);
    let selected = registry.resolve(&query, &NoopCheckpoint).unwrap().unwrap();
    assert_eq!(selected.source, MatchSource::SystemScan);
    assert_eq!(selected.face.face_index(), 1);
    assert_eq!(registry.stats().snapshot_files, 1);
    assert_eq!(registry.resident_font_bytes(), bytes.len());
    assert_eq!(registry.admitted_face_count(), 1);
    fs::remove_file(path).unwrap();
    let fork = registry.fork_snapshot().unwrap();
    let other = fork
        .resolve(&FontQuery::new(["West"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(
        &selected.face.data().shared_bytes(),
        &other.face.data().shared_bytes()
    ));
    assert_eq!(fork.resident_font_bytes(), registry.resident_font_bytes());
    assert_eq!(fork.admitted_face_count(), 2);
    assert_eq!(registry.admitted_face_count(), 1);
    assert_eq!(
        registry
            .for_operation()
            .resolve(&query, &NoopCheckpoint)
            .unwrap_err()
            .kind(),
        ErrorKind::Io
    );
}

#[test]
fn changed_unsnapshotted_source_fails_but_a_pinned_source_keeps_old_bytes() {
    let directory = TempDir::new();
    let path = directory.path().join("a.ttf");
    let bytes = font("Tide", 400, &[('a', 1)]);
    fs::write(&path, &bytes).unwrap();
    let registry = FontRegistry::new(builder(&directory).build(&NoopCheckpoint).unwrap());
    let query = FontQuery::new(["Tide"]);
    registry.resolve(&query, &NoopCheckpoint).unwrap().unwrap();
    fs::write(path, font("Tide", 400, &[('b', 1)])).unwrap();
    let cold = registry.for_operation();
    assert_eq!(
        cold.resolve(&query, &NoopCheckpoint).unwrap_err().kind(),
        ErrorKind::SourceChanged
    );
    assert_eq!(cold.resident_font_bytes(), 0);
    let picked = registry
        .fork_snapshot()
        .unwrap()
        .resolve(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(picked.face.bytes(), bytes);
}

#[cfg(all(
    feature = "platform-query",
    any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
mod native_file {
    use super::*;
    use crate::platform::{ExplicitFaces, FontCandidate};

    fn with_fontconfig_directory(test: impl FnOnce(&std::path::Path)) {
        use std::{path::Path, process::Command};

        const ROOT: &str = "FONTTIDE_TEST_SCAN_PLATFORM_ROOT";
        let Some(root) = std::env::var_os(ROOT) else {
            let directory = TempDir::new();
            let root = directory.path().canonicalize().unwrap();
            fs::create_dir(root.join("fonts")).unwrap();
            let config = root.join("fonts.conf");
            fs::write(
            &config,
            r#"<fontconfig><dir prefix="xdg">fonts</dir><cachedir prefix="xdg">cache</cachedir></fontconfig>"#,
        )
        .unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .env(ROOT, &root)
                .env("FONTCONFIG_FILE", config)
                .env_remove("FONTCONFIG_SYSROOT")
                .env("XDG_DATA_HOME", &root)
                .env("XDG_CACHE_HOME", &root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        test(&Path::new(&root).join("fonts"));
    }

    fn platform() -> Option<crate::PlatformCatalog> {
        match crate::PlatformCatalog::open(&NoopCheckpoint) {
            Ok(platform) => Some(platform),
            Err(crate::Error::PlatformDiscoveryUnavailable { .. }) => None,
            Err(error) => panic!("{error}"),
        }
    }

    fn platform_candidate(platform: &crate::PlatformCatalog, family: &str) -> FontCandidate {
        let mut candidate = None;
        let preflight = std::cell::Cell::new(0);
        platform
            .select(
                &FontQuery::new([family]),
                ExplicitFaces::new(&[], None),
                None,
                &crate::FontLimits::default(),
                &preflight,
                &NoopCheckpoint,
                &mut |selection, _| {
                    candidate.get_or_insert(selection.candidate);
                    Ok(None)
                },
            )
            .unwrap();
        candidate.unwrap()
    }

    fn prepare_platform(
        registry: &FontRegistry,
        candidate: FontCandidate,
        cluster: Option<ClusterQuery<'_>>,
    ) -> Result<Option<crate::FontMatch>, crate::Error> {
        registry.with_state(|state| {
            Ok(state
                .prepare_native(
                    registry.catalog(),
                    candidate,
                    &CandidateRequest::new(cluster, cluster.is_some()),
                    false,
                    &crate::MaterializeOptions::full_cached(),
                    &NoopCheckpoint,
                )?
                .map(|pending| state.publish(registry.catalog(), pending).selected))
        })
    }

    #[test]
    fn platform_snapshot_cannot_satisfy_an_older_scan_record() {
        with_fontconfig_directory(|root| {
            let path = root.join("font.ttc");
            let snapshot = |scalar| {
                collection(&[
                    font("Scan Platform First", 400, &[('a', 1)]),
                    font("Scan Platform Second", 400, &[(scalar, 1)]),
                ])
            };
            fs::write(&path, snapshot('A')).unwrap();
            let Some(platform) = platform() else {
                return;
            };
            let catalog = Catalog::builder()
                .with_platform(platform.clone())
                .with_system_scanner(SystemScanner::from_roots([root]))
                .build(&NoopCheckpoint)
                .unwrap();
            let recorded = catalog.faces().nth(1).unwrap();
            assert!(recorded.covers_scalar('A'));
            let newer = snapshot('B');
            fs::write(&path, &newer).unwrap();
            let registry = FontRegistry::new(catalog.clone());
            let selected = prepare_platform(
                &registry,
                platform_candidate(&platform, "Scan Platform Second"),
                None,
            )
            .unwrap()
            .unwrap();
            assert_eq!(selected.source, MatchSource::Platform);
            assert_eq!(selected.face.face_index(), 1);
            assert_eq!(selected.face.bytes(), newer);
            assert_ne!(Some(selected.face.face_key()), recorded.face_key());
            let stats = registry.stats();
            assert_eq!(
                registry
                    .admit(recorded, &NoopCheckpoint)
                    .unwrap_err()
                    .kind(),
                ErrorKind::SourceChanged
            );
            assert_eq!(registry.stats(), stats);
        });
    }

    #[test]
    fn native_provenance_distinguishes_canonical_explicit_path_from_equal_system_copy() {
        use std::os::unix::fs::symlink;

        with_fontconfig_directory(|root| {
            let bytes = font("Tide Provenance", 400, &[('a', 1)]);
            let system = root.join("system.ttf");
            let explicit_dir = root.parent().unwrap().join("explicit");
            fs::create_dir(&explicit_dir).unwrap();
            let explicit = explicit_dir.join("input.ttf");
            fs::write(&explicit, &bytes).unwrap();
            fs::write(&system, &bytes).unwrap();
            let alias = root.parent().unwrap().join("alias");
            symlink(&explicit_dir, &alias).unwrap();
            let Some(platform) = platform() else { return };
            let candidate = platform_candidate(&platform, "Tide Provenance");
            let FontCandidate::File {
                index, expected, ..
            } = candidate.clone()
            else {
                panic!("expected a native file");
            };
            let catalog = Catalog::builder()
                .with_platform(platform)
                .with_source(FontSource::File(explicit.clone()))
                .build(&NoopCheckpoint)
                .unwrap();
            let registry = FontRegistry::new(catalog.clone());
            let first = prepare_platform(
                &registry,
                FontCandidate::File {
                    path: alias.join("input.ttf"),
                    index,
                    expected,
                },
                None,
            )
            .unwrap()
            .unwrap();
            assert_eq!(first.source, MatchSource::Explicit);
            assert_eq!(first.face.provenance(), &FaceProvenance::File(explicit));
            assert_eq!(registry.stats().snapshot_files, 0);
            let second = prepare_platform(&registry, candidate, None)
                .unwrap()
                .unwrap();
            assert_eq!(second.source, MatchSource::Platform);
            assert_eq!(
                second.face.provenance(),
                &FaceProvenance::Platform {
                    service: "Fontconfig",
                    path: Some(system)
                },
            );
            assert_eq!(first.face.face_key(), second.face.face_key());
            assert!(Arc::ptr_eq(
                &first.face.data().shared_bytes(),
                &second.face.data().shared_bytes()
            ));
            assert_eq!(registry.stats().snapshot_files, 1);
            assert_eq!(registry.stats().resident_font_bytes, 2 * bytes.len());
            assert_eq!(registry.stats().unique_resident_font_bytes, bytes.len());
        });
    }

    #[test]
    fn native_candidate_checks_coverage_and_exclusions_before_admission_limits() {
        with_fontconfig_directory(|root| {
            let bytes = collection(&[
                font("Quota First", 400, &[('A', 1)]),
                font("Quota Second", 400, &[('B', 1)]),
            ]);
            fs::write(root.join("font.ttc"), &bytes).unwrap();
            let Some(platform) = platform() else { return };
            let first = platform_candidate(&platform, "Quota First");
            let second = platform_candidate(&platform, "Quota Second");
            let FontCandidate::File { path, expected, .. } = second.clone() else {
                panic!("expected a native file");
            };
            let initial = Catalog::builder()
                .with_source(bytes)
                .build(&NoopCheckpoint)
                .unwrap();
            let tried = [initial.initial_faces()[1].instance_key().clone()];
            let first_cmap =
                crate::catalog::cmap_table(&initial.initial_faces()[0].parser_face().unwrap())
                    .len();
            let cases = [
                (
                    false,
                    FontLimits {
                        max_faces: 1,
                        ..FontLimits::default()
                    },
                    ResourceKind::CollectionFaces,
                ),
                (
                    false,
                    FontLimits {
                        max_system_cmap_table_bytes: 0,
                        ..FontLimits::default()
                    },
                    ResourceKind::SystemCmapTableBytes,
                ),
                (
                    false,
                    FontLimits {
                        max_system_cmap_subtables: 0,
                        ..FontLimits::default()
                    },
                    ResourceKind::SystemCmapSubtables,
                ),
                (
                    true,
                    FontLimits {
                        max_faces: 2,
                        ..FontLimits::default()
                    },
                    ResourceKind::FontFaces,
                ),
                (
                    true,
                    FontLimits {
                        max_system_cmap_bytes: first_cmap,
                        ..FontLimits::default()
                    },
                    ResourceKind::SystemCmapBytes,
                ),
            ];
            for (warm, limits, resource) in cases {
                let builder = Catalog::builder()
                    .with_platform(platform.clone())
                    .with_limits(limits);
                let builder = if warm {
                    builder.with_source(font("Quota Caller", 400, &[]))
                } else {
                    builder
                };
                let registry = FontRegistry::new(builder.build(&NoopCheckpoint).unwrap());
                if warm {
                    prepare_platform(&registry, first.clone(), None)
                        .unwrap()
                        .unwrap();
                } else {
                    let missing = FontCandidate::File {
                        path: path.clone(),
                        index: 2,
                        expected: expected.clone(),
                    };
                    assert_eq!(
                        prepare_platform(&registry, missing, None)
                            .unwrap_err()
                            .kind(),
                        ErrorKind::InvalidSource
                    );
                }
                for cluster in [
                    ClusterQuery::new("Z"),
                    ClusterQuery {
                        excluded: &tried,
                        ..ClusterQuery::new("B")
                    },
                ] {
                    assert!(
                        prepare_platform(&registry, second.clone(), Some(cluster))
                            .unwrap()
                            .is_none(),
                        "{resource}"
                    );
                }
                assert_eq!(
                    prepare_platform(&registry, second.clone(), Some(ClusterQuery::new("B")))
                        .unwrap_err()
                        .resource_limit()
                        .unwrap()
                        .resource,
                    resource,
                );
                assert_eq!(registry.stats().snapshot_files, usize::from(warm));
            }
        });
    }
}

#[test]
fn scan_byte_and_resident_limits_are_independent_and_explicit_files_share_admission_budget() {
    let directory = TempDir::new();
    let bytes = font("Tide", 400, &[('a', 1)]);
    fs::write(directory.path().join("system.ttf"), &bytes).unwrap();
    let explicit = font("Caller", 400, &[('a', 1)]);
    let query = FontQuery::new(["Tide"]);
    let build = |limits| {
        builder(&directory)
            .with_source(FontSource::Bytes(explicit.clone()))
            .with_limits(limits)
            .build(&NoopCheckpoint)
    };
    let scan_error = build(FontLimits {
        max_system_scan_bytes: bytes.len() - 1,
        ..FontLimits::default()
    })
    .unwrap_err();
    assert_eq!(
        scan_error.resource_limit().unwrap().resource,
        ResourceKind::SystemScanBytes
    );
    for (limits, resource) in [
        (
            FontLimits {
                max_bytes: explicit.len() + bytes.len() - 1,
                ..FontLimits::default()
            },
            ResourceKind::ResidentBytes,
        ),
        (
            FontLimits {
                max_files: 1,
                ..FontLimits::default()
            },
            ResourceKind::SystemSnapshotFiles,
        ),
        (
            FontLimits {
                max_faces: 1,
                ..FontLimits::default()
            },
            ResourceKind::FontFaces,
        ),
    ] {
        let registry = FontRegistry::new(build(limits).unwrap());
        assert_eq!(
            registry
                .resolve(&query, &NoopCheckpoint)
                .unwrap_err()
                .resource_limit()
                .unwrap()
                .resource,
            resource
        );
        assert_eq!(registry.stats().snapshot_files, 0);
        assert_eq!(registry.resident_font_bytes(), explicit.len());
    }
}

#[test]
fn scan_limit_and_discovery_abort_happen_before_second_file_admission() {
    let directory = TempDir::new();
    let bytes = font("Tide", 400, &[]);
    fs::write(directory.path().join("a.ttf"), &bytes).unwrap();
    fs::write(directory.path().join("b.ttf"), &bytes).unwrap();
    let error = builder(&directory)
        .with_limits(FontLimits {
            max_system_files: 1,
            ..FontLimits::default()
        })
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        error.resource_limit(),
        Some(&LimitExceeded {
            resource: ResourceKind::SystemFiles,
            actual: 2,
            limit: 1
        })
    );
    let checks = Cell::new(0);
    let control = CheckpointFn::new(|stage| {
        if stage == Stage::Discovery {
            checks.set(checks.get() + 1);
            if checks.get() == 3 {
                return Err(Abort::DeadlineExceeded);
            }
        }
        Ok(())
    });
    assert_eq!(
        builder(&directory).build(&control).unwrap_err().kind(),
        ErrorKind::DeadlineExceeded
    );
}

#[test]
fn missing_coverage_never_acquires_a_source_and_failed_pinning_is_atomic() {
    let directory = TempDir::new();
    let path = directory.path().join("a.ttf");
    fs::write(&path, font("Tide", 400, &[('a', 1)])).unwrap();
    let registry = FontRegistry::new(
        builder(&directory)
            .with_limits(FontLimits {
                max_selection_entries: 0,
                ..FontLimits::default()
            })
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    assert_eq!(
        registry
            .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
            .unwrap_err()
            .resource_limit()
            .unwrap()
            .resource,
        ResourceKind::SelectionEntries
    );
    assert_eq!(registry.fork_snapshot().unwrap().resident_font_bytes(), 0);
    fs::remove_file(path).unwrap();
    assert!(
        registry
            .resolve_fallback(&ClusterQuery::new("Z"), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().snapshot_files, 0);
}

#[test]
fn abort_at_pinning_leaves_no_admission_in_the_snapshot() {
    let directory = TempDir::new();
    let path = directory.path().join("font.ttf");
    let bytes = font("Tide", 400, &[('a', 1)]);
    fs::write(&path, &bytes).unwrap();
    let registry = FontRegistry::new(builder(&directory).build(&NoopCheckpoint).unwrap());
    let original = registry.stats();
    let query = FontQuery::new(["Tide"]);
    let started_load = Cell::new(false);
    let control = CheckpointFn::new(|stage| match stage {
        Stage::Load => {
            started_load.set(true);
            Ok(())
        }
        Stage::Query if started_load.get() => Err(Abort::Host(Box::new(super::HostStop(42)))),
        _ => Ok(()),
    });
    let error = registry.resolve(&query, &control).unwrap_err();
    let crate::Error::Aborted(Abort::Host(reason)) = error else {
        panic!("expected the host error at the selection gate");
    };
    assert_eq!(reason.downcast::<super::HostStop>().unwrap().0, 42);
    assert_eq!(registry.stats(), original);
    let fork = registry.fork_snapshot().unwrap();
    assert_eq!(fork.stats(), original);
    fs::write(&path, font("Tide", 400, &[('b', 1)])).unwrap();
    assert_eq!(
        fork.resolve(&query, &NoopCheckpoint).unwrap_err().kind(),
        ErrorKind::SourceChanged
    );
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        registry
            .resolve(&query, &NoopCheckpoint)
            .unwrap()
            .unwrap()
            .face
            .bytes(),
        bytes
    );
}

#[test]
fn equal_content_from_distinct_sources_keeps_both_source_charges() {
    let first_root = TempDir::new();
    let second_root = TempDir::new();
    let bytes = font("Tide", 400, &[('a', 1)]);
    for root in [&first_root, &second_root] {
        fs::write(root.path().join("font.ttf"), &bytes).unwrap();
    }
    let first_catalog = builder(&first_root).build(&NoopCheckpoint).unwrap();
    let second_catalog = builder(&second_root).build(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(first_catalog.clone());
    let first = registry
        .admit(first_catalog.faces().next().unwrap(), &NoopCheckpoint)
        .unwrap();
    // The scan deduplicates equal content within one index. Exercise a distinct
    // source record here, as the native file providers can offer the same bytes.
    let second = second_catalog.faces().next().unwrap().scanned().unwrap();
    let second = registry
        .with_state(|state| {
            let pending = state
                .prepare_scanned(
                    &first_catalog,
                    second,
                    &CandidateRequest::new(None, false),
                    false,
                    &crate::MaterializeOptions::full_cached(),
                    &NoopCheckpoint,
                )?
                .unwrap();
            Ok(state.publish(&first_catalog, pending).selected.face)
        })
        .unwrap();
    assert_eq!(first.face_key(), second.face_key());
    assert_ne!(first.provenance(), second.provenance());
    assert!(Arc::ptr_eq(
        &first.data().shared_bytes(),
        &second.data().shared_bytes()
    ));
    let stats = registry.fork_snapshot().unwrap().stats();
    assert_eq!(stats.resident_font_bytes, 2 * bytes.len());
    assert_eq!(stats.unique_resident_font_bytes, bytes.len());
    assert_eq!(stats.snapshot_files, 2);
    assert_eq!(stats.admitted_faces, 2);
}

#[test]
fn explicit_face_precedes_equal_system_descriptor() {
    let directory = TempDir::new();
    let duplicate = font("Tide", 400, &[('b', 1)]);
    fs::write(directory.path().join("font.ttf"), &duplicate).unwrap();
    let explicit = font("Tide", 400, &[('a', 1)]);
    let catalog = builder(&directory)
        .with_source(explicit.clone())
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.stats().system_files, 1);
    assert_eq!(catalog.stats().system_scan_bytes, duplicate.len());
    assert_eq!(catalog.face_count(), 1);
    let registry = FontRegistry::new(catalog.clone());
    let matched = registry
        .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(matched.source, MatchSource::Explicit);
    assert_eq!(matched.face.bytes(), explicit);
    assert_eq!(registry.stats().snapshot_files, 0);
}

#[test]
fn scanned_provenance_follows_the_path_not_the_blob() {
    let explicit_root = TempDir::new();
    let system_root = TempDir::new();
    let bytes = font("Tide", 400, &[('a', 1)]);
    let explicit = explicit_root.path().join("explicit.ttf");
    let system = system_root.path().join("system.ttf");
    fs::write(&explicit, &bytes).unwrap();
    fs::write(&system, &bytes).unwrap();
    let catalog = Catalog::builder()
        .with_source(FontSource::File(explicit.clone()))
        .with_system_scanner(SystemScanner::from_roots([system_root.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog.clone());
    let first = &catalog.initial_faces()[0];
    for (path, source) in [
        (explicit, MatchSource::Explicit),
        (system, MatchSource::SystemScan),
    ] {
        let path = path.canonicalize().unwrap();
        let scan = Catalog::builder()
            .with_system_scanner(SystemScanner::from_roots([path.parent().unwrap()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let record = scan.faces().next().unwrap().scanned().unwrap();
        let matched = registry
            .with_state(|state| {
                let pending = state
                    .prepare_scanned(
                        &catalog,
                        record,
                        &CandidateRequest::new(None, false),
                        false,
                        &crate::MaterializeOptions::full_cached(),
                        &NoopCheckpoint,
                    )?
                    .unwrap();
                Ok(state.publish(&catalog, pending).selected)
            })
            .unwrap();
        assert_eq!(matched.source, source);
        if source == MatchSource::Explicit {
            assert!(matches!(matched.face.provenance(), FaceProvenance::File(_)));
            assert_eq!(registry.stats().snapshot_files, 0);
            assert_eq!(registry.admitted_face_count(), 1);
        } else {
            assert_eq!(matched.face.provenance(), &FaceProvenance::SystemScan(path));
        }
        assert_eq!(matched.face.face_key(), first.face_key());
        assert!(Arc::ptr_eq(
            &matched.face.data().shared_bytes(),
            &first.data().shared_bytes()
        ));
    }
    assert_eq!(registry.stats().snapshot_files, 1);
    assert_eq!(registry.stats().resident_font_bytes, 2 * bytes.len());
    assert_eq!(registry.stats().unique_resident_font_bytes, bytes.len());
}

#[cfg(feature = "cluster-fallback")]
#[test]
fn scanned_symbol_faces_use_cluster_policy_but_last_resort_never_does() {
    use crate::{
        FontClassification, TextDirection,
        test_font::{sfnt, tables},
    };

    let directory = TempDir::new();
    let mut symbolic = tables("Pictorial", 400, &[('A', 1), ('✓', 1)]);
    for (tag, table) in &mut symbolic {
        if tag == b"OS/2" {
            table[30] = 12;
        }
    }
    let mut legacy = tables("Arabic Symbol", 400, &[('\u{f141}', 1)]);
    for (tag, table) in &mut legacy {
        if tag == b"OS/2" {
            table[62] = 0xb2;
        } else if tag == b"cmap" {
            table[6..8].fill(0);
        }
    }
    let mut last_resort = tables("Placeholder", 400, &[('A', 1), ('✓', 1), ('ا', 1)]);
    for (tag, table) in &mut last_resort {
        if tag == b"head" {
            table[16] |= 0x40;
        }
    }
    for (name, tables) in [
        ("a.ttf", last_resort),
        ("b.ttf", symbolic),
        ("c.ttf", legacy),
    ] {
        fs::write(directory.path().join(name), sfnt(&tables)).unwrap();
    }
    let registry = FontRegistry::new(builder(&directory).build(&NoopCheckpoint).unwrap());
    assert!(
        registry
            .resolve_fallback(&ClusterQuery::new("A"), &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().snapshot_files, 0);
    for (text, direction, classification) in [
        (
            "✓",
            TextDirection::LeftToRight,
            FontClassification::Symbolic,
        ),
        (
            "ا",
            TextDirection::RightToLeft,
            FontClassification::SymbolEncoding,
        ),
    ] {
        let matched = registry
            .resolve_fallback(
                &ClusterQuery {
                    direction,
                    ..ClusterQuery::new(text)
                },
                &NoopCheckpoint,
            )
            .unwrap()
            .unwrap();
        assert_eq!(matched.source, MatchSource::SystemScan);
        assert_eq!(matched.face.metadata().classification, classification);
    }
    assert_eq!(registry.stats().snapshot_files, 2);
}

#[cfg(unix)]
#[test]
fn scan_follows_root_alias_but_rejects_a_replaced_canonical_ancestor() {
    use std::os::unix::fs::symlink;
    let directory = TempDir::new();
    let root = directory.path().join("real");
    let alias = directory.path().join("alias");
    let moved = directory.path().join("moved");
    let missing = directory.path().join("missing");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("font.otf"), font("Tide", 400, &[('a', 1)])).unwrap();
    symlink(&root, &alias).unwrap();
    let catalog = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([missing, alias]))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.face_count(), 1);
    fs::rename(&root, &moved).unwrap();
    symlink(&moved, &root).unwrap();
    let registry = FontRegistry::new(catalog.clone());
    let error = registry
        .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged);
}

#[test]
fn lazy_hashing_scanner_skips_outline_bytes_and_hashes_lazily_on_first_hit() {
    use crate::test_font::{collection, sfnt, tables};

    let directory = TempDir::new();
    let mut big_tables = tables("LazyBig", 400, &[('A', 1), ('中', 2)]);
    // Attach a 1 MiB dummy outline table to simulate a large CJK font.
    big_tables.push((*b"glyf", vec![0u8; 1024 * 1024]));
    let big_bytes = sfnt(&big_tables);
    let big_path = directory.path().join("lazy-big.ttf");
    fs::write(&big_path, &big_bytes).unwrap();

    let ttc_bytes = collection(&[
        font("LazyTtcFirst", 400, &[('B', 1)]),
        font("LazyTtcSecond", 700, &[('C', 1)]),
    ]);
    fs::write(directory.path().join("lazy.ttc"), &ttc_bytes).unwrap();

    // Limit scan reads to 64 KiB — far below the 1 MiB file — proving outlines are skipped.
    let limits = FontLimits {
        max_system_scan_bytes: 64 * 1024,
        ..FontLimits::default()
    };
    let catalog = Catalog::builder()
        .with_limits(limits)
        .with_system_scanner(SystemScanner::from_roots([directory.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap();

    assert_eq!(catalog.stats().scanned_faces, 3);
    assert!(
        catalog.stats().system_scan_bytes < 16 * 1024,
        "lazy scan read {} bytes, expected < 16 KiB",
        catalog.stats().system_scan_bytes
    );
    let lazy_big = catalog.faces_by_family("LazyBig").next().unwrap();
    assert!(!lazy_big.has_full_digest());
    assert_eq!(lazy_big.face_key(), None);
    assert_eq!(lazy_big.face_index(), 0);
    assert!(lazy_big.covers_scalar('中'));

    let registry = FontRegistry::new(catalog.clone());
    let matched = registry
        .resolve(&FontQuery::new(["LazyBig"]), &NoopCheckpoint)
        .unwrap()
        .expect("LazyBig resolves");
    assert_eq!(matched.source, MatchSource::SystemScan);
    assert!(lazy_big.has_full_digest());
    assert_eq!(lazy_big.face_key(), Some(matched.face.face_key()));
    assert_eq!(matched.face.bytes().len(), big_bytes.len());

    let ttc_second = registry
        .resolve(&FontQuery::new(["LazyTtcSecond"]), &NoopCheckpoint)
        .unwrap()
        .expect("LazyTtcSecond resolves");
    assert_eq!(ttc_second.face.face_index(), 1);
    assert_eq!(ttc_second.face.bytes(), ttc_bytes);
}

#[test]
fn lazy_hashing_scanner_detects_disk_modification_on_first_hit() {
    let directory = TempDir::new();
    let path = directory.path().join("mutable.ttf");
    fs::write(&path, font("MutableLazy", 400, &[('A', 1)])).unwrap();

    let catalog = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([directory.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap();
    let face = catalog.faces_by_family("MutableLazy").next().unwrap();
    assert!(!face.has_full_digest());

    // Mutate file content on disk before first admission.
    fs::write(&path, font("MutableLazy", 400, &[('B', 1)])).unwrap();

    let registry = FontRegistry::new(catalog.clone());
    let err = registry
        .resolve(&FontQuery::new(["MutableLazy"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::SourceChanged);
    assert!(!face.has_full_digest());
}

#[test]
fn catalog_faces_by_family_indexes_localized_aliases() {
    use crate::sfnt::name_id;
    use crate::test_font::{names, put_u16, sfnt, tables};

    let mut raw_tables = tables("SimSun", 400, &[('中', 1)]);
    for (tag, data) in &mut raw_tables {
        if tag == b"name" {
            let mut table = names(&[
                (name_id::TYPOGRAPHIC_FAMILY, "SimSun"),
                (name_id::FAMILY, "SimSun"),
                (name_id::FAMILY, "宋体"),
                (name_id::POST_SCRIPT_NAME, "SimSun"),
            ]);
            put_u16(&mut table, 6 + 2 * 12 + 4, 0x0804);
            *data = table;
        }
    }
    let catalog = Catalog::builder()
        .with_source(sfnt(&raw_tables))
        .build(&NoopCheckpoint)
        .unwrap();

    assert_eq!(catalog.faces_by_family("SimSun").len(), 1);
    assert_eq!(catalog.faces_by_family("simsun").len(), 1);
    assert_eq!(catalog.faces_by_family("宋体").len(), 1);
    assert_eq!(catalog.faces_by_family("Missing").len(), 0);

    let registry = FontRegistry::new(catalog.clone());
    let matched = registry
        .resolve(&FontQuery::new(["宋体"]), &NoopCheckpoint)
        .unwrap()
        .expect("resolves localized family alias");
    assert_eq!(matched.face.metadata().family(), Some("SimSun"));
}

#[test]
fn lazy_hashing_matches_eager_metadata_for_post_v2_and_detects_os2_tampering() {
    use crate::test_font::{put_u16, put_u32, sfnt, tables};

    let directory = TempDir::new();
    let mut raw_tables = tables("PostV2MonoItalic", 400, &[('A', 1), ('B', 2)]);
    // Build a valid `post` version 2.0 table with italicAngle = -12.0 and isFixedPitch = 1,
    // plus glyph-name index payload beyond 32 bytes.
    let mut post_v2 = vec![0u8; 32 + 2 + 3 * 2];
    put_u32(&mut post_v2, 0, 0x0002_0000); // version 2.0
    put_u32(&mut post_v2, 4, (-12i32 * 65536) as u32); // italicAngle = -12.0
    put_u32(&mut post_v2, 12, 1); // isFixedPitch = 1
    put_u16(&mut post_v2, 32, 3); // numGlyphs = 3
    put_u16(&mut post_v2, 34, 0); // .notdef
    put_u16(&mut post_v2, 36, 36); // 'A'
    put_u16(&mut post_v2, 38, 37); // 'B'
    if let Some((_, data)) = raw_tables.iter_mut().find(|(tag, _)| tag == b"post") {
        *data = post_v2;
    } else {
        raw_tables.push((*b"post", post_v2));
    }

    let original = sfnt(&raw_tables);
    let path = directory.path().join("post-v2.ttf");
    fs::write(&path, &original).unwrap();

    let eager = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([directory.path()]))
        .build(&NoopCheckpoint)
        .unwrap();
    let lazy = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([directory.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap();

    let eager_face = eager.faces_by_family("PostV2MonoItalic").next().unwrap();
    let lazy_face = lazy.faces_by_family("PostV2MonoItalic").next().unwrap();
    assert_eq!(eager_face.metadata(), lazy_face.metadata());
    assert!(lazy_face.metadata().monospaced);
    assert_eq!(lazy_face.metadata().style, crate::FontStyle::Italic);
    assert!(eager_face.face_key().is_some());
    assert_eq!(lazy_face.face_key(), None);

    // Mutate only OS/2 usWeightClass (same length, same head/name/cmap) and verify first hit
    // rejects the tampered file as SourceChanged.
    let mut mutated_tables = raw_tables;
    for (tag, data) in &mut mutated_tables {
        if tag == b"OS/2" {
            put_u16(data, 4, 700);
        }
    }
    let mutated = sfnt(&mutated_tables);
    assert_eq!(mutated.len(), original.len());
    fs::write(&path, &mutated).unwrap();

    let registry = FontRegistry::new(lazy);
    let err = registry
        .resolve(&FontQuery::new(["PostV2MonoItalic"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::SourceChanged);
}

#[test]
fn lazy_hashing_enforces_cmap_budget_before_retaining_all_ttc_members() {
    use crate::test_font::collection;

    let directory = TempDir::new();
    let members: Vec<Vec<u8>> = (0..8)
        .map(|i| font(&format!("BudgetTtc{i}"), 400, &[('A', 1), ('B', 2)]))
        .collect();
    fs::write(directory.path().join("budget.ttc"), collection(&members)).unwrap();

    let limits = FontLimits {
        max_system_cmap_bytes: 128,
        ..FontLimits::default()
    };
    let err = Catalog::builder()
        .with_limits(limits)
        .with_system_scanner(SystemScanner::from_roots([directory.path()]).with_lazy_hashing(true))
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::LimitExceeded);
}
