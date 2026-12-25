use super::*;
use crate::{
    NoopCheckpoint as Control,
    test_font::{put_u16, put_u32, sfnt, tables},
};

fn rebuild(bytes: &[u8], filter: TableSnapshotFilter) -> Result<Vec<u8>, Error> {
    let data = FontData::new(bytes.to_vec(), [0; 32]);
    let face = LocatedFace::new(
        FaceInfo {
            metadata: Arc::new(FaceMetadata {
                families: Vec::new(),
                post_script_name: None,
                weight: Default::default(),
                stretch: Default::default(),
                style: Default::default(),
                classification: Default::default(),
                color_tables: Default::default(),
                monospaced: false,
                variation_axes: Vec::new(),
            }),
            provenance: FaceProvenance::Memory,
            variations: Vec::new(),
            scale: 1.0,
        },
        0,
        None,
        MatchSource::Explicit,
        LocatedSource::Memory(data),
        Arc::default(),
        Arc::default(),
    );
    face.build(
        &filter,
        BitmapStrikeFilter::All,
        FontByteBudget::new(ResourceKind::ResidentBytes, 0, usize::MAX),
        &Control,
    )
}

#[test]
fn malformed_directories_fail_and_unsorted_tables_are_canonical() {
    let source = tables("Test", 400, &[('A', 1)]);
    let mut bytes = sfnt(&source);
    let (first, rest) = bytes[12..].split_at_mut(16);
    first.swap_with_slice(&mut rest[..16]);
    let output = rebuild(&bytes, TableSnapshotFilter::All).unwrap();
    assert_eq!(output.capacity(), output.len());
    validate_output(&output).unwrap();
    let raw = RawFace::parse(&output, 0).unwrap();
    assert!(
        raw.table_records()
            .windows(2)
            .all(|pair| pair[0].tag() < pair[1].tag())
    );
    for (field, value) in [(20, u32::MAX), (24, u32::MAX), (20, bytes.len() as u32)] {
        let mut bad = bytes.clone();
        put_u32(&mut bad, field, value);
        assert!(rebuild(&bad, TableSnapshotFilter::MetricsAndShaping).is_err());
    }
    let mut duplicate = bytes.clone();
    duplicate.copy_within(12..16, 28);
    assert!(rebuild(&duplicate, TableSnapshotFilter::All).is_err());
    put_u16(&mut bytes, 4, 4096);
    assert!(rebuild(&bytes, TableSnapshotFilter::All).is_err());
    for missing in REQUIRED.into_iter().chain([*b"glyf", *b"loca"]) {
        let mut broken = source.clone();
        broken.retain(|(tag, _)| *tag != missing);
        let bytes = sfnt(&broken);
        assert!(rebuild(&bytes, TableSnapshotFilter::All).is_err());
        assert_eq!(
            rebuild(&bytes, TableSnapshotFilter::SkipOutlines).is_ok(),
            !REQUIRED.contains(&missing)
        );
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
mod disk {
    use super::*;
    use crate::{
        Abort, Catalog, CheckpointFn, FontQuery, FontRegistry, FontSource,
        MaterializeOptions as Options,
        test_font::{TempDir, collection, font},
    };
    use std::{cell::Cell, fs};

    fn traced<T>(run: impl FnOnce() -> T) -> (T, Vec<std::ops::Range<u64>>) {
        READS.set(Some(Vec::new()));
        let value = run();
        (value, READS.take().unwrap())
    }

    #[test]
    fn disk_directory_rejects_invalid_records_before_fetching_payload() {
        let bytes = font("Tide", 400, &[('A', 1)]);
        let directory_end = 12 + 16 * usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let parse = |bytes: &[u8]| {
            file_directory(
                |offset, dest| {
                    let start = offset as usize;
                    assert!(start + dest.len() <= directory_end);
                    dest.copy_from_slice(&bytes[start..start + dest.len()]);
                    Ok(())
                },
                Path::new("test.ttf"),
                bytes.len() as u64,
                0,
                #[cfg(feature = "system-scan")]
                None,
            )
        };
        assert!(parse(&bytes).is_ok());
        for (field, value) in [(20, u32::MAX), (24, u32::MAX), (20, bytes.len() as u32)] {
            let mut bad = bytes.clone();
            put_u32(&mut bad, field, value);
            assert!(parse(&bad).is_err());
        }
        let mut duplicate = bytes.clone();
        duplicate.copy_within(12..16, 28);
        assert!(parse(&duplicate).is_err());
        let mut excess = bytes;
        put_u16(&mut excess, 4, 4096);
        assert!(parse(&excess).is_err());
    }

    #[test]
    fn filtered_reads_skip_sentinels_and_reject_over_budget_before_payload() {
        let dir = TempDir::new();
        let path = dir.path().join("test.ttc");
        let mut source = tables("Tide", 400, &[('A', 1)]);
        source.retain(|(tag, _)| tag != b"glyf");
        let forbidden = [*b"glyf", *b"CFF ", *b"gvar", *b"sbix", *b"CBDT"];
        for tag in forbidden {
            source.push((tag, vec![0xbd; 1024 * 1024]));
        }
        let bytes = collection(&[font("Other", 400, &[('B', 1)]), sfnt(&source)]);
        fs::write(&path, &bytes).unwrap();
        let raw = RawFace::parse(&bytes, 1).unwrap();
        let ranges: Vec<_> = raw
            .table_records()
            .iter()
            .filter(|record| forbidden.contains(&record.tag().to_be_bytes()))
            .map(|record| u64::from(record.offset())..u64::from(record.offset() + record.length()))
            .collect();
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::File(path.clone()))
                .build(&Control)
                .unwrap(),
        );
        let before = registry.stats();
        let (mut variants, reads) =
            traced(|| registry.locate_family_faces("Tide", &Control).unwrap());
        assert!(reads.is_empty());
        let face = variants.pop().unwrap();
        assert_eq!(face.face_index(), 1);
        let (_, coverage_reads) = traced(|| {
            assert!(face.covers_scalar('A', &Control).unwrap());
            assert!(face.covers_cluster("AA", &Control).unwrap());
        });
        assert!(coverage_reads.is_empty());
        let (small, reads) = traced(|| {
            registry
                .materialize(&face, &Options::metrics_and_shaping_uncached(), &Control)
                .unwrap()
        });
        assert!(small.as_ref().len() * 100 < bytes.len());
        assert!(!reads.is_empty());
        assert!(reads.iter().all(|read| {
            ranges
                .iter()
                .all(|range| read.end <= range.start || read.start >= range.end)
        }));
        assert!(
            traced(|| face.covers_scalar('A', &Control).unwrap())
                .1
                .is_empty()
        );
        assert_eq!(registry.stats(), before);
        registry.set_resident_byte_limit(small.as_ref().len() - 1);
        let (error, reads) = traced(|| {
            registry
                .materialize(&face, &Options::metrics_and_shaping_uncached(), &Control)
                .unwrap_err()
        });
        assert_eq!(
            error.resource_limit().unwrap().resource,
            ResourceKind::ResidentBytes
        );
        assert_eq!(
            reads
                .iter()
                .map(|range| range.end - range.start)
                .sum::<u64>(),
            12 + 4 + 12 + 16 * raw.table_records().len() as u64
        );
        assert_eq!(registry.stats(), before);
    }

    #[test]
    fn cancellation_and_replacement_during_streaming_are_atomic() {
        let dir = TempDir::new();
        let path = dir.path().join("test.ttf");
        let mut source = tables("Tide", 400, &[('A', 1)]);
        source.push((*b"TIDE", vec![42; 196608]));
        let bytes = sfnt(&source);
        fs::write(&path, &bytes).unwrap();
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::File(path.clone()))
                .build(&Control)
                .unwrap(),
        );
        let before = registry.stats();
        let face = registry
            .locate(&FontQuery::new(["Tide"]), &Control)
            .unwrap()
            .unwrap();
        for n in [1, 4, 9] {
            let count = Cell::new(0);
            let stop = CheckpointFn::new(|stage| {
                if stage == Stage::Load {
                    count.set(count.get() + 1);
                    if count.get() == n {
                        return Err(Abort::Cancelled);
                    }
                }
                Ok(())
            });
            assert!(matches!(
                registry.materialize(&face, &Options::default(), &stop),
                Err(Error::Aborted(_))
            ));
            assert_eq!(registry.stats(), before);
        }
        let stop_mid_table = CheckpointFn::new(|stage| {
            if stage == Stage::Load
                && READS.with_borrow(|reads| {
                    reads
                        .as_ref()
                        .is_some_and(|ranges| ranges.iter().any(|r| r.end - r.start == 65536))
                })
            {
                return Err(Abort::Cancelled);
            }
            Ok(())
        });
        let (result, reads) =
            traced(|| registry.materialize(&face, &Options::default(), &stop_mid_table));
        assert!(matches!(result, Err(Error::Aborted(Abort::Cancelled))));
        assert!(reads.iter().all(|r| r.end - r.start <= 65536));
        assert_eq!(registry.stats(), before);
        let changed = Cell::new(false);
        let replace = CheckpointFn::new(|stage| {
            if stage == Stage::Repackage && !changed.replace(true) {
                let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.set_len(bytes.len() as u64 + 4).unwrap();
            }
            Ok(())
        });
        assert!(matches!(
            registry.materialize(&face, &Options::default(), &replace),
            Err(Error::SourceChanged { .. })
        ));
        assert!(matches!(
            registry.materialize(&face, &Options::full_uncached(), &Control),
            Err(Error::SourceChanged { .. })
        ));
        assert_eq!(registry.stats(), before);
    }

    #[cfg(feature = "system-scan")]
    #[test]
    fn scanned_coverage_and_cache_invalidation() {
        let dir = TempDir::new();
        let path = dir.path().join("test.ttf");
        fs::write(&path, font("Tide", 400, &[('A', 1)])).unwrap();
        let scanner = crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true);
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_system_scanner(scanner)
                .build(&Control)
                .unwrap(),
        );
        let query = FontQuery::new(["Tide"]);
        let before = registry.stats();
        let (face, reads) = traced(|| {
            let face = registry.locate(&query, &Control).unwrap().unwrap();
            assert!(face.covers_scalar('A', &Control).unwrap());
            assert!(face.covers_cluster("A", &Control).unwrap());
            face
        });
        assert!(reads.is_empty());
        assert_eq!(before, registry.stats());
        assert_eq!(before.resident_font_bytes, 0);
        assert_eq!(face.face_key(), None);
        let options = Options::metrics_and_shaping_cached();
        let held = registry.materialize(&face, &options, &Control).unwrap();
        assert_eq!(registry.resident_font_bytes(), held.as_ref().len());
        assert!(registry.invalidate_path(&path).unwrap());
        assert_eq!(registry.stats(), before);
        let current = registry.locate(&query, &Control).unwrap().unwrap();
        registry.materialize(&current, &options, &Control).unwrap();
        fs::write(&path, font("Tide New", 700, &[('B', 2)])).unwrap();
        assert!(matches!(
            registry.materialize(&current, &options, &Control),
            Err(Error::SourceChanged { .. })
        ));
        let refreshed = registry.refresh_path(&path, &Control).unwrap();
        assert_eq!(refreshed.resident_font_bytes(), 0);
        assert!(matches!(
            refreshed.materialize(&current, &options, &Control),
            Err(Error::SourceChanged { .. })
        ));
        let new = refreshed
            .locate(&FontQuery::new(["Tide New"]), &Control)
            .unwrap()
            .unwrap();
        assert!(new.covers_scalar('B', &Control).unwrap());
        assert_eq!(
            ParsedFace::parse(held.as_ref(), 0)
                .unwrap()
                .glyph_index('A'),
            Some(1)
        );
    }

    #[cfg(feature = "system-scan")]
    #[test]
    fn filtered_and_whole_file_admissions_compete_in_the_same_lru() {
        let dir = TempDir::new();
        let bytes = font("Tide", 400, &[('A', 1)]);
        fs::write(dir.path().join("tide.ttf"), &bytes).unwrap();
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_system_scanner(
                    crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true),
                )
                .build(&Control)
                .unwrap(),
        )
        .with_resident_eviction_policy(crate::ResidentEvictionPolicy::EvictLru);
        registry.set_resident_byte_limit(bytes.len());
        let query = FontQuery::new(["Tide"]);
        let face = registry.locate(&query, &Control).unwrap().unwrap();
        let options = Options::metrics_and_shaping_cached();
        let first = registry.materialize(&face, &options, &Control).unwrap();
        let full = registry.resolve(&query, &Control).unwrap().unwrap();
        assert_eq!(registry.resident_font_bytes(), bytes.len());
        assert_eq!(registry.stats().pinned_selections, 1);
        let second = registry.materialize(&face, &options, &Control).unwrap();
        assert!(!Arc::ptr_eq(&first.shared_bytes(), &second.shared_bytes()));
        assert_eq!(registry.resident_font_bytes(), second.as_ref().len());
        assert_eq!(
            registry.stats().unique_resident_font_bytes,
            second.as_ref().len()
        );
        assert_eq!(registry.stats().pinned_selections, 0);
        assert_eq!(registry.stats().admitted_faces, 0);
        assert_eq!(registry.stats().snapshot_files, 0);
        assert_eq!(full.face.bytes(), bytes);
        assert_eq!(first.as_ref(), second.as_ref());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn delayed_source_rejects_a_symlink_even_for_the_same_inode() {
        let dir = TempDir::new();
        let path = dir.path().join("test.ttf");
        let target = dir.path().join("moved.ttf");
        fs::write(&path, font("Tide", 400, &[('A', 1)])).unwrap();
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::File(path.clone()))
                .build(&Control)
                .unwrap(),
        );
        let face = registry
            .locate(&FontQuery::new(["Tide"]), &Control)
            .unwrap()
            .unwrap();
        fs::rename(&path, &target).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &path).unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_file(&target, &path) {
            if error.raw_os_error() == Some(1314) {
                return;
            }
            panic!("symlink creation failed {error}");
        }
        assert!(matches!(
            registry.materialize(&face, &Options::full_uncached(), &Control),
            Err(Error::SourceChanged { .. })
        ));
    }

    #[test]
    fn table_directory_read_table_and_positional_read_table_range() {
        let dir = TempDir::new();
        let path = dir.path().join("glyf_test.ttf");
        let mut source = tables("Tide", 400, &[('A', 1)]);
        source.retain(|(tag, _)| tag != b"glyf");
        let mut payload = vec![0u8; 256 * 1024];
        for (i, chunk) in payload.chunks_mut(4).enumerate() {
            chunk.copy_from_slice(&(i as u32).to_be_bytes());
        }
        source.push((*b"glyf", payload.clone()));
        let bytes = sfnt(&source);
        fs::write(&path, &bytes).unwrap();
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::File(path.clone()))
                .build(&Control)
                .unwrap(),
        );
        let face = registry
            .locate(&FontQuery::new(["Tide"]), &Control)
            .unwrap()
            .unwrap();

        let (entries, dir_reads) = traced(|| face.table_directory(&Control).unwrap());
        assert!(entries.windows(2).all(|pair| pair[0].tag < pair[1].tag));
        let glyf_entry = entries.iter().find(|e| e.tag == *b"glyf").unwrap();
        assert_eq!(glyf_entry.length, Some(payload.len() as u32));
        // Directory read must not touch the 256 KiB glyf payload.
        assert!(dir_reads.iter().map(|r| r.end - r.start).sum::<u64>() < 4096);
        assert!(face.has_table(*b"glyf", &Control).unwrap());
        assert!(!face.has_table(*b"NONE", &Control).unwrap());

        // Over-limit read_table rejects BEFORE reading the 256 KiB payload.
        let (err, limit_reads) = traced(|| {
            face.read_table(*b"glyf", payload.len() - 1, &Control)
                .unwrap_err()
        });
        assert_eq!(
            err.resource_limit().unwrap().resource,
            ResourceKind::SystemTableBytes
        );
        assert!(limit_reads.iter().map(|r| r.end - r.start).sum::<u64>() < 4096);

        // Absent table returns Ok(None) for both read_table and read_table_range.
        assert_eq!(face.read_table(*b"NONE", 1024, &Control).unwrap(), None);
        assert_eq!(
            face.read_table_range(*b"NONE", 0, 16, &Control).unwrap(),
            None
        );

        // Full read_table returns exact bytes.
        let full = face
            .read_table(*b"glyf", payload.len(), &Control)
            .unwrap()
            .unwrap();
        assert_eq!(full, payload);

        // Positional read_table_range reads ONLY the requested slice (never the whole 256 KiB).
        let slice_off = 128 * 1024 + 16;
        let slice_len = 64;
        let (slice, range_reads) = traced(|| {
            face.read_table_range(*b"glyf", slice_off as u32, slice_len, &Control)
                .unwrap()
                .unwrap()
        });
        assert_eq!(slice, &payload[slice_off..slice_off + slice_len]);
        let total_range_bytes: u64 = range_reads.iter().map(|r| r.end - r.start).sum();
        assert!(
            total_range_bytes < 4096,
            "positional range read unexpectedly read {total_range_bytes} bytes"
        );

        // Zero-length valid range returns Ok(Some([])).
        assert_eq!(
            face.read_table_range(*b"glyf", payload.len() as u32, 0, &Control)
                .unwrap(),
            Some(Vec::new())
        );

        // Out-of-bounds and u32::MAX overflow ranges fail with InvalidQuery.
        assert_eq!(
            face.read_table_range(*b"glyf", payload.len() as u32, 1, &Control)
                .unwrap_err()
                .kind(),
            crate::ErrorKind::InvalidQuery
        );
        assert_eq!(
            face.read_table_range(*b"glyf", u32::MAX, 16, &Control)
                .unwrap_err()
                .kind(),
            crate::ErrorKind::InvalidQuery
        );

        // Repeated range reads reuse the pooled FD, and aggressive trim_caches releases it.
        assert_eq!(registry.open_file_count(), 1);
        registry.trim_caches(true);
        assert_eq!(registry.open_file_count(), 0);
        // Subsequent read transparently re-opens via the pool.
        let again = face
            .read_table_range(*b"glyf", slice_off as u32, slice_len, &Control)
            .unwrap()
            .unwrap();
        assert_eq!(again, &payload[slice_off..slice_off + slice_len]);
        assert_eq!(registry.open_file_count(), 1);
        registry.catalog().trim_caches(true);
        assert_eq!(registry.open_file_count(), 0);
    }
}
