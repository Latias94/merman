//! Bounded SFNT assembly from the tables of one platform-selected face.

use std::collections::BTreeSet;
use std::path::Path;
use write_fonts::{FontBuilder, types::Tag};

use crate::budget::FontByteBudget;
use crate::control::{Checkpoint, Stage};
use crate::error::{Error, source_error};

pub(super) const HEADER_LEN: usize = 12;
pub(super) const TABLE_RECORD_LEN: usize = 16;
pub(super) const MAX_TABLES: usize = u16::MAX as usize / TABLE_RECORD_LEN;
const DSIG: u32 = u32::from_be_bytes(*b"DSIG");

/// Repackages one face at index zero, preserving opaque tables without subsetting.
///
/// The budget includes the serialized directory and table padding.
/// The returned buffer's capacity equals its serialized length.
/// The caller owns the input buffers and validates the result before registration;
/// neither this adapter nor `FontBuilder` validates table contents.
pub(crate) fn from_tables<'a>(
    tables: impl IntoIterator<Item = (u32, &'a [u8])>,
    budget: FontByteBudget,
    control: &dyn Checkpoint,
    path: &Path,
) -> Result<Vec<u8>, Error> {
    control.check(Stage::Repackage)?;
    let mut size = HEADER_LEN;
    budget.check(size as u64)?;
    let mut builder = FontBuilder::new();
    let mut seen = BTreeSet::new();
    let mut table_count = 0;

    for (tag, data) in tables {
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

        table_count += 1;
        // write-fonts stores searchRange/rangeShift in u16 fields. With 16-byte
        // records, 4096 tables overflow the search range.
        if table_count > MAX_TABLES {
            return Err(source_error(
                path,
                "SFNT directory search fields exceed u16",
            ));
        }
        u32::try_from(data.len())
            .map_err(|_| source_error(path, "SFNT table length exceeds u32"))?;
        let padded_len = data
            .len()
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
        builder.add_raw(Tag::from_be_bytes(tag.to_be_bytes()), data);
    }

    control.check(Stage::Repackage)?;
    // All size checks precede this synchronous build. FontBuilder writes the directory,
    // padding and checksums, including head.checkSumAdjustment, without changing our inputs.
    let bytes = builder.build().into_boxed_slice().into_vec();
    control.check(Stage::Repackage)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ttf_parser::{Face, GlyphId, RawFace, Tag};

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
        face.table_records
            .into_iter()
            .map(|record| (record.tag.0, face.table(record.tag).unwrap()))
            .collect()
    }

    #[test]
    fn selected_face_preserves_tables_and_metrics_at_index_zero() {
        let regular = font("Fonttide Test", 400, &[('A', 1)]);
        let bold = font("Fonttide Test", 700, &[('A', 2)]);
        let ttc = collection(&[regular.clone(), bold]);
        for (source, index, glyph) in [(regular.as_slice(), 0, 1), (ttc.as_slice(), 1, 2)] {
            let original = Face::parse(source, index).unwrap();
            let tables = face_tables(source, index);
            let bytes = from_tables(
                tables.iter().copied(),
                budget(usize::MAX),
                &NoopCheckpoint,
                Path::new("selected-face"),
            )
            .unwrap();
            assert_eq!(ttf_parser::fonts_in_collection(&bytes), None);
            assert!(Face::parse(&bytes, 1).is_err());
            let rebuilt = Face::parse(&bytes, 0).unwrap();
            assert_eq!(rebuilt.number_of_glyphs(), original.number_of_glyphs());
            assert_eq!(rebuilt.units_per_em(), original.units_per_em());
            assert_eq!(rebuilt.ascender(), original.ascender());
            assert_eq!(rebuilt.descender(), original.descender());
            assert_eq!(rebuilt.weight(), original.weight());
            let glyph = GlyphId(glyph);
            assert_eq!(rebuilt.glyph_index('A'), Some(glyph));
            assert_eq!(
                rebuilt.glyph_hor_advance(glyph),
                original.glyph_hor_advance(glyph)
            );
            assert_eq!(
                rebuilt.glyph_bounding_box(glyph),
                original.glyph_bounding_box(glyph)
            );

            assert_eq!(
                usize::from(rebuilt.raw_face().table_records.len()),
                tables.len()
            );
            for (tag, expected) in tables {
                let actual = rebuilt.raw_face().table(Tag(tag)).unwrap();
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
        assert!(face.table(Tag(DSIG)).is_none());
        for (tag, bytes) in extras {
            assert_eq!(face.table(Tag(tag)), Some(bytes));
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
}
