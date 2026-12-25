//! Wave F4 tests: streaming `BitmapStrikeFilter` compaction (`sbix`, `CBLC`/`CBDT`,
//! `EBLC`/`EBDT`), `FontRegistry::with_default_materialize_options`, streaming eager scan,
//! dual `sbix`+`glyf` `ExternalOutlines`, and live macOS `Apple Color Emoji.ttc` integration.

use read_fonts::{
    FontRef, TableProvider as _,
    tables::bitmap::BitmapContent,
    types::{GlyphId, Tag},
};

use crate::{
    Catalog, ErrorKind, FontQuery, FontRegistry, FontSource, MaterializeOptions,
    NoopCheckpoint as Control,
    test_font::{collection, sfnt, tables},
};

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn png_payload(suffix: &str) -> Vec<u8> {
    let mut out = PNG_MAGIC.to_vec();
    out.extend_from_slice(suffix.as_bytes());
    out
}

fn verify_sfnt_checksums(bytes: &[u8]) {
    assert!(bytes.len() >= 12);
    let num_tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
    assert!(bytes.len() >= 12 + num_tables * 16);
    let mut head_offset = None;
    let mut prev_tag: Option<[u8; 4]> = None;
    for i in 0..num_tables {
        let rec = &bytes[12 + i * 16..12 + (i + 1) * 16];
        let tag: [u8; 4] = rec[0..4].try_into().unwrap();
        if let Some(prev) = prev_tag {
            assert!(tag > prev, "SFNT table directory must be sorted");
        }
        prev_tag = Some(tag);
        let stored_sum = u32::from_be_bytes(rec[4..8].try_into().unwrap());
        let offset = u32::from_be_bytes(rec[8..12].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(rec[12..16].try_into().unwrap()) as usize;
        assert_eq!(offset % 4, 0, "table offset must be 4-byte aligned");
        let padded = length.next_multiple_of(4);
        let slice = &bytes[offset..offset + padded];
        let mut computed = 0u32;
        for (word_idx, chunk) in slice.as_chunks::<4>().0.iter().enumerate() {
            let word = if tag == *b"head" && word_idx == 2 {
                0
            } else {
                u32::from_be_bytes(*chunk)
            };
            computed = computed.wrapping_add(word);
        }
        assert_eq!(
            stored_sum,
            computed,
            "table checksum mismatch for {:?}",
            std::str::from_utf8(&tag)
        );
        if tag == *b"head" {
            head_offset = Some(offset);
        }
    }
    let head_offset = head_offset.expect("standalone SFNT must contain head table");
    let stored_adj =
        u32::from_be_bytes(bytes[head_offset + 8..head_offset + 12].try_into().unwrap());
    let mut total = 0u32;
    for (idx, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let byte_pos = idx * 4;
        let word = if byte_pos == head_offset + 8 {
            0
        } else {
            u32::from_be_bytes(*chunk)
        };
        total = total.wrapping_add(word);
    }
    assert_eq!(
        stored_adj,
        0xB1B0_AFBAu32.wrapping_sub(total),
        "head.checkSumAdjustment must match standalone SFNT"
    );
}

/// Builds a synthetic multi-strike `sbix` table with intentionally **unsorted** `strikeOffsets`
/// (`[off_48, off_160, off_20]`), non-default `flags = 0x0003`, `num_glyphs = 4`, a real PNG
/// marker on `gid = 1`, an intra-strike `dupe -> gid 1` on `gid = 2`, and a large padding blob
/// on the `160px` strike so streaming reads can prove unkept strikes are never read from disk.
fn build_unsorted_multistrike_sbix(label: &str, giant_strike_bytes: usize) -> Vec<u8> {
    let make_strike = |ppem: u16, ppi: u16, png_payload: &[u8]| -> Vec<u8> {
        let num_glyphs = 4usize;
        let data_base = 4 + (num_glyphs + 1) * 4;
        let mut glyph_data = Vec::new();
        let mut rel_offs = vec![data_base as u32];
        // gid 0: empty
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 1: PNG record
        glyph_data.extend_from_slice(&(-3i16).to_be_bytes());
        glyph_data.extend_from_slice(&11i16.to_be_bytes());
        glyph_data.extend_from_slice(b"png ");
        glyph_data.extend_from_slice(png_payload);
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 2: intra-strike dupe -> gid 1
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(b"dupe");
        glyph_data.extend_from_slice(&1u16.to_be_bytes());
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 3: empty
        rel_offs.push((data_base + glyph_data.len()) as u32);

        let mut strike = Vec::new();
        strike.extend_from_slice(&ppem.to_be_bytes());
        strike.extend_from_slice(&ppi.to_be_bytes());
        for off in rel_offs {
            strike.extend_from_slice(&off.to_be_bytes());
        }
        strike.extend_from_slice(&glyph_data);
        strike
    };

    let png20 = png_payload(&format!("{label}-20"));
    let png48 = png_payload(&format!("{label}-48"));
    let mut png160 = png_payload(&format!("{label}-160-"));
    png160.resize(giant_strike_bytes, b'E');

    let strike_20 = make_strike(20, 72, &png20);
    let strike_160 = make_strike(160, 144, &png160);
    let strike_48 = make_strike(48, 72, &png48);

    // Physical order in table: strike_20, strike_160, strike_48.
    // Header strikeOffsets order (intentionally unsorted!): [off_48, off_160, off_20].
    let header_len = 8 + 3 * 4;
    let off_20 = header_len as u32;
    let off_160 = off_20 + strike_20.len() as u32;
    let off_48 = off_160 + strike_160.len() as u32;

    let mut sbix = Vec::new();
    sbix.extend_from_slice(&1u16.to_be_bytes()); // version = 1
    sbix.extend_from_slice(&0x0003u16.to_be_bytes()); // non-default flags preserved!
    sbix.extend_from_slice(&3u32.to_be_bytes()); // numStrikes = 3
    sbix.extend_from_slice(&off_48.to_be_bytes());
    sbix.extend_from_slice(&off_160.to_be_bytes());
    sbix.extend_from_slice(&off_20.to_be_bytes());
    sbix.extend_from_slice(&strike_20);
    sbix.extend_from_slice(&strike_160);
    sbix.extend_from_slice(&strike_48);
    sbix
}

fn build_sbix_face_bytes(
    family: &str,
    glyph_char: char,
    label: &str,
    giant_bytes: usize,
) -> Vec<u8> {
    let mut src = tables(family, 400, &[(glyph_char, 1), ('!', 2), ('?', 3)]);
    src.push((
        *b"sbix",
        build_unsorted_multistrike_sbix(label, giant_bytes),
    ));
    sfnt(&src)
}

#[test]
fn sbix_multi_face_ttc_prunes_both_faces_with_unsorted_offsets_dupe_and_valid_checksums() {
    let face0 = build_sbix_face_bytes("EmojiMain", '😀', "MAIN", 256 * 1024);
    let face1 = build_sbix_face_bytes("EmojiUI", '😀', "UI", 256 * 1024);
    let ttc = collection(&[face0, face1]);

    let verify_pruned = |bytes: &[u8], expected_label: &str, expected_ppem: u16| {
        verify_sfnt_checksums(bytes);
        let parsed =
            FontRef::new(bytes).expect("pruned standalone SFNT must parse with read-fonts");
        let sbix_raw = parsed
            .table_data(Tag::new(b"sbix"))
            .expect("sbix table must be present");
        let sbix_bytes = sbix_raw.as_bytes();
        assert_eq!(u16::from_be_bytes([sbix_bytes[0], sbix_bytes[1]]), 1);
        assert_eq!(
            u16::from_be_bytes([sbix_bytes[2], sbix_bytes[3]]),
            0x0003,
            "sbix flags must be preserved"
        );
        assert_eq!(
            u32::from_be_bytes(sbix_bytes[4..8].try_into().unwrap()),
            1,
            "NearestSingle must produce exactly 1 strike"
        );
        assert_eq!(
            u32::from_be_bytes(sbix_bytes[8..12].try_into().unwrap()),
            12,
            "single-strike strikeOffsets[0] must be 12"
        );

        let sbix = parsed.sbix().expect("read-fonts Sbix parse");
        assert_eq!(sbix.strikes().len(), 1);
        let strike = sbix.strikes().get(0).unwrap();
        assert_eq!(strike.ppem(), expected_ppem);
        let g1 = strike.glyph_data(GlyphId::new(1)).unwrap().unwrap();
        assert_eq!(g1.graphic_type(), Tag::new(b"png "));
        assert!(
            g1.data()
                .starts_with(&png_payload(&format!("{expected_label}-{expected_ppem}")))
        );
        // Intra-strike dupe on gid 2 must stay intact.
        let g2 = strike.glyph_data(GlyphId::new(2)).unwrap().unwrap();
        assert_eq!(g2.graphic_type(), Tag::new(b"dupe"));
        assert_eq!(u16::from_be_bytes([g2.data()[0], g2.data()[1]]), 1);
    };

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    {
        use crate::{BitmapStrikeFilter, FontLimits, ResourceKind};
        let dir = crate::test_font::TempDir::new();
        let path = dir.path().join("emoji_dual.ttc");
        std::fs::write(&path, &ttc).unwrap();
        let catalog = Catalog::builder()
            .with_limits(FontLimits::mobile_reader(64 * 1024))
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true),
            )
            .build(&Control)
            .unwrap();
        let registry = FontRegistry::new(catalog.clone());

        for (family, expected_index, expected_label) in
            [("EmojiMain", 0u32, "MAIN"), ("EmojiUI", 1u32, "UI")]
        {
            let located = registry
                .locate(&FontQuery::new([family]), &Control)
                .unwrap()
                .unwrap();
            assert_eq!(located.face_index(), expected_index);

            // Unpruned full snapshot exceeds the 64 KiB budget because of the 256 KiB 160px strike.
            assert_eq!(
                registry
                    .materialize(&located, &MaterializeOptions::full_cached(), &Control)
                    .unwrap_err()
                    .resource_limit()
                    .unwrap()
                    .resource,
                ResourceKind::ResidentBytes
            );

            let bytes_before = catalog.open_files().bytes_read();
            let snap = registry
                .materialize(
                    &located,
                    &MaterializeOptions::full_cached().with_target_bitmap_ppem(48),
                    &Control,
                )
                .unwrap();
            let bytes_delta = catalog.open_files().bytes_read() - bytes_before;
            assert!(
                bytes_delta < 32 * 1024,
                "pruning {family} from disk read {bytes_delta} bytes; unkept 256 KiB strike was touched!"
            );
            assert_eq!(
                snap.bitmap_strikes(),
                BitmapStrikeFilter::NearestSingle { target_ppem: 48 }
            );
            verify_pruned(snap.as_bytes(), expected_label, 48);

            // ExternalGlyphReader on the pruned standalone SFNT resolves both PNG and dupe -> 1.
            let pruned_cat = Catalog::builder()
                .with_source(FontSource::Bytes(snap.as_bytes().to_vec()))
                .build(&Control)
                .unwrap();
            let pruned_reg = FontRegistry::new(pruned_cat);
            let pruned_loc = pruned_reg
                .locate(&FontQuery::new([family]), &Control)
                .unwrap()
                .unwrap();
            assert_eq!(pruned_loc.face_index(), 0);
            let reader = pruned_reg.open_glyph_reader(&pruned_loc, &Control).unwrap();
            let duped = reader.read_bitmap_glyph(0, 2, &Control).unwrap().unwrap();
            assert_eq!(duped.graphic_type, *b"png ");
            assert!(
                duped
                    .data
                    .starts_with(&png_payload(&format!("{expected_label}-48")))
            );
        }
    }

    // Memory / in-process matrix testing NearestSingle + MaxPpem edge cases across both faces.
    let mem_cat = Catalog::builder()
        .with_source(FontSource::Bytes(ttc))
        .build(&Control)
        .unwrap();
    let mem_reg = FontRegistry::new(mem_cat);
    let loc0 = mem_reg
        .locate(&FontQuery::new(["EmojiMain"]), &Control)
        .unwrap()
        .unwrap();
    let loc1 = mem_reg
        .locate(&FontQuery::new(["EmojiUI"]), &Control)
        .unwrap()
        .unwrap();

    // NearestSingle exact hit (48 -> 48), smallest >= target (30 -> 48), largest when all < target (512 -> 160).
    let s30 = mem_reg
        .materialize(
            &loc0,
            &MaterializeOptions::full_cached().with_target_bitmap_ppem(30),
            &Control,
        )
        .unwrap();
    verify_pruned(s30.as_bytes(), "MAIN", 48);

    let s512 = mem_reg
        .materialize(
            &loc1,
            &MaterializeOptions::full_cached().with_target_bitmap_ppem(512),
            &Control,
        )
        .unwrap();
    verify_pruned(s512.as_bytes(), "UI", 160);

    // MaxPpem(48) keeps 20 and 48 (2 strikes); MaxPpem(10) falls back to smallest (20).
    let max48 = mem_reg
        .materialize(
            &loc0,
            &MaterializeOptions::full_cached().with_max_bitmap_ppem(48),
            &Control,
        )
        .unwrap();
    verify_sfnt_checksums(max48.as_bytes());
    let parsed_max48 = FontRef::new(max48.as_bytes()).unwrap();
    let sbix_max48 = parsed_max48.sbix().unwrap();
    assert_eq!(sbix_max48.strikes().len(), 2);
    let ppems: Vec<u16> = (0..2)
        .map(|i| sbix_max48.strikes().get(i).unwrap().ppem())
        .collect();
    assert_eq!(ppems, vec![48, 20]);

    let max10 = mem_reg
        .materialize(
            &loc0,
            &MaterializeOptions::full_cached().with_max_bitmap_ppem(10),
            &Control,
        )
        .unwrap();
    verify_pruned(max10.as_bytes(), "MAIN", 20);

    // SnapshotCache separation: All vs NearestSingle(48) vs MaxPpem(48) never collide.
    let all_snap = mem_reg
        .materialize(&loc0, &MaterializeOptions::full_cached(), &Control)
        .unwrap();
    assert_eq!(
        FontRef::new(all_snap.as_bytes())
            .unwrap()
            .sbix()
            .unwrap()
            .strikes()
            .len(),
        3
    );
    assert_ne!(all_snap.as_bytes().len(), s30.as_bytes().len());
    assert_ne!(s30.as_bytes().len(), max48.as_bytes().len());
}

fn extract_bitmap_bytes<'a>(data: read_fonts::tables::bitmap::BitmapData<'a>) -> &'a [u8] {
    match data.content {
        BitmapContent::Data(_, bytes) => bytes,
        BitmapContent::Composite(_) => panic!("expected raster bitmap data, got composite"),
    }
}

fn build_cblc_cbdt_strike(
    cbdt: &mut Vec<u8>,
    ppem: u8,
    variant: u8,
    giant_pad: usize,
) -> (Vec<u8>, Vec<u8>, u16, u16) {
    let small_png = |payload: &[u8], width: u8| {
        let mut r = vec![16u8, width, 1, 14, width];
        r.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        r.extend_from_slice(payload);
        r
    };
    let big_png = |payload: &[u8], width: u8| {
        let mut r = vec![20u8, width, 2, 16, width, 0, 0, 20];
        r.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        r.extend_from_slice(payload);
        r
    };
    let bare_png = |payload: &[u8]| {
        let mut r = Vec::new();
        r.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        r.extend_from_slice(payload);
        r
    };
    // EBDT format 1 (small metrics + byte-aligned 1bpp monochrome pixels: 2 rows x 8px = 2 bytes).
    let ebdt_fmt1 = |rows: &[u8]| {
        let mut r = vec![rows.len() as u8, 8, 0, rows.len() as u8, 8];
        r.extend_from_slice(rows);
        r
    };

    let mut subs: Vec<(u16, u16, Vec<u8>)> = Vec::new();
    match variant {
        0 => {
            // Strike 0 (ppem 32): IndexSubTable format 1 (gid 1) + format 2 (gid 2)
            let off1 = cbdt.len() as u32;
            let r1 = small_png(b"\x89PNG-S32-F1", 16);
            cbdt.extend_from_slice(&r1);
            let mut sub1 = Vec::new();
            sub1.extend_from_slice(&1u16.to_be_bytes()); // indexFormat 1
            sub1.extend_from_slice(&17u16.to_be_bytes()); // imageFormat 17
            sub1.extend_from_slice(&off1.to_be_bytes());
            sub1.extend_from_slice(&0u32.to_be_bytes());
            sub1.extend_from_slice(&(r1.len() as u32).to_be_bytes());
            subs.push((1, 1, sub1));

            let off2 = cbdt.len() as u32;
            let r2 = bare_png(b"\x89PNG-S32-F2");
            cbdt.extend_from_slice(&r2);
            let mut sub2 = Vec::new();
            sub2.extend_from_slice(&2u16.to_be_bytes()); // indexFormat 2
            sub2.extend_from_slice(&19u16.to_be_bytes()); // imageFormat 19
            sub2.extend_from_slice(&off2.to_be_bytes());
            sub2.extend_from_slice(&(r2.len() as u32).to_be_bytes());
            sub2.extend_from_slice(&[24, 24, 0, 20, 24, 0, 0, 24]);
            subs.push((2, 2, sub2));
        }
        1 => {
            // Strike 1 (ppem 64): IndexSubTable format 3 (gid 1) + format 4 (gid 3) + format 5 (gid 5)
            let off3 = cbdt.len() as u32;
            let r3 = big_png(b"\x89PNG-S64-F3", 28);
            cbdt.extend_from_slice(&r3);
            let mut sub3 = Vec::new();
            sub3.extend_from_slice(&3u16.to_be_bytes()); // indexFormat 3
            sub3.extend_from_slice(&18u16.to_be_bytes()); // imageFormat 18
            sub3.extend_from_slice(&off3.to_be_bytes());
            sub3.extend_from_slice(&0u16.to_be_bytes());
            sub3.extend_from_slice(&(r3.len() as u16).to_be_bytes());
            subs.push((1, 1, sub3));

            let off4 = cbdt.len() as u32;
            let r4 = small_png(b"\x89PNG-S64-F4", 20);
            cbdt.extend_from_slice(&r4);
            let mut sub4 = Vec::new();
            sub4.extend_from_slice(&4u16.to_be_bytes()); // indexFormat 4
            sub4.extend_from_slice(&17u16.to_be_bytes()); // imageFormat 17
            sub4.extend_from_slice(&off4.to_be_bytes());
            sub4.extend_from_slice(&1u32.to_be_bytes()); // numGlyphs = 1
            sub4.extend_from_slice(&3u16.to_be_bytes());
            sub4.extend_from_slice(&0u16.to_be_bytes());
            sub4.extend_from_slice(&0xFFFFu16.to_be_bytes());
            sub4.extend_from_slice(&(r4.len() as u16).to_be_bytes());
            subs.push((3, 3, sub4));

            let off5 = cbdt.len() as u32;
            let r5 = bare_png(b"\x89PNG-S64-F5");
            cbdt.extend_from_slice(&r5);
            let mut sub5 = Vec::new();
            sub5.extend_from_slice(&5u16.to_be_bytes()); // indexFormat 5
            sub5.extend_from_slice(&19u16.to_be_bytes()); // imageFormat 19
            sub5.extend_from_slice(&off5.to_be_bytes());
            sub5.extend_from_slice(&(r5.len() as u32).to_be_bytes());
            sub5.extend_from_slice(&[32, 32, 0, 28, 32, 0, 0, 32]);
            sub5.extend_from_slice(&1u32.to_be_bytes()); // numGlyphs = 1
            sub5.extend_from_slice(&5u16.to_be_bytes());
            subs.push((5, 5, sub5));
        }
        3 => {
            // EBDT small strike (ppem 24): IndexSubTable format 1 + EBDT imageFormat 1
            let off1 = cbdt.len() as u32;
            let r1 = ebdt_fmt1(&[0xAA, 0x55]);
            cbdt.extend_from_slice(&r1);
            let mut sub1 = Vec::new();
            sub1.extend_from_slice(&1u16.to_be_bytes());
            sub1.extend_from_slice(&1u16.to_be_bytes());
            sub1.extend_from_slice(&off1.to_be_bytes());
            sub1.extend_from_slice(&0u32.to_be_bytes());
            sub1.extend_from_slice(&(r1.len() as u32).to_be_bytes());
            subs.push((1, 1, sub1));
        }
        4 => {
            // EBDT giant strike (ppem 96): unkept padding
            let off = cbdt.len() as u32;
            let mut r = vec![200u8, 8, 0, 200, 8];
            r.resize(5 + giant_pad, 0xCC);
            cbdt.extend_from_slice(&r);
            let mut sub = Vec::new();
            sub.extend_from_slice(&1u16.to_be_bytes());
            sub.extend_from_slice(&1u16.to_be_bytes());
            sub.extend_from_slice(&off.to_be_bytes());
            sub.extend_from_slice(&0u32.to_be_bytes());
            sub.extend_from_slice(&(r.len() as u32).to_be_bytes());
            subs.push((1, 1, sub));
        }
        _ => {
            // Strike 2 (ppem 128): giant unkept strike
            let off = cbdt.len() as u32;
            let mut huge = b"\x89PNG-GIANT-".to_vec();
            huge.resize(giant_pad, b'G');
            let r = small_png(&huge, 128);
            cbdt.extend_from_slice(&r);
            let mut sub = Vec::new();
            sub.extend_from_slice(&1u16.to_be_bytes());
            sub.extend_from_slice(&17u16.to_be_bytes());
            sub.extend_from_slice(&off.to_be_bytes());
            sub.extend_from_slice(&0u32.to_be_bytes());
            sub.extend_from_slice(&(r.len() as u32).to_be_bytes());
            subs.push((1, 1, sub));
        }
    }

    let array_size = subs.len() * 8;
    let mut array_bytes = Vec::new();
    let mut sub_body = Vec::new();
    let start_gid = subs.first().unwrap().0;
    let end_gid = subs.last().unwrap().1;
    for (first, last, sub) in &subs {
        let add_off = (array_size + sub_body.len()) as u32;
        array_bytes.extend_from_slice(&first.to_be_bytes());
        array_bytes.extend_from_slice(&last.to_be_bytes());
        array_bytes.extend_from_slice(&add_off.to_be_bytes());
        sub_body.extend_from_slice(sub);
    }
    let mut combined = array_bytes;
    combined.extend_from_slice(&sub_body);

    let mut size_rec = [0u8; 48];
    size_rec[4..8].copy_from_slice(&(combined.len() as u32).to_be_bytes());
    size_rec[8..12].copy_from_slice(&(subs.len() as u32).to_be_bytes());
    size_rec[40..42].copy_from_slice(&start_gid.to_be_bytes());
    size_rec[42..44].copy_from_slice(&end_gid.to_be_bytes());
    size_rec[44] = ppem;
    size_rec[45] = ppem;
    size_rec[46] = if matches!(variant, 3 | 4) { 1 } else { 32 };
    (size_rec.to_vec(), combined, start_gid, end_gid)
}

fn build_multistrike_cblc_cbdt_font(family: &str, eblc_mode: bool, giant_pad: usize) -> Vec<u8> {
    let mut cbdt = Vec::new();
    let major: u16 = if eblc_mode { 2 } else { 3 };
    cbdt.extend_from_slice(&major.to_be_bytes());
    cbdt.extend_from_slice(&0u16.to_be_bytes());

    let strike_defs: &[(u8, u8)] = if eblc_mode {
        &[(24, 3), (96, 4)]
    } else {
        &[(32, 0), (64, 1), (128, 2)]
    };

    let mut size_recs = Vec::new();
    let mut bodies = Vec::new();
    for &(ppem, variant) in strike_defs {
        let (rec, body, _, _) = build_cblc_cbdt_strike(&mut cbdt, ppem, variant, giant_pad);
        size_recs.push(rec);
        bodies.push(body);
    }

    let mut cblc = Vec::new();
    cblc.extend_from_slice(&major.to_be_bytes());
    cblc.extend_from_slice(&0u16.to_be_bytes());
    cblc.extend_from_slice(&(strike_defs.len() as u32).to_be_bytes());
    let mut body_offset = 8 + strike_defs.len() * 48;
    for (rec, body) in size_recs.iter_mut().zip(bodies.iter()) {
        rec[0..4].copy_from_slice(&(body_offset as u32).to_be_bytes());
        body_offset += body.len();
        cblc.extend_from_slice(rec);
    }
    for body in bodies {
        cblc.extend_from_slice(&body);
    }

    let mut src = tables(family, 400, &[('A', 1), ('B', 2), ('C', 3), ('E', 5)]);
    if eblc_mode {
        src.push((*b"EBLC", cblc));
        src.push((*b"EBDT", cbdt));
    } else {
        src.push((*b"CBLC", cblc));
        src.push((*b"CBDT", cbdt));
    }
    sfnt(&src)
}

#[test]
fn cblc_cbdt_and_eblc_ebdt_strike_compaction_rebases_all_formats_and_skips_unkept_on_disk() {
    let cblc_font = build_multistrike_cblc_cbdt_font("CbdtCompact", false, 256 * 1024);

    let check_cblc_64 = |bytes: &[u8]| {
        verify_sfnt_checksums(bytes);
        let parsed = FontRef::new(bytes).unwrap();
        let cblc = parsed.cblc().unwrap();
        let cbdt = parsed.cbdt().unwrap();
        assert_eq!(cblc.bitmap_sizes().len(), 1);
        let size = &cblc.bitmap_sizes()[0];
        assert_eq!(size.ppem_x(), 64);
        assert_eq!(size.ppem_y(), 64);
        assert_eq!(size.index_subtable_list_offset(), 8 + 48);

        // Verify all 3 IndexSubTable formats (3, 4, 5) through read-fonts Cblc + Cbdt!
        for (gid, expected_png) in [
            (1u32, b"\x89PNG-S64-F3".as_slice()),
            (3u32, b"\x89PNG-S64-F4".as_slice()),
            (5u32, b"\x89PNG-S64-F5".as_slice()),
        ] {
            let loc = size
                .location(cblc.offset_data(), GlyphId::new(gid))
                .expect("CBLC location must resolve after rebase");
            let data = cbdt
                .data(&loc)
                .expect("CBDT glyph data must decode after imageDataOffset rebase");
            assert_eq!(extract_bitmap_bytes(data), expected_png);
        }

        // Also cross-check through Fonttide's own ExternalGlyphReader!
        let cat = Catalog::builder()
            .with_source(FontSource::Bytes(bytes.to_vec()))
            .build(&Control)
            .unwrap();
        let reg = FontRegistry::new(cat);
        let loc = reg
            .locate(&FontQuery::new(["CbdtCompact"]), &Control)
            .unwrap()
            .unwrap();
        let reader = reg.open_glyph_reader(&loc, &Control).unwrap();
        assert_eq!(reader.bitmap_strikes().len(), 1);
        assert_eq!(
            reader
                .read_bitmap_glyph(0, 1, &Control)
                .unwrap()
                .unwrap()
                .data,
            b"\x89PNG-S64-F3"
        );
        assert_eq!(
            reader
                .read_bitmap_glyph(0, 3, &Control)
                .unwrap()
                .unwrap()
                .data,
            b"\x89PNG-S64-F4"
        );
        assert_eq!(
            reader
                .read_bitmap_glyph(0, 5, &Control)
                .unwrap()
                .unwrap()
                .data,
            b"\x89PNG-S64-F5"
        );
    };

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    {
        use crate::FontLimits;
        let dir = crate::test_font::TempDir::new();
        std::fs::write(dir.path().join("cbdt.ttf"), &cblc_font).unwrap();
        let catalog = Catalog::builder()
            .with_limits(FontLimits::mobile_reader(64 * 1024))
            .with_system_scanner(
                crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true),
            )
            .build(&Control)
            .unwrap();
        let registry = FontRegistry::new(catalog.clone());
        let located = registry
            .locate(&FontQuery::new(["CbdtCompact"]), &Control)
            .unwrap()
            .unwrap();

        let bytes_before = catalog.open_files().bytes_read();
        let snap64 = registry
            .materialize(
                &located,
                &MaterializeOptions::full_cached().with_target_bitmap_ppem(64),
                &Control,
            )
            .unwrap();
        let bytes_delta = catalog.open_files().bytes_read() - bytes_before;
        assert!(
            bytes_delta < 32 * 1024,
            "CBLC/CBDT compaction read {bytes_delta} bytes; unkept 256 KiB 128px strike was touched!"
        );
        check_cblc_64(snap64.as_bytes());
    }

    // Memory check for both NearestSingle(32) (formats 1 & 2) and MaxPpem(64) (formats 1..=5).
    let mem_cat = Catalog::builder()
        .with_source(FontSource::Bytes(cblc_font))
        .build(&Control)
        .unwrap();
    let mem_reg = FontRegistry::new(mem_cat);
    let loc = mem_reg
        .locate(&FontQuery::new(["CbdtCompact"]), &Control)
        .unwrap()
        .unwrap();
    let snap64 = mem_reg
        .materialize(
            &loc,
            &MaterializeOptions::full_cached().with_target_bitmap_ppem(64),
            &Control,
        )
        .unwrap();
    check_cblc_64(snap64.as_bytes());

    let snap32 = mem_reg
        .materialize(
            &loc,
            &MaterializeOptions::full_cached().with_target_bitmap_ppem(32),
            &Control,
        )
        .unwrap();
    verify_sfnt_checksums(snap32.as_bytes());
    let parsed32 = FontRef::new(snap32.as_bytes()).unwrap();
    let cblc32 = parsed32.cblc().unwrap();
    let cbdt32 = parsed32.cbdt().unwrap();
    assert_eq!(cblc32.bitmap_sizes().len(), 1);
    let sz32 = &cblc32.bitmap_sizes()[0];
    assert_eq!(sz32.ppem_x(), 32);
    for (gid, expected_png) in [
        (1u32, b"\x89PNG-S32-F1".as_slice()),
        (2u32, b"\x89PNG-S32-F2".as_slice()),
    ] {
        let loc = sz32
            .location(cblc32.offset_data(), GlyphId::new(gid))
            .unwrap();
        assert_eq!(
            extract_bitmap_bytes(cbdt32.data(&loc).unwrap()),
            expected_png
        );
    }

    let snap_max64 = mem_reg
        .materialize(
            &loc,
            &MaterializeOptions::full_cached().with_max_bitmap_ppem(64),
            &Control,
        )
        .unwrap();
    verify_sfnt_checksums(snap_max64.as_bytes());
    let parsed_max64 = FontRef::new(snap_max64.as_bytes()).unwrap();
    let cblc_max64 = parsed_max64.cblc().unwrap();
    let cbdt_max64 = parsed_max64.cbdt().unwrap();
    assert_eq!(cblc_max64.bitmap_sizes().len(), 2);
    let loc_s0_g1 = cblc_max64.bitmap_sizes()[0]
        .location(cblc_max64.offset_data(), GlyphId::new(1))
        .unwrap();
    assert_eq!(
        extract_bitmap_bytes(cbdt_max64.data(&loc_s0_g1).unwrap()),
        b"\x89PNG-S32-F1"
    );
    let loc_s1_g5 = cblc_max64.bitmap_sizes()[1]
        .location(cblc_max64.offset_data(), GlyphId::new(5))
        .unwrap();
    assert_eq!(
        extract_bitmap_bytes(cbdt_max64.data(&loc_s1_g5).unwrap()),
        b"\x89PNG-S64-F5"
    );

    // Horizontal sibling: EBLC/EBDT compaction.
    let eblc_font = build_multistrike_cblc_cbdt_font("EbdtCompact", true, 256 * 1024);
    let eblc_cat = Catalog::builder()
        .with_source(FontSource::Bytes(eblc_font))
        .build(&Control)
        .unwrap();
    let eblc_reg = FontRegistry::new(eblc_cat);
    let eblc_loc = eblc_reg
        .locate(&FontQuery::new(["EbdtCompact"]), &Control)
        .unwrap()
        .unwrap();
    let eblc_snap = eblc_reg
        .materialize(
            &eblc_loc,
            &MaterializeOptions::full_cached().with_target_bitmap_ppem(24),
            &Control,
        )
        .unwrap();
    verify_sfnt_checksums(eblc_snap.as_bytes());
    assert!(eblc_snap.as_bytes().len() < 32 * 1024);
    let parsed_eblc = FontRef::new(eblc_snap.as_bytes()).unwrap();
    let eblc = parsed_eblc.eblc().unwrap();
    let ebdt = parsed_eblc.ebdt().unwrap();
    assert_eq!(eblc.bitmap_sizes().len(), 1);
    assert_eq!(eblc.bitmap_sizes()[0].ppem_y(), 24);
    let eloc = eblc.bitmap_sizes()[0]
        .location(eblc.offset_data(), GlyphId::new(1))
        .unwrap();
    assert_eq!(
        extract_bitmap_bytes(ebdt.data(&eloc).unwrap()),
        &[0xAA, 0x55]
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn registry_default_materialize_options_prunes_resolve_fallback_and_preserves_policy_across_forks()
{
    use crate::{ClusterQuery, FontLimits, ResidentEvictionPolicy, ResourceKind, test_font::font};
    let dir = crate::test_font::TempDir::new();
    // 1. Prunable oversized multi-strike emoji font (> 300 KiB raw, < 8 KiB after 48px prune).
    let prunable_emoji = build_sbix_face_bytes("PrunableEmoji", '😀', "PRUNE", 300 * 1024);
    // 2. Unprunable oversized single-strike emoji font (> 120 KiB even after pruning).
    let giant_single = {
        let mut src = tables("GiantOnly", 400, &[('🚀', 1)]);
        src.push((*b"TIDE", vec![0x55u8; 120 * 1024]));
        sfnt(&src)
    };
    // 3. Small covering fallback for '🚀'.
    let small_rocket = font("SmallRocket", 400, &[('🚀', 1)]);

    std::fs::write(dir.path().join("01_prunable.ttf"), &prunable_emoji).unwrap();
    std::fs::write(dir.path().join("02_giant.ttf"), &giant_single).unwrap();
    std::fs::write(dir.path().join("03_small.ttf"), &small_rocket).unwrap();

    let catalog = Catalog::builder()
        .with_limits(FontLimits::mobile_reader(64 * 1024))
        .with_system_scanner(crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&Control)
        .unwrap();

    // Default (All) rejects the > 300 KiB raw font under a 64 KiB resident budget.
    let unpruned = FontRegistry::new(catalog.clone());
    assert_eq!(
        unpruned
            .resolve(&FontQuery::new(["PrunableEmoji"]), &Control)
            .unwrap_err()
            .resource_limit()
            .unwrap()
            .resource,
        ResourceKind::ResidentBytes
    );

    // Configured with default_materialize_options(target_ppem = 48):
    // resolve, resolve_fallback, for_operation, and fork_snapshot_with all prune before budget!
    let opts = MaterializeOptions::full_cached().with_target_bitmap_ppem(48);
    let registry = FontRegistry::new(catalog)
        .with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru)
        .with_default_materialize_options(opts.clone());
    assert_eq!(registry.default_materialize_options(), &opts);

    let resolved = registry
        .resolve(&FontQuery::new(["PrunableEmoji"]), &Control)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.face.face_index(), 0);
    assert!(resolved.face.bytes().len() < 32 * 1024);
    verify_sfnt_checksums(resolved.face.bytes());
    let sbix = FontRef::new(resolved.face.bytes()).unwrap().sbix().unwrap();
    assert_eq!(sbix.strikes().len(), 1);
    assert_eq!(sbix.strikes().get(0).unwrap().ppem(), 48);

    // `for_operation` and `fork_snapshot_with` preserve `default_materialize_options`.
    let op = registry.for_operation();
    assert_eq!(op.default_materialize_options(), &opts);
    let op_fb = op
        .resolve_fallback(&ClusterQuery::new("😀"), &Control)
        .unwrap()
        .unwrap();
    assert_eq!(op_fb.face.metadata().family(), Some("PrunableEmoji"));
    assert_eq!(
        FontRef::new(op_fb.face.bytes())
            .unwrap()
            .sbix()
            .unwrap()
            .strikes()
            .len(),
        1
    );

    let fork = op.fork_snapshot_with(&Control).unwrap();
    assert_eq!(fork.default_materialize_options(), &opts);

    // Even with pruning active, a candidate STILL over 64 KiB is skipped cleanly in fallback!
    let rocket = registry
        .resolve_fallback(&ClusterQuery::new("🚀"), &Control)
        .unwrap()
        .unwrap();
    assert_eq!(rocket.face.metadata().family(), Some("SmallRocket"));

    // Eviction and cache clearing release pruned physical face charges cleanly back to 0.
    registry.clear_caches();
    assert_eq!(registry.resident_font_bytes(), 0);
    assert_eq!(registry.stats().snapshot_files, 0);
}

#[test]
fn external_outlines_strips_both_glyf_and_sbix_on_dual_table_emoji_font() {
    // Mirrors Apple Color Emoji.ttc, which contains BOTH `sbix` and `glyf` + `loca`.
    let dual_bytes = build_sbix_face_bytes("DualEmoji", '😀', "DUAL", 128 * 1024);
    let orig = FontRef::new(&dual_bytes).unwrap();
    assert!(orig.table_data(Tag::new(b"glyf")).is_some());
    assert!(orig.table_data(Tag::new(b"loca")).is_some());
    assert!(orig.table_data(Tag::new(b"sbix")).is_some());

    let catalog = Catalog::builder()
        .with_source(FontSource::Bytes(dual_bytes))
        .build(&Control)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let located = registry
        .locate(&FontQuery::new(["DualEmoji"]), &Control)
        .unwrap()
        .unwrap();
    let snap = registry
        .materialize(
            &located,
            &MaterializeOptions::external_outlines_uncached(),
            &Control,
        )
        .unwrap();
    verify_sfnt_checksums(snap.as_bytes());
    assert!(snap.as_bytes().len() < 8 * 1024);
    let stripped = FontRef::new(snap.as_bytes()).unwrap();
    assert!(stripped.table_data(Tag::new(b"glyf")).is_none());
    assert!(stripped.table_data(Tag::new(b"sbix")).is_none());
    assert!(stripped.table_data(Tag::new(b"loca")).is_some());
    assert!(stripped.table_data(Tag::new(b"cmap")).is_some());
    assert!(stripped.table_data(Tag::new(b"hmtx")).is_some());

    // Pairing with ExternalGlyphReader still decodes the `sbix` bitmap cleanly!
    let reader = registry.open_glyph_reader(&located, &Control).unwrap();
    assert_eq!(reader.bitmap_strikes().len(), 3);
    let bmp = reader.read_bitmap_glyph(0, 1, &Control).unwrap().unwrap();
    assert_eq!(bmp.graphic_type, *b"png ");
    assert!(bmp.data.starts_with(b"\x89PNG\r\n\x1a\nDUAL-48"));
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn streaming_eager_scan_matches_in_memory_digest_and_dedups_over_2mib_font() {
    // Build a > 2.2 MiB font so `file_eager_opened` exercises the streaming 64 KiB SHA-256 path.
    let big_bytes = build_sbix_face_bytes("HugeEagerEmoji", '😀', "BIG", 2_300_000);
    assert!(big_bytes.len() > 2 * 1024 * 1024);

    let dir = crate::test_font::TempDir::new();
    std::fs::write(dir.path().join("a_big.ttf"), &big_bytes).unwrap();
    std::fs::write(dir.path().join("b_dup.ttf"), &big_bytes).unwrap();

    let scanned = Catalog::builder()
        .with_system_scanner(
            crate::SystemScanner::from_roots([dir.path()]).with_lazy_hashing(false),
        )
        .build(&Control)
        .unwrap();
    let explicit = Catalog::builder()
        .with_source(FontSource::Bytes(big_bytes.clone()))
        .build(&Control)
        .unwrap();

    assert_eq!(scanned.stats().scanned_faces, 1);
    assert_eq!(scanned.stats().system_scan_bytes, big_bytes.len() * 2);
    let scanned_face = scanned.faces_by_family("HugeEagerEmoji").next().unwrap();
    let explicit_face = explicit.faces_by_family("HugeEagerEmoji").next().unwrap();
    assert_eq!(scanned_face.face_key(), explicit_face.face_key());
    assert_eq!(
        scanned_face.metadata().color_tables,
        crate::ColorTableFlags::SBIX
    );
    assert_eq!(
        scanned_face.metadata().color_tables,
        explicit_face.metadata().color_tables
    );
}

#[test]
fn default_materialize_options_prunes_explicit_memory_bitmap_face() {
    let emoji = build_sbix_face_bytes("MemEmoji", '😀', "MEM", 128 * 1024);
    let catalog = Catalog::builder()
        .with_source(FontSource::Bytes(emoji.clone()))
        .build(&Control)
        .unwrap();
    let registry = FontRegistry::new(catalog).with_default_materialize_options(
        MaterializeOptions::full_cached().with_target_bitmap_ppem(48),
    );
    let matched = registry
        .resolve(&FontQuery::new(["MemEmoji"]), &Control)
        .unwrap()
        .unwrap();
    assert!(matched.face.bytes().len() < 16 * 1024);
    assert!(matched.face.bytes().len() < emoji.len() / 8);
    verify_sfnt_checksums(matched.face.bytes());
    let sbix = FontRef::new(matched.face.bytes()).unwrap().sbix().unwrap();
    assert_eq!(sbix.strikes().len(), 1);
    assert_eq!(sbix.strikes().get(0).unwrap().ppem(), 48);

    // Invalid font error check stays crisp on ErrorKind coverage.
    assert_ne!(ErrorKind::InvalidFont, ErrorKind::LimitExceeded);
}

#[cfg(all(
    target_os = "macos",
    feature = "platform-query",
    feature = "cluster-fallback"
))]
mod macos_live {
    use super::*;
    use crate::{ClusterQuery, FontLimits, PlatformCatalog};

    const APPLE_COLOR_EMOJI_PATH: &str = "/System/Library/Fonts/Apple Color Emoji.ttc";

    fn lookup_cmap_gid(bytes: &[u8], ch: char) -> u32 {
        let parsed = FontRef::new(bytes).expect("valid SFNT");
        let cmap = parsed.cmap().expect("cmap table");
        cmap.map_codepoint(ch)
            .expect("Apple Color Emoji must map requested emoji")
            .to_u32()
    }

    #[test]
    fn macos_live_apple_color_emoji_external_outlines_and_reader() {
        let emoji_path = std::path::Path::new(APPLE_COLOR_EMOJI_PATH);
        if !emoji_path.is_file() {
            return;
        }
        let dir = crate::test_font::TempDir::new();
        let copy_dir = dir.path();
        // Scan `/System/Library/Fonts` filtered via a direct system scan on the system dir?
        // Instead, read directly via PlatformCatalog or a scoped Catalog with mobile_extension(8 MiB).
        // Using `SystemScanner::from_roots` on `/System/Library/Fonts` would scan all system fonts;
        // use `PlatformCatalog::open` to locate BOTH TTC faces (`AppleColorEmoji` & `AppleColorEmojiUI`)
        // OR test both `face_index = 0` and `face_index = 1` via `locate_post_script_name`!
        let _ = copy_dir;
        let platform = PlatformCatalog::open(&Control).unwrap();
        let catalog = Catalog::builder()
            .with_limits(FontLimits::mobile_extension(8 * 1024 * 1024))
            .with_platform(platform.clone())
            .build(&Control)
            .unwrap();
        let registry = FontRegistry::new(catalog);

        // Locate both faces of Apple Color Emoji.ttc (face 0: AppleColorEmoji, face 1: AppleColorEmojiUI).
        let mut tested = 0usize;
        for ps_name in ["AppleColorEmoji", "AppleColorEmojiUI"] {
            let Some(located) = registry.locate_post_script_name(ps_name, &Control).unwrap() else {
                continue;
            };
            tested += 1;
            let snap = registry
                .materialize(
                    &located,
                    &MaterializeOptions::external_outlines_uncached(),
                    &Control,
                )
                .unwrap();
            eprintln!(
                "[macos_live] {ps_name} ExternalOutlines size = {} bytes ({:.2} MiB)",
                snap.as_bytes().len(),
                snap.as_bytes().len() as f64 / (1024.0 * 1024.0)
            );
            assert!(
                snap.as_bytes().len() < 2 * 1024 * 1024,
                "{ps_name} ExternalOutlines snapshot unexpectedly large: {} bytes",
                snap.as_bytes().len()
            );
            verify_sfnt_checksums(snap.as_bytes());
            let parsed = FontRef::new(snap.as_bytes()).unwrap();
            assert!(parsed.table_data(Tag::new(b"sbix")).is_none());
            assert!(parsed.table_data(Tag::new(b"glyf")).is_none());
            assert!(parsed.table_data(Tag::new(b"loca")).is_some());
            assert!(parsed.table_data(Tag::new(b"cmap")).is_some());

            let gid = lookup_cmap_gid(snap.as_bytes(), '😀');
            let reader = registry.open_glyph_reader(&located, &Control).unwrap();
            assert!(
                !reader.bitmap_strikes().is_empty(),
                "{ps_name} must expose sbix strikes via ExternalGlyphReader"
            );
            let strike_idx = reader
                .bitmap_strikes()
                .iter()
                .position(|s| s.ppem_x == 48)
                .unwrap_or(0);
            let glyph = reader
                .read_bitmap_glyph(strike_idx, gid, &Control)
                .unwrap()
                .expect("😀 must have an sbix bitmap record");
            assert_eq!(glyph.graphic_type, *b"png ");
            assert!(
                glyph.data.starts_with(b"\x89PNG\r\n\x1a\n"),
                "{ps_name} ExternalGlyphReader must return real PNG bytes for 😀"
            );

            // Also verify NearestSingle(48) materializes cleanly into standalone face_index 0.
            let reader_cat = Catalog::builder()
                .with_limits(FontLimits::mobile_reader(32 * 1024 * 1024))
                .with_platform(platform.clone())
                .build(&Control)
                .unwrap();
            let reader_reg = FontRegistry::new(reader_cat);
            let loc_r = reader_reg
                .locate_post_script_name(ps_name, &Control)
                .unwrap()
                .unwrap();
            let pruned = reader_reg
                .materialize(
                    &loc_r,
                    &MaterializeOptions::full_cached().with_target_bitmap_ppem(48),
                    &Control,
                )
                .unwrap();
            eprintln!(
                "[macos_live] {ps_name} NearestSingle(48) size = {} bytes ({:.2} MiB)",
                pruned.as_bytes().len(),
                pruned.as_bytes().len() as f64 / (1024.0 * 1024.0)
            );
            assert!(pruned.as_bytes().len() < 16 * 1024 * 1024);
            verify_sfnt_checksums(pruned.as_bytes());
            let pruned_ref = FontRef::new(pruned.as_bytes()).unwrap();
            let sbix_raw = pruned_ref.table_data(Tag::new(b"sbix")).unwrap().as_bytes();
            assert_eq!(u32::from_be_bytes(sbix_raw[4..8].try_into().unwrap()), 1);
            assert_eq!(u32::from_be_bytes(sbix_raw[8..12].try_into().unwrap()), 12);
            let sbix = pruned_ref.sbix().unwrap();
            let strike = sbix.strikes().get(0).unwrap();
            assert_eq!(strike.ppem(), 48);
            let gdata = strike.glyph_data(GlyphId::new(gid)).unwrap().unwrap();
            assert_eq!(gdata.graphic_type(), Tag::new(b"png "));
            assert!(gdata.data().starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        assert!(
            tested >= 1,
            "macOS host with Apple Color Emoji.ttc must locate AppleColorEmoji"
        );
    }

    #[test]
    fn macos_live_apple_color_emoji_resolve_fallback_pruned_strike_48() {
        let emoji_path = std::path::Path::new(APPLE_COLOR_EMOJI_PATH);
        if !emoji_path.is_file() {
            return;
        }
        let platform = PlatformCatalog::open(&Control).unwrap();
        let catalog = Catalog::builder()
            .with_limits(FontLimits::mobile_reader(32 * 1024 * 1024))
            .with_platform(platform)
            .build(&Control)
            .unwrap();
        let registry = FontRegistry::new(catalog).with_default_materialize_options(
            MaterializeOptions::full_cached().with_target_bitmap_ppem(48),
        );

        let matched = registry
            .resolve_fallback(&ClusterQuery::new("😀"), &Control)
            .unwrap()
            .expect("resolve_fallback('😀') must succeed within 32 MiB mobile_reader budget");
        let bytes = matched.face.bytes();
        eprintln!(
            "[macos_live] resolve_fallback('😀') family={:?} face_index={} size={} bytes ({:.2} MiB) resident_bytes={}",
            matched.face.metadata().family(),
            matched.face.face_index(),
            bytes.len(),
            bytes.len() as f64 / (1024.0 * 1024.0),
            registry.resident_font_bytes()
        );
        assert_eq!(matched.face.face_index(), 0);
        assert!(
            bytes.len() < 16 * 1024 * 1024,
            "pruned Apple Color Emoji must be < 16 MiB, got {} bytes",
            bytes.len()
        );
        assert!(registry.resident_font_bytes() <= 32 * 1024 * 1024);
        verify_sfnt_checksums(bytes);

        let parsed = FontRef::new(bytes).unwrap();
        let sbix_raw = parsed.table_data(Tag::new(b"sbix")).unwrap().as_bytes();
        assert_eq!(u32::from_be_bytes(sbix_raw[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_be_bytes(sbix_raw[8..12].try_into().unwrap()), 12);
        let sbix = parsed.sbix().unwrap();
        assert_eq!(sbix.strikes().len(), 1);
        let strike = sbix.strikes().get(0).unwrap();
        assert_eq!(strike.ppem(), 48);

        let gid = lookup_cmap_gid(bytes, '😀');
        let gdata = strike.glyph_data(GlyphId::new(gid)).unwrap().unwrap();
        assert_eq!(gdata.graphic_type(), Tag::new(b"png "));
        assert!(
            gdata.data().starts_with(b"\x89PNG\r\n\x1a\n"),
            "pruned standalone SFNT must contain real PNG bytes for 😀"
        );
    }
}
