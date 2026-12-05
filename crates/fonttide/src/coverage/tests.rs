use super::*;
use crate::test_font::sfnt;
use ttf_parser::{Face, GlyphId};

#[test]
fn portable_coverage_uses_the_resolved_collection_index() {
    use crate::test_font::{collection, font};
    use crate::{Catalog, NoopCheckpoint};

    let collection = collection(&[
        font("First", 400, &[('A', 1)]),
        font("Second", 400, &[('∈', 1)]),
    ]);
    let catalog = Catalog::builder()
        .with_source(collection)
        .build(&NoopCheckpoint)
        .unwrap();
    let face = &catalog.initial_faces()[1];
    assert!(covers_scalar(face, '∈'));
    assert!(!covers_scalar(face, 'A'));

    #[cfg(feature = "cluster-fallback")]
    {
        use crate::query::{ClusterQuery, TextDirection};

        let mut query = ClusterQuery::new("∋");
        assert!(!may_shape_cluster(face, &query));
        query.direction = TextDirection::RightToLeft;
        assert!(may_shape_cluster(face, &query));
    }
}

#[test]
fn scalar_coverage_rejects_notdef_and_out_of_range_glyphs() {
    #[rustfmt::skip]
    let bmp = vec![
        0, 4, 0, 32, 0, 0, 0, 4, 0, 4, 0, 1, 0, 0,
        0, b'A', 0xff, 0xff, 0, 0, 0, b'A', 0xff, 0xff,
        0xff, 0xc0, 0, 1, 0, 0, 0, 0,
    ];
    let full = format12(&[('z', 3), ('中', 2)]);
    let cmap = cmap(&[(3, 1, bmp), (3, 10, full)]);
    let font = face_bytes(&cmap, &[500; 3], &[]);
    let face = Face::parse(&font, 0).unwrap();

    assert_eq!(face.glyph_index('\u{ffff}'), Some(GlyphId(0)));
    assert_eq!(face.glyph_index('z'), Some(GlyphId(3)));
    for (character, expected) in [
        ('A', true),
        ('中', true),
        ('z', false),
        ('\u{ffff}', false),
        ('😀', false),
    ] {
        assert_eq!(
            covers_character(&face, character),
            expected,
            "{character:?}"
        );
    }
}

#[test]
fn scalar_coverage_requires_unicode_and_searches_all_unicode_subtables() {
    let symbol = format12(&[('A', 1)]);
    let cmap = cmap(&[
        (0, 4, format12(&[('B', 1)])),
        (3, 0, symbol),
        (3, 10, format12(&[('C', 1)])),
    ]);
    let cmap = ttf_parser::cmap::Table::parse(&cmap).unwrap();
    assert!(!cmap_covers_character(cmap, 2, 'A'));
    assert!(cmap_covers_character(cmap, 2, 'B'));
    assert!(cmap_covers_character(cmap, 2, 'C'));
}

#[test]
fn scalar_coverage_checks_a_wide_cmap_group_by_lookup() {
    let mut group = format12(&[('\0', 1)]);
    group[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
    for (format, character) in [(12_u16, 'A'), (13, '\u{10ffff}')] {
        group[..2].copy_from_slice(&format.to_be_bytes());
        let cmap = cmap(&[(0, 4, group.clone())]);
        let cmap = ttf_parser::cmap::Table::parse(&cmap).unwrap();
        assert!(cmap_covers_character(cmap, 128, character));
    }
}

#[test]
fn classifies_os2_families_and_panose() {
    use FontClassification::*;

    let cmap = cmap(&[(3, 10, format12(&[('A', 1)]))]);
    for (family, panose, serif, expected) in [
        (3, 0, 0, Serif),
        (8, 0, 0, Sans),
        (0, 2, 9, Serif),
        (0, 2, 13, Sans),
        (12, 2, 9, Symbolic),
        (3, 5, 0, Symbolic),
        (0, 0, 0, Unclassified),
    ] {
        let mut os2 = os2();
        os2[30] = family;
        os2[32] = panose;
        os2[33] = serif;
        let font = face_bytes(&cmap, &[500; 2], &[(*b"OS/2", os2.to_vec())]);
        let class = classify(&Face::parse(&font, 0).unwrap());
        assert_eq!(class, expected);
        assert_eq!(class.allows_implicit_text(), expected != Symbolic);
    }
}

#[test]
fn identifies_symbol_encodings_and_last_resort_faces() {
    let symbol = (3, 0, format12(&[('A', 1)]));
    let symbol_cmap = cmap(std::slice::from_ref(&symbol));
    let font = face_bytes(&symbol_cmap, &[500; 2], &[]);
    let class = classify(&Face::parse(&font, 0).unwrap());
    assert_eq!(class, FontClassification::SymbolEncoding);
    assert!(!class.allows_implicit_text());

    let mixed_cmap = cmap(&[symbol, (3, 10, format12(&[('A', 1)]))]);
    let font = face_bytes(&mixed_cmap, &[500; 2], &[]);
    assert_eq!(
        classify(&Face::parse(&font, 0).unwrap()),
        FontClassification::Unclassified
    );

    let mut head = head();
    head[16] |= 0x40;
    let font = face_bytes(&symbol_cmap, &[500; 2], &[(*b"head", head.to_vec())]);
    let class = classify(&Face::parse(&font, 0).unwrap());
    assert_eq!(class, FontClassification::LastResort);
    assert!(!class.allows_implicit_text());
}

#[test]
fn infers_fixed_pitch_from_complete_nonzero_ascii_advances() {
    let ascii: Vec<_> = (b' '..=b'~')
        .map(|ch| (char::from(ch), if ch == b'~' { 2 } else { 1 }))
        .collect();
    let full = cmap(&[(3, 10, format12(&ascii))]);
    let partial = cmap(&[(3, 10, format12(&ascii[..ascii.len() - 1]))]);
    for (mappings, advances, expected) in [
        (&full, &[500, 500, 500][..], FontClassification::Monospace),
        (&full, &[500, 500, 600], FontClassification::Unclassified),
        (&full, &[500, 500, 0], FontClassification::Unclassified),
        (&full, &[500, 500], FontClassification::Unclassified),
        (&partial, &[500, 500, 500], FontClassification::Unclassified),
    ] {
        let font = face_bytes(mappings, advances, &[]);
        assert_eq!(classify(&Face::parse(&font, 0).unwrap()), expected);
    }

    let mut os2 = os2();
    os2[30] = 12;
    let font = face_bytes(&full, &[500; 3], &[(*b"OS/2", os2.to_vec())]);
    assert_eq!(
        classify(&Face::parse(&font, 0).unwrap()),
        FontClassification::Symbolic
    );
}

#[cfg(feature = "cluster-fallback")]
#[test]
fn pictorial_face_is_eligible_for_its_unicode_symbols() {
    let mut head = head();
    let mut os2 = os2();
    os2[30] = 12;
    let cmap = cmap(&[(3, 10, format12(&[('f', 1), ('✓', 1), ('1', 1), ('★', 2)]))]);
    let maxp = maxp(2);
    for text in [None, Some("f"), Some("∑"), Some("★"), Some("✓f"), Some("1")] {
        assert!(!allows_font_tables(
            &head,
            Some(&os2),
            &cmap,
            &maxp,
            text.map(|text| (text, false))
        ));
    }
    for text in ["✓", "✓\u{301}", "1\u{fe0f}\u{20e3}"] {
        assert!(allows_font_tables(
            &head,
            Some(&os2),
            &cmap,
            &maxp,
            Some((text, false))
        ));
    }
    head[16] |= 0x40;
    assert!(!allows_font_tables(
        &head,
        Some(&os2),
        &cmap,
        &maxp,
        Some(("✓", false))
    ));
}

pub(super) fn cmap(subtables: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut cmap = vec![0, 0];
    cmap.extend_from_slice(&(subtables.len() as u16).to_be_bytes());
    let mut offset = 4 + 8 * subtables.len() as u32;
    for (platform, encoding, bytes) in subtables {
        cmap.extend_from_slice(&platform.to_be_bytes());
        cmap.extend_from_slice(&encoding.to_be_bytes());
        cmap.extend_from_slice(&offset.to_be_bytes());
        offset += bytes.len() as u32;
    }
    for (_, _, bytes) in subtables {
        cmap.extend_from_slice(bytes);
    }
    cmap
}

pub(super) fn format12(mappings: &[(char, u16)]) -> Vec<u8> {
    let mut mappings = mappings.to_vec();
    mappings.sort_unstable_by_key(|&(ch, _)| ch);
    let group_count = mappings.len() as u32;
    let mut table = vec![0, 12, 0, 0];
    for field in [16 + 12 * group_count, 0, group_count] {
        table.extend_from_slice(&field.to_be_bytes());
    }
    for (ch, glyph) in mappings {
        let scalar = u32::from(ch);
        for field in [scalar, scalar, u32::from(glyph)] {
            table.extend_from_slice(&field.to_be_bytes());
        }
    }
    table
}

pub(super) fn head() -> [u8; 54] {
    let mut head = [0; 54];
    head[..4].copy_from_slice(&0x0001_0000_u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5f0f_3cf5_u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
    head
}

pub(super) fn os2() -> [u8; 78] {
    let mut os2 = [0; 78];
    os2[4..6].copy_from_slice(&400_u16.to_be_bytes());
    os2[6..8].copy_from_slice(&5_u16.to_be_bytes());
    os2
}

pub(super) fn maxp(glyph_count: u16) -> [u8; 32] {
    let mut maxp = [0; 32];
    maxp[..4].copy_from_slice(&0x0001_0000_u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&glyph_count.to_be_bytes());
    maxp
}

pub(super) fn face_bytes(cmap: &[u8], advances: &[u16], extra: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let glyph_count = advances.len() as u16;
    let mut hhea = vec![0; 36];
    hhea[..4].copy_from_slice(&0x0001_0000_u32.to_be_bytes());
    hhea[34..].copy_from_slice(&glyph_count.to_be_bytes());
    let hmtx = advances
        .iter()
        .flat_map(|advance| {
            let [hi, lo] = advance.to_be_bytes();
            [hi, lo, 0, 0]
        })
        .collect();
    let mut tables = vec![
        (*b"head", head().to_vec()),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"maxp", maxp(glyph_count).to_vec()),
        (*b"cmap", cmap.to_vec()),
    ];
    for (tag, bytes) in extra {
        if let Some((_, table)) = tables.iter_mut().find(|(key, _)| key == tag) {
            *table = bytes.clone();
        } else {
            tables.push((*tag, bytes.clone()));
        }
    }
    sfnt(&tables)
}
