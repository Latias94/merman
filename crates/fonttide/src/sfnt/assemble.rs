//! Bounded SFNT assembly from the tables of one selected face.

use std::collections::BTreeSet;
use std::path::Path;

use crate::budget::FontByteBudget;
use crate::control::{Checkpoint, Stage};
use crate::error::{Error, source_error};

pub(crate) const HEADER_LEN: usize = 12;
pub(crate) const TABLE_RECORD_LEN: usize = 16;
pub(crate) const MAX_TABLES: usize = u16::MAX as usize / TABLE_RECORD_LEN;
const DSIG: u32 = u32::from_be_bytes(*b"DSIG");
const HEAD: u32 = u32::from_be_bytes(*b"head");
const CFF: u32 = u32::from_be_bytes(*b"CFF ");
const CFF2: u32 = u32::from_be_bytes(*b"CFF2");
const SFNT_TRUETYPE: [u8; 4] = [0x00, 0x01, 0x00, 0x00];
const SFNT_OTTO: [u8; 4] = *b"OTTO";
const CHECKSUM_ADJUSTMENT_MAGIC: u32 = 0xB1B0_AFBA;

/// Repackages one face at index zero, preserving opaque tables without subsetting.
///
/// The budget includes the serialized directory and table padding.
/// The returned buffer's capacity equals its serialized length.
/// The caller owns the input buffers and validates the result before registration;
/// this serializer writes the SFNT header, sorted directory, padding, and checksums
/// without interpreting or altering table contents (other than `head.checkSumAdjustment`).
#[cfg(any(test, all(feature = "platform-query", target_vendor = "apple")))]
pub(crate) fn from_tables<'a>(
    tables: impl IntoIterator<Item = (u32, &'a [u8])>,
    budget: FontByteBudget,
    control: &dyn Checkpoint,
    path: &Path,
) -> Result<Vec<u8>, Error> {
    from_ranges(
        tables
            .into_iter()
            .map(|(tag, data)| (tag, data.len(), data)),
        budget,
        control,
        path,
        |data, start, dest| {
            dest.copy_from_slice(&data[start..start + dest.len()]);
            Ok(())
        },
    )
}

/// Size and validate the directory before fetching any payload. Fill the final
/// allocation directly so a large table never needs a second staging buffer.
pub(crate) fn from_ranges<T>(
    tables: impl IntoIterator<Item = (u32, usize, T)>,
    budget: FontByteBudget,
    control: &dyn Checkpoint,
    path: &Path,
    mut read: impl FnMut(&T, usize, &mut [u8]) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    control.check(Stage::Repackage)?;
    let mut size = HEADER_LEN;
    budget.check(size as u64)?;
    let mut entries: Vec<(u32, usize, T)> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut is_cff = false;

    for (tag, len, data) in tables {
        control.check(Stage::Repackage)?;
        if !seen.insert(tag) {
            return Err(source_error(
                path,
                format!("duplicate SFNT table tag {tag:#010x}"),
            ));
        }
        if tag == DSIG {
            // Rebuilding changes the signed bytes, so the original signature is invalid.
            continue;
        }

        // OpenType stores searchRange/rangeShift in u16 fields. With 16-byte
        // records, 4096 tables overflow the search range.
        if entries.len() >= MAX_TABLES {
            return Err(source_error(
                path,
                "SFNT directory search fields exceed u16",
            ));
        }
        u32::try_from(len).map_err(|_| source_error(path, "SFNT table length exceeds u32"))?;
        let padded_len = len
            .checked_add(3)
            .map(|len| len & !3)
            .ok_or_else(|| source_error(path, "SFNT table alignment overflow"))?;
        size = size
            .checked_add(TABLE_RECORD_LEN)
            .and_then(|size| size.checked_add(padded_len))
            .ok_or_else(|| source_error(path, "SFNT size overflow"))?;
        // The total bounds every intermediate offset, regardless of table ordering.
        u32::try_from(size).map_err(|_| source_error(path, "SFNT size exceeds u32 offsets"))?;
        budget.check(size as u64)?;
        if tag == CFF || tag == CFF2 {
            is_cff = true;
        }
        entries.push((tag, len, data));
    }

    control.check(Stage::Repackage)?;
    entries.sort_unstable_by_key(|(tag, ..)| *tag);

    let num_tables = entries.len() as u16;
    let (search_range, entry_selector, range_shift) = if num_tables == 0 {
        (0u16, 0u16, 0u16)
    } else {
        let selector = num_tables.ilog2() as u16;
        let range = (1u16 << selector) * (TABLE_RECORD_LEN as u16);
        let shift = num_tables * (TABLE_RECORD_LEN as u16) - range;
        (range, selector, shift)
    };

    if size > isize::MAX as usize {
        return Err(source_error(path, "SFNT exceeds addressable memory"));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|error| source_error(path, error))?;
    bytes.extend_from_slice(if is_cff { &SFNT_OTTO } else { &SFNT_TRUETYPE });
    bytes.extend_from_slice(&num_tables.to_be_bytes());
    bytes.extend_from_slice(&search_range.to_be_bytes());
    bytes.extend_from_slice(&entry_selector.to_be_bytes());
    bytes.extend_from_slice(&range_shift.to_be_bytes());

    let directory_end = HEADER_LEN + entries.len() * TABLE_RECORD_LEN;
    bytes.resize(directory_end, 0);
    let mut head_offset = None;
    let mut table_sum = 0u32;
    for (index, (tag, len, data)) in entries.into_iter().enumerate() {
        control.check(Stage::Repackage)?;
        let start = bytes.len();
        let end = start + len; // Bounded by the checked padded size above.
        bytes.resize((end + 3) & !3, 0);
        let mut checksum = 0u32;
        const CHUNK: usize = 64 * 1024;
        for (part, dest) in bytes[start..end].chunks_mut(CHUNK).enumerate() {
            control.check(Stage::Repackage)?;
            read(&data, part * CHUNK, dest)?;
            if tag == HEAD && part == 0 && len >= 12 {
                head_offset = Some(start);
                dest[8..12].fill(0);
            }
            checksum = checksum.wrapping_add(table_checksum(dest));
        }
        table_sum = table_sum.wrapping_add(checksum);
        let record = HEADER_LEN + index * TABLE_RECORD_LEN;
        for (word, value) in bytes[record..record + TABLE_RECORD_LEN]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([tag, checksum, start as u32, len as u32])
        {
            word.copy_from_slice(&value.to_be_bytes());
        }
    }

    debug_assert_eq!(bytes.len(), size);
    debug_assert_eq!(bytes.capacity(), size);

    if let Some(head_offset) = head_offset {
        let whole_checksum = table_checksum(&bytes[..directory_end]).wrapping_add(table_sum);
        let adjustment = CHECKSUM_ADJUSTMENT_MAGIC.wrapping_sub(whole_checksum);
        bytes[head_offset + 8..head_offset + 12].copy_from_slice(&adjustment.to_be_bytes());
    }

    control.check(Stage::Repackage)?;
    Ok(bytes)
}

fn table_checksum(data: &[u8]) -> u32 {
    let (chunks, remainder) = data.as_chunks::<4>();
    let mut sum = chunks.iter().fold(0u32, |acc, chunk| {
        acc.wrapping_add(u32::from_be_bytes(*chunk))
    });
    if !remainder.is_empty() {
        let mut tail = [0u8; 4];
        tail[..remainder.len()].copy_from_slice(remainder);
        sum = sum.wrapping_add(u32::from_be_bytes(tail));
    }
    sum
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::sfnt::{ParsedFace as Face, RawFace, Tag, fonts_in_collection};
    use read_fonts::TableProvider;

    use crate::budget::{FontByteBudget, LimitExceeded, ResourceKind};
    use crate::control::{Abort, CancellationToken, CheckpointFn, NoopCheckpoint, Stage};
    use crate::error::Error;
    use crate::test_font::{collection, font};

    use super::{DSIG, HEADER_LEN, TABLE_RECORD_LEN, from_tables};

    fn budget(maximum: usize) -> FontByteBudget {
        FontByteBudget::new(ResourceKind::ResidentBytes, 0, maximum)
    }

    fn face_tables(bytes: &[u8], index: u32) -> Vec<(u32, &[u8])> {
        let face = RawFace::parse(bytes, index).unwrap();
        face.table_records()
            .iter()
            .map(|record| {
                let tag = record.tag();
                (
                    u32::from_be_bytes(tag.to_be_bytes()),
                    face.table_by_tag(tag).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn selected_face_preserves_tables_and_metrics_at_index_zero() {
        let regular = font("Fonttide Test", 400, &[('A', 1)]);
        let bold = font("Fonttide Test", 700, &[('A', 2)]);
        let ttc = collection(&[regular.clone(), bold]);
        for (source, index, glyph) in [(regular.as_slice(), 0, 1), (ttc.as_slice(), 1, 2)] {
            let original = Face::parse(source, index).unwrap();
            let original_rf = read_fonts::FontRef::from_index(source, index).unwrap();
            let tables = face_tables(source, index);
            let bytes = from_tables(
                tables.iter().copied(),
                budget(usize::MAX),
                &NoopCheckpoint,
                Path::new("selected-face"),
            )
            .unwrap();
            assert_eq!(fonts_in_collection(&bytes), None);
            assert!(Face::parse(&bytes, 1).is_err());
            let rebuilt = Face::parse(&bytes, 0).unwrap();
            let rebuilt_rf = read_fonts::FontRef::from_index(&bytes, 0).unwrap();
            assert_eq!(rebuilt.number_of_glyphs(), original.number_of_glyphs());
            assert_eq!(
                rebuilt_rf.head().unwrap().units_per_em(),
                original_rf.head().unwrap().units_per_em()
            );
            assert_eq!(
                rebuilt_rf.hhea().unwrap().ascender(),
                original_rf.hhea().unwrap().ascender()
            );
            assert_eq!(
                rebuilt_rf.hhea().unwrap().descender(),
                original_rf.hhea().unwrap().descender()
            );
            assert_eq!(rebuilt.weight(), original.weight());
            assert_eq!(rebuilt.glyph_index('A'), Some(glyph));
            assert_eq!(
                rebuilt.glyph_hor_advance(glyph),
                original.glyph_hor_advance(glyph)
            );

            let rebuilt_raw = rebuilt.raw_face().unwrap();
            assert_eq!(rebuilt_raw.table_records().len(), tables.len());
            for (tag, expected) in tables {
                let actual = rebuilt_raw
                    .table_by_tag(Tag::from_be_bytes(tag.to_be_bytes()))
                    .unwrap();
                if tag == u32::from_be_bytes(*b"head") {
                    assert_eq!(&actual[..8], &expected[..8]);
                    assert_eq!(&actual[12..], &expected[12..]);
                } else {
                    assert_eq!(actual, expected, "table {tag:#010x}");
                }
            }
            let (words, trailing) = bytes.as_chunks::<4>();
            assert!(trailing.is_empty());
            let checksum = words.iter().fold(0u32, |sum, word| {
                sum.wrapping_add(u32::from_be_bytes(*word))
            });
            assert_eq!(checksum, 0xB1B0_AFBA);
        }
    }

    #[test]
    fn exact_budget_includes_directory_and_alignment() {
        let tables = [(u32::from_be_bytes(*b"TEST"), b"abc".as_slice())];
        let path = Path::new("selected-face");
        let occupied = 10;
        let bytes = from_tables(
            tables,
            FontByteBudget::new(ResourceKind::ResidentBytes, occupied, 42),
            &NoopCheckpoint,
            path,
        )
        .unwrap();
        assert_eq!(bytes.len(), 32);
        assert!(matches!(
            from_tables(
                tables,
                FontByteBudget::new(ResourceKind::ResidentBytes, occupied, 41),
                &NoopCheckpoint,
                path,
            ),
            Err(Error::Limit(LimitExceeded {
                resource: ResourceKind::ResidentBytes,
                actual: 42,
                limit: 41,
            }))
        ));
    }

    #[test]
    fn snapshot_capacity_matches_its_charged_size() {
        let payload = [0; 4096];
        let tables = [
            (u32::from_be_bytes(*b"DATA"), payload.as_slice()),
            (u32::from_be_bytes(*b"TAIL"), b"end".as_slice()),
        ];
        let size = HEADER_LEN + tables.len() * TABLE_RECORD_LEN + payload.len() + 4;
        let bytes = from_tables(
            tables,
            budget(size),
            &NoopCheckpoint,
            Path::new("selected-face"),
        )
        .unwrap();
        assert_eq!(bytes.len(), size);
        assert_eq!(bytes.capacity(), size);
    }

    #[test]
    fn duplicate_tags_are_errors_including_discarded_signatures() {
        let path = Path::new("selected-face");
        for tag in [u32::from_be_bytes(*b"TEST"), DSIG] {
            let result = from_tables(
                [(tag, b"first".as_slice()), (tag, b"second".as_slice())],
                budget(usize::MAX),
                &NoopCheckpoint,
                path,
            );
            assert!(
                matches!(result, Err(Error::Source { path: actual, message })
                if actual == path && message.contains("duplicate SFNT table tag"))
            );
        }
    }

    #[test]
    fn cancellation_is_observed_before_and_during_table_acquisition() {
        let path = Path::new("selected-face");
        let control = CheckpointFn::new(|stage| {
            assert_eq!(stage, Stage::Repackage);
            Err(Abort::Cancelled)
        });
        let tables = std::iter::from_fn(|| -> Option<(u32, &[u8])> {
            panic!("cancelled assembly must not acquire tables")
        });
        assert!(matches!(
            from_tables(tables, budget(usize::MAX), &control, path),
            Err(Error::Aborted(Abort::Cancelled))
        ));

        let control = CancellationToken::new();
        let mut acquired = 0;
        let tables = (0..3).map(|tag| (tag, b"data".as_slice())).inspect(|_| {
            acquired += 1;
            if acquired == 2 {
                control.cancel();
            }
        });
        assert!(matches!(
            from_tables(tables, budget(usize::MAX), &control, path),
            Err(Error::Aborted(Abort::Cancelled))
        ));
        assert_eq!(acquired, 2);
    }

    #[test]
    fn drops_dsig_but_preserves_color_and_unknown_tables() {
        let source = font("Fonttide Test", 400, &[('A', 1)]);
        let mut tables = face_tables(&source, 0);
        let extras = [
            (u32::from_be_bytes(*b"COLR"), b"color".as_slice()),
            (u32::from_be_bytes(*b"CPAL"), b"palette".as_slice()),
            (u32::from_be_bytes(*b"SVG "), b"svg".as_slice()),
            (u32::from_be_bytes(*b"TEST"), b"unknown".as_slice()),
        ];
        tables.extend(extras);
        let path = Path::new("selected-face");
        let unsigned = from_tables(
            tables.iter().copied(),
            budget(usize::MAX),
            &NoopCheckpoint,
            path,
        )
        .unwrap();
        tables.push((DSIG, b"invalidated original signature"));
        let rebuilt = from_tables(tables, budget(unsigned.len()), &NoopCheckpoint, path).unwrap();
        assert_eq!(rebuilt, unsigned);
        let face = RawFace::parse(&rebuilt, 0).unwrap();
        assert!(face.table(&DSIG.to_be_bytes()).is_none());
        for (tag, bytes) in extras {
            assert_eq!(face.table(&tag.to_be_bytes()), Some(bytes));
        }
    }

    #[test]
    fn rejects_directory_search_field_overflow_before_build() {
        let tables = (0..4096).map(|tag| (tag, b"".as_slice()));
        let result = from_tables(
            tables,
            budget(usize::MAX),
            &NoopCheckpoint,
            Path::new("selected-face"),
        );
        assert!(matches!(result, Err(Error::Source { message, .. })
            if message.contains("search fields exceed u16")));
    }

    #[test]
    fn rejects_aggregate_offset_overflow_without_materializing_gigabytes() {
        let payload = vec![0; 1024 * 1024 + 1024];
        let tables = (0..4095).map(|tag| (tag, payload.as_slice()));
        let result = from_tables(
            tables,
            budget(usize::MAX),
            &NoopCheckpoint,
            Path::new("selected-face"),
        );
        assert!(matches!(result, Err(Error::Source { message, .. })
            if message.contains("SFNT size exceeds u32 offsets")));
    }

    #[test]
    fn verifies_per_table_directory_checksums_and_read_fonts_round_trip() {
        let source = font("Fonttide Checksum", 400, &[('A', 1), ('B', 2)]);
        let mut tables = face_tables(&source, 0);
        // Include an unaligned opaque table to exercise zero-padding in directory checksums.
        tables.push((u32::from_be_bytes(*b"ODD1"), b"12345".as_slice()));
        let bytes = from_tables(
            tables,
            budget(usize::MAX),
            &NoopCheckpoint,
            Path::new("selected-face"),
        )
        .unwrap();

        let num_tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        for index in 0..num_tables {
            let record_start = HEADER_LEN + index * TABLE_RECORD_LEN;
            let tag = u32::from_be_bytes(bytes[record_start..record_start + 4].try_into().unwrap());
            let recorded_checksum = u32::from_be_bytes(
                bytes[record_start + 4..record_start + 8]
                    .try_into()
                    .unwrap(),
            );
            let offset = u32::from_be_bytes(
                bytes[record_start + 8..record_start + 12]
                    .try_into()
                    .unwrap(),
            ) as usize;
            let length = u32::from_be_bytes(
                bytes[record_start + 12..record_start + 16]
                    .try_into()
                    .unwrap(),
            ) as usize;
            let padded_len = (length + 3) & !3;
            let mut slice = bytes[offset..offset + padded_len].to_vec();
            if tag == u32::from_be_bytes(*b"head") && slice.len() >= 12 {
                slice[8..12].fill(0);
            }
            let (chunks, rem) = slice.as_chunks::<4>();
            assert!(rem.is_empty());
            let computed = chunks
                .iter()
                .fold(0u32, |acc, c| acc.wrapping_add(u32::from_be_bytes(*c)));
            assert_eq!(recorded_checksum, computed, "table {tag:#010x}");
        }

        let parsed = read_fonts::FontRef::from_index(&bytes, 0).expect("read-fonts should parse");
        assert_eq!(parsed.table_directory.num_tables() as usize, num_tables);
    }

    #[test]
    fn writes_otto_sfnt_version_for_cff_and_cff2_tables() {
        for tag in [b"CFF ", b"CFF2"] {
            let bytes = from_tables(
                [(u32::from_be_bytes(*tag), b"cff-payload".as_slice())],
                budget(usize::MAX),
                &NoopCheckpoint,
                Path::new("selected-face"),
            )
            .unwrap();
            assert_eq!(&bytes[..4], b"OTTO");
        }
    }
}
