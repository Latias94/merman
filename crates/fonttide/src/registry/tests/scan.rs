use std::{cell::Cell, fs, sync::Arc};

use crate::registry::CandidateRequest;
use crate::{
    Abort, Catalog, CatalogBuilder, CheckpointFn, ClusterQuery, ErrorKind, FontLimits, FontQuery,
    FontRegistry, FontSource, LimitExceeded, MatchSource, NoopCheckpoint, ResourceKind, Stage,
    SystemScanner,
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
    let second = {
        let mut state = registry.lock().unwrap();
        let pending = state
            .prepare_scanned(
                &first_catalog,
                second,
                &CandidateRequest::new(None, false),
                false,
                &NoopCheckpoint,
            )
            .unwrap()
            .unwrap();
        state.publish(pending).selected.face
    };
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
    let registry = FontRegistry::new(catalog);
    let matched = registry
        .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(matched.source, MatchSource::Explicit);
    assert_eq!(matched.face.bytes(), explicit);
    assert_eq!(registry.stats().snapshot_files, 0);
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
    let registry = FontRegistry::new(catalog);
    let error = registry
        .resolve(&FontQuery::new(["Tide"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SourceChanged);
}
