use std::{cell::Cell, fs};

use crate::{
    Abort, Catalog, CheckpointFn, ErrorKind, FontLimits, FontSource, LimitExceeded, NoopCheckpoint,
    ResourceKind, Stage,
    test_font::{TempDir, font},
};

#[test]
fn directory_walk_orders_files_filters_extensions_and_limits_all_entries() {
    let directory = TempDir::new();
    for (filename, family) in [("b.TTF", "B"), ("a.ttf", "A"), ("c.woff", "C")] {
        fs::write(directory.path().join(filename), font(family, 400, &[])).unwrap();
    }
    let builder = || Catalog::builder().with_source(FontSource::Directory(directory.path().into()));
    let catalog = builder().build(&NoopCheckpoint).unwrap();
    let families: Vec<_> = catalog
        .faces()
        .map(|face| face.metadata().family().unwrap())
        .collect();
    assert_eq!(families, ["A", "B"]);
    let error = builder()
        .with_limits(FontLimits {
            max_directory_entries: 2,
            ..FontLimits::default()
        })
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        error.resource_limit(),
        Some(&LimitExceeded {
            resource: ResourceKind::DirectoryEntries,
            actual: 3,
            limit: 2
        })
    );
    fs::create_dir(directory.path().join("child")).unwrap();
    let error = builder()
        .with_limits(FontLimits {
            max_directory_depth: 0,
            ..FontLimits::default()
        })
        .build(&NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        error.resource_limit().unwrap().resource,
        ResourceKind::DirectoryDepth
    );
}

#[cfg(unix)]
#[test]
fn directory_alias_is_resolved_but_discovered_symlinks_and_explicit_leaf_aliases_are_skipped_or_rejected()
 {
    use std::os::unix::fs::symlink;
    let directory = TempDir::new();
    let root = directory.path().join("root");
    fs::create_dir(&root).unwrap();
    let alias = directory.path().join("alias");
    symlink(&root, &alias).unwrap();
    fs::write(
        directory.path().join("outside.ttf"),
        font("Outside", 400, &[]),
    )
    .unwrap();
    fs::write(root.join("inside.ttf"), font("Inside", 400, &[])).unwrap();
    let discovered = root.join("excluded.ttf");
    symlink(directory.path().join("outside.ttf"), &discovered).unwrap();
    symlink(&root, root.join("cycle")).unwrap();
    let catalog = Catalog::builder()
        .with_source(FontSource::Directory(alias))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.face_count(), 1);
    assert_eq!(
        catalog.initial_faces()[0].metadata().family(),
        Some("Inside")
    );
    assert_eq!(
        Catalog::builder()
            .with_source(FontSource::File(discovered))
            .build(&NoopCheckpoint)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidSource
    );
}

#[test]
fn reads_are_checkpointed_between_64k_chunks() {
    use crate::budget::FontByteBudget;
    use crate::source::read_bounded_file;
    let directory = TempDir::new();
    let path = directory.path().join("large.ttf");
    let total = 3 * 64 * 1024;
    fs::write(&path, vec![7; total]).unwrap();
    let checkpoints = Cell::new(0);
    let control = CheckpointFn::new(|stage| {
        assert_eq!(stage, Stage::Load);
        checkpoints.set(checkpoints.get() + 1);
        if checkpoints.get() == 3 {
            Err(Abort::DeadlineExceeded)
        } else {
            Ok(())
        }
    });
    let mut file = fs::File::open(&path).unwrap();
    let mut bytes = Vec::new();
    let error = read_bounded_file(
        &path,
        &mut file,
        total as u64,
        FontByteBudget::new(ResourceKind::FontBytes, 0, total),
        &control,
        Stage::Load,
        &mut bytes,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DeadlineExceeded);
    assert_eq!(bytes.len(), 64 * 1024);
}

#[test]
fn repeated_file_is_rejected_if_replaced_between_reads() {
    let directory = TempDir::new();
    let path = directory.path().join("font.ttf");
    fs::write(&path, font("First", 400, &[])).unwrap();
    let paths = (0..2).map(|index| {
        if index == 1 {
            fs::write(&path, font("Replacement", 400, &[])).unwrap();
        }
        FontSource::File(path.clone())
    });
    let result = Catalog::builder().build_with_sources(paths, &NoopCheckpoint);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::SourceChanged);
}

#[test]
fn unused_explicit_file_is_not_retained_without_snapshot_reuse() {
    let directory = TempDir::new();
    let path = directory.path().join("shadowed.ttf");
    let initial = font("Tide", 400, &[('a', 1)]);
    let shadowed = font("Tide", 400, &[('b', 1)]);
    fs::write(&path, &shadowed).unwrap();
    let resident = initial.len();
    let catalog = Catalog::builder()
        .with_source(initial)
        .with_source(FontSource::File(path))
        .build(&NoopCheckpoint)
        .unwrap();
    assert_eq!(catalog.stats().initial_resident_bytes, resident);
    assert_eq!(catalog.stats().input_bytes, resident + shadowed.len());
    assert_eq!(catalog.0.blobs.len(), 1);
}

#[cfg(unix)]
#[test]
fn opened_fifo_is_rejected_without_waiting_for_a_writer() {
    let directory = TempDir::new();
    let path = directory.path().join("replaced.ttf");
    let Ok(status) = std::process::Command::new("mkfifo").arg(&path).status() else {
        return;
    };
    assert!(status.success());
    assert_eq!(
        crate::source::open_font_file(&path).unwrap_err().kind(),
        ErrorKind::InvalidSource
    );
}
