use super::*;
use crate::coverage::tests::{cmap, face_bytes, format12, head, maxp, os2};
use crate::coverage::{allows_font_tables, covers_character};

#[test]
fn nominal_coverage_uses_direction_and_complete_scalar_forms() {
    for (text, rtl, mappings, expected) in [
        ("∋", false, &['∈'][..], false),
        ("∋", true, &['∈'], true),
        ("∋", true, &['∋'], true),
        ("í", false, &['i'], false),
        ("í", false, &['\u{301}'], false),
        ("í", false, &['i', '\u{301}'], true),
        ("ǻ", false, &['å', '\u{301}'], true),
        ("ệ", false, &['ẹ', '\u{302}'], true),
        ("ệ", false, &['e', '\u{323}', '\u{302}'], true),
        ("ệ", false, &['ê', '\u{323}'], false),
        ("ệ", false, &['ẹ'], false),
        ("\u{fb2c}", true, &['\u{fb49}', '\u{05c1}'], true),
        ("\u{fb2c}", true, &['\u{fb49}'], false),
        ("i\u{301}", false, &['í'], true),
        ("i\u{301}", false, &['i'], true),
    ] {
        let cmap = nominal_cmap(mappings);
        assert_eq!(
            cmap_may_cover(&cmap, 2, text, rtl, false),
            expected,
            "{text:?} {mappings:?}"
        );
    }
}

#[test]
fn scalar_preflight_matches_harfrust_whitespace_and_decomposition() {
    for (text, nominal, expected) in [
        ("\u{2000}", &['\u{2002}'][..], true),
        ("\u{a0}", &[' '], true),
        ("\u{2011}", &['\u{2010}'], true),
        ("ệ", &['ẹ', '\u{302}'], true),
        ("ệ", &['ê', '\u{323}'], false),
        ("\u{fb2c}", &['\u{fb49}', '\u{05c1}'], true),
        ("\u{0e33}", &['\u{0e4d}', '\u{0e32}'], true),
        ("\u{0e33}", &['\u{0e32}'], false),
        ("\u{0eb3}", &['\u{0ecd}', '\u{0eb2}'], true),
        ("\u{0eb3}", &['\u{0ecd}'], false),
    ] {
        let rtl = text == "\u{fb2c}";
        let cmap = nominal_cmap(nominal);
        let font = face_bytes(&cmap, &[500; 2], &[]);
        assert_eq!(
            cmap_may_cover(&cmap, 2, text, rtl, false),
            expected,
            "{text:?}"
        );
        assert_eq!(harfrust_covers(font, text, rtl), expected, "{text:?}");
    }
}

#[test]
fn shaping_uses_the_preferred_subtable_instead_of_combining_subtables() {
    let cmap = cmap(&[
        (0, 4, format12(&[('∋', 1)])),
        (3, 10, format12(&[('∈', 1)])),
    ]);
    let font = face_bytes(&cmap, &[500; 2], &[]);
    assert!(covers_character(&Face::parse(&font, 0).unwrap(), '∋'));
    assert!(!cmap_may_cover(&cmap, 2, "∋", false, false));
    assert!(cmap_may_cover(&cmap, 2, "∋", true, false));
}

#[test]
fn mac_roman_and_windows_symbol_cmaps_map_legacy_codepoints() {
    const MAC_ROMAN_A_DIAERESIS: usize = 0x80;
    let mut mac_roman = vec![0; 262];
    mac_roman[2..4].copy_from_slice(&262_u16.to_be_bytes());
    mac_roman[6 + usize::from(b'A')] = 1;
    mac_roman[6 + MAC_ROMAN_A_DIAERESIS] = 2;
    let mac = cmap(&[(1, 0, mac_roman)]);
    for (text, expected) in [("A", true), ("Ä", true), ("中", false)] {
        assert_eq!(
            cmap_may_cover(&mac, 3, text, false, false),
            expected,
            "{text:?}"
        );
        let font = face_bytes(&mac, &[500; 3], &[]);
        assert_eq!(harfrust_covers(font, text, false), expected, "{text:?}");
    }
    assert!(!cmap_may_cover(&mac, 2, "Ä", false, false));

    let symbol = cmap(&[(3, 0, format12(&[('\u{f041}', 1)]))]);
    let font = face_bytes(&symbol, &[500; 2], &[]);
    assert!(cmap_may_cover(&symbol, 2, "A", false, false));
    assert!(harfrust_covers(font, "A", false));
    assert!(!cmap_may_cover(&symbol, 1, "A", false, false));
    assert!(!cmap_may_cover(&symbol, 2, "B", false, false));
}

#[test]
fn legacy_arabic_symbol_page_uses_the_harfrust_mapping() {
    let cmap = cmap(&[(3, 0, format12(&[('\u{f141}', 1)]))]);
    let mut os2 = os2();
    os2[62] = 0xb2;
    assert_eq!(PlatformCmap::legacy_arabic_page(&os2), Some(0));
    assert_eq!(PlatformCmap::legacy_arabic_alias('ا', 0), Some('\u{f141}'));
    assert!(cmap_may_cover_with_os2(
        &cmap,
        Some(&os2),
        2,
        "ا",
        true,
        false
    ));
    assert!(!cmap_may_cover_with_os2(
        &cmap,
        Some(&os2),
        2,
        "A",
        false,
        false
    ));
    assert!(!cmap_may_cover_with_os2(&cmap, None, 2, "ا", true, false));
    assert!(cmap_may_cover(&cmap, 2, "ا", true, false));
    assert!(allows_font_tables(
        &head(),
        Some(&os2),
        &cmap,
        &maxp(2),
        Some(("ا", true))
    ));
    assert!(!allows_font_tables(
        &head(),
        Some(&os2),
        &cmap,
        &maxp(2),
        None
    ));

    let font = face_bytes(&cmap, &[500; 2], &[(*b"OS/2", os2.to_vec())]);
    assert!(harfrust_covers(font, "ا", true));
}

#[test]
fn non_default_variation_covers_a_base_without_a_nominal_mapping() {
    let cmap = cmap(&[(0, 5, heart_variation())]);
    assert!(!cmap_may_cover(&cmap, 2, "❤", false, false));
    assert!(has_variation_sequence("❤\u{fe0f}"));
    assert!(cmap_may_cover(&cmap, 2, "❤\u{fe0f}", false, false));
    assert!(cmap_may_cover(&cmap, 2, "❤\u{fe0f}", false, true));
    assert!(!cmap_may_cover(&cmap, 1, "❤\u{fe0f}", false, false));
    assert!(!cmap_may_cover(&cmap, 2, "❤\u{fe0e}", false, false));
    assert!(cmap_may_cover(&cmap, 2, "❤\u{fe0f}\u{301}", false, false));
    assert!(!cmap_may_cover(&cmap, 2, "x❤\u{fe0f}", false, false));
    assert!(!cmap_may_cover(
        &cmap,
        2,
        "❤\u{fe0f}\u{200d}x",
        false,
        false
    ));
    assert!(!has_variation_sequence("❤\u{200d}\u{fe0f}"));
}

#[test]
fn exact_variation_pass_rejects_degraded_base_for_uvs_and_ivs() {
    // Format 14 declares 。+U+FE00 (default) and 。+U+FE01 (non-default glyph 2),
    // while 葛 only exists in nominal cmap without any U+E0100 IVS entry.
    let bytes = cmap(&[
        (0, 5, cjk_variation_table()),
        (3, 10, format12(&[('。', 1), ('葛', 3)])),
    ]);
    let parsed = PlatformCmap::parse(&bytes, 4).unwrap();
    assert_eq!(
        parsed.variation_coverage('。', '\u{fe00}', false),
        crate::VariationCoverage::DefaultSequence
    );
    assert_eq!(
        parsed.variation_coverage('。', '\u{fe01}', false),
        crate::VariationCoverage::ExactVariant
    );
    assert_eq!(
        parsed.variation_coverage('葛', '\u{e0100}', false),
        crate::VariationCoverage::DegradedBase
    );
    assert_eq!(
        parsed.variation_coverage('漢', '\u{e0100}', false),
        crate::VariationCoverage::Unsupported
    );

    assert!(cmap_may_cover(&bytes, 4, "。\u{fe00}", false, true));
    assert!(cmap_may_cover(&bytes, 4, "。\u{fe01}", false, true));
    assert!(!cmap_may_cover(&bytes, 4, "葛\u{e0100}", false, true));
    assert!(cmap_may_cover(&bytes, 4, "葛\u{e0100}", false, false));
    assert!(!cmap_may_cover(&bytes, 4, "漢\u{e0100}", false, false));

    assert_eq!(
        parsed.cluster_variation_match("。\u{fe00}", false),
        Some(VariationMatch::DefaultSequence)
    );
    assert_eq!(
        parsed.cluster_variation_match("。\u{fe01}", false),
        Some(VariationMatch::ExactVariant)
    );
    assert_eq!(
        parsed.cluster_variation_match("葛\u{e0100}", false),
        Some(VariationMatch::DegradedBase)
    );
    assert_eq!(parsed.cluster_variation_match("葛", false), None);
}

#[test]
fn default_variation_requires_a_nominal_glyph_and_explicit_permission() {
    let bytes = cmap(&[(0, 5, heart_variation()), (3, 10, format12(&[('A', 2)]))]);
    let cmap = PlatformCmap::parse(&bytes, 3).unwrap();
    assert!(cmap.maps_variation(false, true)(('A', '\u{fe0f}')));
    assert!(!cmap.maps_variation(false, false)(('A', '\u{fe0f}')));
    assert!(cmap.maps_variation(false, false)(('❤', '\u{fe0f}')));

    let cmap = PlatformCmap::parse(&bytes, 2).unwrap();
    assert!(!cmap.maps_variation(false, true)(('A', '\u{fe0f}')));
}

#[test]
fn a_ligature_can_consume_an_unmapped_mark_after_a_selector() {
    // DFLT ccmp ligature substitution of glyphs 1 and 0 into glyph 2.
    #[rustfmt::skip]
    const LIGATURE: &[u8] = &[
        0, 1, 0, 0, 0, 10, 0, 30, 0, 44,
        0, 1, b'D', b'F', b'L', b'T', 0, 8,
        0, 4, 0, 0, 0, 0, 0xff, 0xff, 0, 1, 0, 0,
        0, 1, b'c', b'c', b'm', b'p', 0, 8, 0, 0, 0, 1, 0, 0,
        0, 1, 0, 4, 0, 4, 0, 0, 0, 1, 0, 8,
        0, 1, 0, 8, 0, 1, 0, 14, 0, 1, 0, 1, 0, 1,
        0, 1, 0, 4, 0, 2, 0, 2, 0, 0,
    ];

    let text = "❤\u{fe0f}\u{301}";
    let uv = || (0, 5, heart_variation());
    let incomplete_cmap = cmap(&[uv(), (3, 10, format12(&[('❤', 1)]))]);
    let complete_cmap = cmap(&[uv(), (3, 10, format12(&[('❤', 1), ('\u{301}', 2)]))]);
    let plain = face_bytes(&incomplete_cmap, &[500; 3], &[]);
    let nominal = face_bytes(&complete_cmap, &[500; 3], &[]);
    let ligature = face_bytes(
        &incomplete_cmap,
        &[500; 3],
        &[(*b"GSUB", LIGATURE.to_vec())],
    );
    for (font, has_mark, expected) in [
        (plain, false, false),
        (nominal, true, true),
        (ligature, false, true),
    ] {
        let face = Face::parse(&font, 0).unwrap();
        assert_eq!(face.glyph_index('\u{301}').is_some(), has_mark);
        assert_eq!(may_shape(face, text.into()), expected);
        assert_eq!(harfrust_covers(font, text, false), expected);
    }
}

#[test]
fn a_nominal_sara_am_glyph_does_not_prove_coverage() {
    for ch in ['\u{0e33}', '\u{0eb3}'] {
        let text = ch.to_string();
        let cmap = nominal_cmap(&[ch]);
        let font = face_bytes(&cmap, &[500; 2], &[]);
        assert!(cmap_may_cover(&cmap, 2, &text, false, false));
        assert!(!may_shape(
            Face::parse(&font, 0).unwrap(),
            text.as_str().into()
        ));
        assert!(!harfrust_covers(font, &text, false));
    }
}

#[test]
fn isolated_probe_preserves_sara_am_variation_and_contextual_script_rules() {
    for (text, probe) in [
        ("ကိ", false),
        ("\u{200d}ကိ", false),
        ("कि", false),
        ("ل\u{64e}", false),
        ("\u{0e01}\u{0e34}", false),
        ("\u{0e81}\u{0eb4}", false),
        ("\u{0e33}", true),
        ("\u{0eb3}", true),
        ("❤\u{fe0f}", false),
        ("❤\u{fe0f}\u{301}", true),
        ("漢\u{e0100}", false),
        ("a\u{301}", true),
    ] {
        assert_eq!(needs_isolated_shaping_probe(text.into()), probe, "{text:?}");
    }
}

#[test]
fn variation_sequences_only_replace_their_own_scan_charset_entries() {
    let maps = |ch| ch == 'A';
    assert_eq!(
        unadvertised_variations("A\u{fe0f}\u{200d}B\u{fe0e}", false, maps),
        Some(UnadvertisedVariationCoverage {
            bases: vec![('B', '\u{fe0e}')],
            marks: Vec::new(),
        })
    );
    assert_eq!(
        unadvertised_variations("A\u{fe0f}\u{301}", false, maps),
        Some(UnadvertisedVariationCoverage {
            bases: Vec::new(),
            marks: vec!['\u{301}'],
        })
    );
}

fn heart_variation() -> Vec<u8> {
    #[rustfmt::skip]
    const TABLE: [u8; 38] = [
        0, 14, 0, 0, 0, 38, 0, 0, 0, 1,
        0, 0xfe, 0x0f, 0, 0, 0, 21, 0, 0, 0, 29,
        0, 0, 0, 1, 0, 0, b'A', 0,
        0, 0, 0, 1, 0, 0x27, 0x64, 0, 1,
    ];
    TABLE.to_vec()
}

fn cjk_variation_table() -> Vec<u8> {
    // Format 14 with 2 varSelectorRecords (10 + 2*11 = 32 bytes header):
    // - U+FE00: defaultUVSOffset = 32 (1 range: U+3002 + 0)
    // - U+FE01: nonDefaultUVSOffset = 40 (1 mapping: U+3002 -> glyph 2)
    #[rustfmt::skip]
    const TABLE: [u8; 49] = [
        0, 14, 0, 0, 0, 49, 0, 0, 0, 2,
        0, 0xfe, 0x00, 0, 0, 0, 32, 0, 0, 0, 0,
        0, 0xfe, 0x01, 0, 0, 0, 0, 0, 0, 0, 40,
        0, 0, 0, 1, 0, 0x30, 0x02, 0,
        0, 0, 0, 1, 0, 0x30, 0x02, 0, 2,
    ];
    TABLE.to_vec()
}

fn nominal_cmap(nominal: &[char]) -> Vec<u8> {
    let mappings: Vec<_> = nominal.iter().map(|&ch| (ch, 1)).collect();
    cmap(&[(3, 10, format12(&mappings))])
}

fn harfrust_covers(bytes: Vec<u8>, text: &str, rtl: bool) -> bool {
    let font = harfrust::Font::new(bytes, 0).unwrap();
    let mut buffer = Buffer::new();
    buffer.push_str(text);
    buffer.set_direction(if rtl {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    });
    buffer.guess_segment_properties();
    harfrust::shape(
        &ShaperFont::new(&font),
        &mut buffer,
        ShapeOptions::default(),
    )
    .unwrap();
    !buffer.glyph_infos().is_empty()
        && buffer
            .glyph_infos()
            .iter()
            .all(|glyph| (1..font.num_glyphs()).contains(&glyph.glyph_id))
}
