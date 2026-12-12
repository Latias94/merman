use super::{
    Catalog, TextSource, candidate_result, emoji_presentation, local_file_reference,
    optional_api_unavailable, physical_variations, unmapped_suffix,
};
use crate::catalog::CatalogBuilder;
use crate::control::{Abort, CheckpointFn, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{
    FaceMetadata, FaceProvenance, FontClassification, FontStretch, FontStyle, FontWeight, Variation,
};
use crate::platform::{FamilyQuery, FontCandidate, PlatformCatalog, PlatformFace};
use crate::query::{ClusterQuery, FontQuery, GlyphFallback, MatchSource};
use crate::registry::FontRegistry;
use crate::test_font::{TempDir, collection, font, names, put_u16, sfnt, tables};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr, slice,
    sync::Arc,
};
use ttf_parser::{Face, RawFace, Tag, fvar};
use windows::Win32::Foundation::{
    DWRITE_E_FILEFORMAT, DWRITE_E_NOFONT, DWRITE_E_UNSUPPORTEDOPERATION, E_NOINTERFACE, E_NOTIMPL,
    E_POINTER,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_E_REMOTEFONT, DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FONT_AXIS_TAG,
    DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_TAG_WIDTH, DWRITE_FONT_AXIS_VALUE,
    DWRITE_FONT_FACE_TYPE_TRUETYPE, DWRITE_FONT_FAMILY_MODEL_WEIGHT_STRETCH_STYLE,
    DWRITE_FONT_SIMULATIONS_NONE, DWRITE_READING_DIRECTION_RIGHT_TO_LEFT, DWRITE_UNICODE_RANGE,
    DWriteCreateFactory, IDWriteFactory5, IDWriteFactory6, IDWriteTextAnalysisSource,
};
use windows_core::{Error as WinError, HSTRING, Interface};

fn fvar_table(axes: &[([u8; 4], [i32; 3])]) -> Vec<u8> {
    let axis_count = u16::try_from(axes.len()).unwrap();
    let mut bytes: Vec<_> = [1, 0, 16, 2, axis_count, 20, 0, 4 + 4 * axis_count]
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .collect();
    for (index, (tag, values)) in axes.iter().enumerate() {
        bytes.extend(tag);
        bytes.extend(values.iter().flat_map(|value| (value << 16).to_be_bytes()));
        bytes.extend(0_u16.to_be_bytes());
        bytes.extend((256 + u16::try_from(index).unwrap()).to_be_bytes());
    }
    bytes
}

fn coordinate(axis: DWRITE_FONT_AXIS_TAG, value: f32) -> DWRITE_FONT_AXIS_VALUE {
    DWRITE_FONT_AXIS_VALUE {
        axisTag: axis,
        value,
    }
}

#[test]
fn variation_values_keep_only_physical_finite_axes() {
    let bytes = fvar_table(&[(*b"wght", [100, 400, 900])]);
    let table = fvar::Table::parse(&bytes).unwrap();
    let synthetic = coordinate(DWRITE_FONT_AXIS_TAG_WIDTH, 100.0);
    let weight = |value| coordinate(DWRITE_FONT_AXIS_TAG_WEIGHT, value);
    for (requested, axis_matched, expected) in [
        (1000.0, true, Some(900.0)),
        (400.0, true, Some(400.0)),
        (700.0, false, Some(700.0)),
        (400.0, false, None),
    ] {
        let variations = physical_variations(
            table,
            Some(&mut [synthetic, weight(requested)]),
            axis_matched,
        )
        .unwrap();
        assert_eq!(
            variations,
            expected.map_or_else(Vec::new, |value| vec![Variation {
                tag: *b"wght",
                value,
            }]),
        );
    }
    assert!(physical_variations(table, Some(&mut [synthetic]), true).is_none());
    assert!(physical_variations(table, Some(&mut [weight(f32::NAN)]), true).is_none());
    assert!(physical_variations(table, None, false).unwrap().is_empty());
}

#[test]
fn variation_values_use_fixed_axis_defaults_and_reject_duplicate_tags() {
    let weight = coordinate(DWRITE_FONT_AXIS_TAG_WEIGHT, 625.0);
    let bytes = fvar_table(&[(*b"wght", [100, 400, 900]), (*b"wdth", [100; 3])]);
    let table = fvar::Table::parse(&bytes).unwrap();
    assert_eq!(
        physical_variations(table, Some(&mut [weight]), true).unwrap(),
        [
            Variation {
                tag: *b"wdth",
                value: 100.0,
            },
            Variation {
                tag: *b"wght",
                value: 625.0,
            },
        ],
    );

    let bytes = fvar_table(&[(*b"wght", [100, 400, 900]); 2]);
    let table = fvar::Table::parse(&bytes).unwrap();
    assert!(physical_variations(table, Some(&mut [weight]), true).is_none());
    assert!(physical_variations(table, None, false).is_none());
}

#[test]
fn map_ranges_use_utf16_scalar_boundaries() {
    assert_eq!(unmapped_suffix("😀中", 0, 3), None);
    assert_eq!(unmapped_suffix("😀中", 1, 3), None);
    assert_eq!(unmapped_suffix("😀中", 2, 3), Some(2..3));
    assert_eq!(unmapped_suffix("😀中", 3, 3), None);
    assert_eq!(unmapped_suffix("A😀中", 1, 4), Some(1..4));
    assert_eq!(unmapped_suffix("A😀中", 2, 4), None);
    assert_eq!(unmapped_suffix("A😀中", 3, 4), Some(3..4));
}

#[test]
fn analysis_source_reports_utf16_text_locale_and_direction() {
    let text = [0x0041, 0xd83d, 0xde00, 0x4e2d];
    let locale: Vec<_> = "zh-Hant".encode_utf16().chain([0]).collect();
    let source: IDWriteTextAnalysisSource = TextSource {
        text: text.to_vec(),
        locale: locale.clone(),
        rtl: true,
    }
    .into();
    let mut pointer = ptr::null_mut();
    let mut len = 0;
    // SAFETY: The COM source owns the returned data. The out slots and read ranges are valid.
    unsafe {
        source.GetTextAtPosition(1, &mut pointer, &mut len).unwrap();
        assert_eq!(len, 3);
        assert!(!pointer.is_null());
        assert_eq!(slice::from_raw_parts(pointer, 3), &text[1..]);

        source
            .GetTextBeforePosition(3, &mut pointer, &mut len)
            .unwrap();
        assert_eq!(len, 3);
        assert!(!pointer.is_null());
        assert_eq!(slice::from_raw_parts(pointer, 3), &text[..3]);

        source.GetTextAtPosition(4, &mut pointer, &mut len).unwrap();
        assert_eq!(len, 0);
        assert!(pointer.is_null());
        assert_eq!(
            source
                .GetTextBeforePosition(3, ptr::null_mut(), &mut len)
                .unwrap_err()
                .code(),
            E_POINTER,
        );

        source.GetLocaleName(1, &mut len, &mut pointer).unwrap();
        assert_eq!(len, 3);
        assert!(!pointer.is_null());
        assert_eq!(
            slice::from_raw_parts(pointer, locale.len()),
            locale.as_slice()
        );
        assert_eq!(
            source.GetParagraphReadingDirection(),
            DWRITE_READING_DIRECTION_RIGHT_TO_LEFT,
        );

        let mut substitution = None;
        source
            .GetNumberSubstitution(1, &mut len, &mut substitution)
            .unwrap();
        assert_eq!(len, 3);
        assert!(substitution.is_none());
    }
}

#[test]
fn emoji_presentation_respects_variation_selectors() {
    for text in ["✓", "♥", "♥\u{fe0e}", "⌚\u{fe0e}", "e\u{301}", "𠮷"] {
        assert!(!emoji_presentation(text), "{text:?}");
    }
    for text in ["♥\u{fe0f}", "😀", "1\u{20e3}", "🇨🇳", "👩\u{200d}🔬"] {
        assert!(emoji_presentation(text), "{text:?}");
    }
}

#[test]
fn candidate_errors_distinguish_rejections_from_platform_failures() {
    for code in [
        DWRITE_E_NOFONT,
        DWRITE_E_REMOTEFONT,
        DWRITE_E_FILEFORMAT,
        DWRITE_E_UNSUPPORTEDOPERATION,
        E_NOTIMPL,
    ] {
        assert_eq!(
            candidate_result::<()>(Err(WinError::from_hresult(code)), "testing a candidate")
                .unwrap(),
            None,
        );
    }
    assert!(matches!(
        candidate_result::<()>(Err(WinError::from_hresult(E_POINTER)), "testing a candidate"),
        Err(Error::Platform(message)) if message.contains("testing a candidate"),
    ));
}

fn fixture_factory() -> Option<IDWriteFactory5> {
    // SAFETY: Creation returns an owned interface from an isolated DirectWrite factory.
    match unsafe { DWriteCreateFactory::<IDWriteFactory5>(DWRITE_FACTORY_TYPE_ISOLATED) } {
        Ok(factory) => Some(factory),
        Err(error) if error.code() == E_NOINTERFACE || optional_api_unavailable(&error) => None,
        Err(error) => panic!("could not open a DirectWrite fixture factory: {error}"),
    }
}

#[test]
fn local_file_evidence_rejects_in_memory_directwrite_fonts() {
    let Some(factory) = fixture_factory() else {
        return;
    };
    let bytes = font("Fonttide Memory Font", 400, &[('A', 1)]);
    // SAFETY: The font bytes and registered loader outlive the file reference and face.
    unsafe {
        let loader = factory.CreateInMemoryFontFileLoader().unwrap();
        factory.RegisterFontFileLoader(&loader).unwrap();
        let reference = loader
            .CreateInMemoryFontFileReference(
                &factory,
                bytes.as_ptr().cast(),
                bytes.len() as u32,
                None,
            )
            .unwrap();
        let face = factory
            .CreateFontFace(
                DWRITE_FONT_FACE_TYPE_TRUETYPE,
                &[Some(reference)],
                0,
                DWRITE_FONT_SIMULATIONS_NONE,
            )
            .unwrap();
        assert!(local_file_reference(&face).is_none());
        drop(face);
        factory.UnregisterFontFileLoader(&loader).unwrap();
    }
}

fn fixture_catalog(paths: &[&Path], mappings: &[(char, &str, f32)]) -> Option<Catalog> {
    let factory = fixture_factory()?;
    // SAFETY: Paths and family names are NUL terminated. Each array and interface is live for
    // its call, and the builder retains its own references to the fonts and collection.
    unsafe {
        let fonts = factory.CreateFontSetBuilder().unwrap();
        for &path in paths {
            let path = HSTRING::from(path);
            let file = factory.CreateFontFileReference(&path, None).unwrap();
            fonts.AddFontFile(&file).unwrap();
        }
        let fonts = fonts.CreateFontSet().unwrap();
        let collection = if let Ok(factory) = factory.cast::<IDWriteFactory6>() {
            factory
                .CreateFontCollectionFromFontSet(
                    &fonts,
                    DWRITE_FONT_FAMILY_MODEL_WEIGHT_STRETCH_STYLE,
                )
                .unwrap()
                .into()
        } else {
            factory
                .CreateFontCollectionFromFontSet(&fonts)
                .unwrap()
                .into()
        };
        let builder = factory.CreateFontFallbackBuilder().unwrap();
        for &(ch, family, scale) in mappings {
            let range = DWRITE_UNICODE_RANGE {
                first: u32::from(ch),
                last: u32::from(ch),
            };
            let family = HSTRING::from(family);
            builder
                .AddMapping(&[range], &[family.as_ptr()], &collection, None, None, scale)
                .unwrap();
        }
        Some(Catalog::from_interfaces(
            None,
            collection,
            builder.CreateFontFallback().unwrap(),
        ))
    }
}

fn base_metadata(weight: FontWeight) -> FaceMetadata {
    FaceMetadata {
        families: Vec::new(),
        post_script_name: None,
        weight,
        stretch: FontStretch::Normal,
        style: FontStyle::Normal,
        monospaced: false,
        classification: FontClassification::Unclassified,
        variation_axes: Vec::new(),
    }
}

fn physical_file(candidate: FontCandidate) -> (PathBuf, PlatformFace) {
    let FontCandidate::File {
        path,
        index,
        expected: face,
    } = candidate
    else {
        panic!("DirectWrite should supply a physical file candidate");
    };
    assert_eq!(index, face.index);
    assert!(path.is_absolute());
    (path, Arc::unwrap_or_clone(face))
}

fn check_file_identity(path: &Path, face: &PlatformFace) {
    let bytes = fs::read(path).unwrap();
    let raw = RawFace::parse(&bytes, face.index).unwrap();
    let identity = face.dwrite_identity.unwrap();
    assert_eq!(
        identity.last_write_time,
        fs::metadata(path).unwrap().last_write_time()
    );
    let mut digest = Sha256::new();
    for (tag, expected_len) in identity.metric_tables() {
        let bytes = raw.table(Tag::from_bytes(tag));
        assert_eq!(expected_len, bytes.map(<[u8]>::len), "{tag:?}");
        digest.update(bytes.unwrap_or_default());
    }
    let metrics: [u8; 32] = digest.finalize().into();
    assert_eq!(identity.metrics_digest, metrics);
    let fvar: Option<[u8; 32]> = raw
        .table(Tag::from_bytes(b"fvar"))
        .map(|table| Sha256::digest(table).into());
    assert_eq!(face.fvar_digest, fvar);
}

#[test]
fn family_lookup_ranks_collection_members_and_bounds_cmap_copies() {
    let temp = TempDir::new();
    let path = temp.path().join("test-family.ttc");
    let family = "Fonttide Test Family";
    let mut bold = tables(family, 700, &[('A', 1), ('B', 2)]);
    for (tag, table) in &mut bold {
        match &*tag {
            b"head" => put_u16(table, 44, 1),
            b"name" => {
                *table = names(&[
                    (1, family),
                    (2, "Bold"),
                    (4, "Fonttide Test Family Bold"),
                    (6, "FonttideTestFamily-Bold"),
                ]);
            }
            _ => {}
        }
    }
    let bytes = collection(&[font(family, 400, &[('A', 1)]), sfnt(&bold)]);
    fs::write(&path, bytes).unwrap();
    let Some(catalog) = fixture_catalog(&[&path], &[('A', family, 1.5)]) else {
        return;
    };
    let catalog = catalog.for_operation();
    let request = FontQuery {
        weight: FontWeight(510),
        ..FontQuery::default()
    };
    let query = FamilyQuery::new("fOnTtIdE tEsT fAmIlY", &request, None);
    let mut remaining = 4096;
    let candidates = catalog
        .family_candidates(&query, &NoopCheckpoint, &mut remaining)
        .unwrap();
    assert_eq!(candidates.len(), 2);
    let mut copied = 0;
    for (expected_index, candidate) in [1, 0].into_iter().zip(candidates) {
        let (file, face) = physical_file(candidate.candidate);
        assert_eq!(file.canonicalize().unwrap(), path.canonicalize().unwrap());
        assert_eq!(face.index, expected_index);
        check_file_identity(&file, &face);
        let coverage = candidate.coverage.unwrap();
        assert!(coverage.may_cover("A", false, false));
        assert_eq!(coverage.may_cover("B", false, false), expected_index == 1);
        assert!(!coverage.may_cover("中", false, false));
        copied += coverage.cmap.len();
    }
    assert_eq!(remaining, 4096 - copied);

    let candidates = catalog
        .family_candidates(&query, &NoopCheckpoint, &mut 0)
        .unwrap();
    assert_eq!(candidates.len(), 2);
    assert!(candidates.iter().all(|face| face.coverage.is_none()));

    let mut selected = Vec::new();
    catalog
        .fallback(
            "A".into(),
            Some(&base_metadata(FontWeight::BOLD)),
            None,
            &NoopCheckpoint,
            &mut |candidate| {
                let (file, face) = physical_file(candidate);
                assert_eq!(file.canonicalize().unwrap(), path.canonicalize().unwrap());
                selected.push((face.index, face.fallback_scale));
                Ok(None)
            },
        )
        .unwrap();
    assert_eq!(selected, [(1, 1.5)]);

    let stop = CheckpointFn::new(|stage| {
        assert_eq!(stage, Stage::Query);
        Err(Abort::Cancelled)
    });
    assert!(matches!(
        catalog.family_candidates(&query, &stop, &mut 0),
        Err(Error::Aborted(Abort::Cancelled)),
    ));
}

#[test]
fn modern_and_classic_fallback_probe_the_suffix_after_a_partial_utf16_mapping() {
    let temp = TempDir::new();
    let prefix = temp.path().join("prefix.ttf");
    let complete = temp.path().join("complete.ttf");
    let prefix_family = "Fonttide Prefix";
    let complete_family = "Fonttide Complete";
    fs::write(&prefix, font(prefix_family, 400, &[('𠮷', 1)])).unwrap();
    fs::write(
        &complete,
        font(complete_family, 400, &[('𠮷', 1), ('A', 2)]),
    )
    .unwrap();
    let Some(mut catalog) = fixture_catalog(
        &[&prefix, &complete],
        &[('𠮷', prefix_family, 1.0), ('A', complete_family, 1.25)],
    ) else {
        return;
    };
    let request = GlyphFallback::from("𠮷A");
    let base = base_metadata(FontWeight::NORMAL);
    for classic in [false, true] {
        if classic {
            catalog.disable_modern_fallback();
        } else if !catalog.has_modern_fallback() {
            continue;
        }
        let mut attempts = Vec::new();
        catalog
            .fallback(
                request,
                Some(&base),
                None,
                &NoopCheckpoint,
                &mut |candidate| {
                    let (path, face) = physical_file(candidate);
                    let bytes = fs::read(path).unwrap();
                    let parsed = Face::parse(&bytes, face.index).unwrap();
                    assert!(parsed.glyph_index('𠮷').is_some());
                    attempts.push((
                        face.family,
                        face.fallback_scale,
                        parsed.glyph_index('A').is_some(),
                    ));
                    Ok(None)
                },
            )
            .unwrap();
        assert_eq!(
            attempts,
            [
                (prefix_family.to_owned(), 1.0, false),
                (complete_family.to_owned(), 1.25, true)
            ],
            "classic fallback: {classic}",
        );
    }

    let stop = CheckpointFn::new(|stage| match stage {
        Stage::Fallback => Ok(()),
        Stage::Admission => Err(Abort::Cancelled),
        _ => panic!("unexpected fallback stage: {stage:?}"),
    });
    assert!(matches!(
        catalog.fallback(request, Some(&base), None, &stop, &mut |_| panic!(
            "cancelled admission"
        )),
        Err(Error::Aborted(Abort::Cancelled)),
    ));
}

#[test]
fn registry_admits_the_complete_fallback_as_an_immutable_instance() {
    let temp = TempDir::new();
    let fallback_path = temp.path().join("fallback.ttf");
    let fallback_family = "Fonttide Fallback";
    let fallback_bytes = font(fallback_family, 400, &[('𠮷', 1), ('A', 2)]);
    fs::write(&fallback_path, &fallback_bytes).unwrap();
    let Some(native) = fixture_catalog(&[&fallback_path], &[('𠮷', fallback_family, 1.25)])
    else {
        return;
    };
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
    };
    let base_family = "Fonttide Base";
    let catalog = CatalogBuilder::new()
        .with_source(font(base_family, 400, &[('A', 1)]))
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let base = registry
        .resolve(&FontQuery::new([base_family]), &NoopCheckpoint)
        .unwrap()
        .unwrap()
        .face;
    let query = ClusterQuery {
        base: Some(&base),
        ..ClusterQuery::new("𠮷A")
    };
    let selected = registry
        .resolve_fallback(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(selected.source, MatchSource::Platform);
    assert_eq!(selected.face.scale(), 1.25);
    assert_eq!(selected.face.face_index(), 0);
    assert_eq!(selected.face.bytes(), fallback_bytes);
    assert!(matches!(
        selected.face.provenance(),
        FaceProvenance::Platform { service: "DirectWrite", path: Some(path) }
            if path.canonicalize().unwrap() == fallback_path.canonicalize().unwrap()
    ));
    let fork = registry.fork_snapshot().unwrap();
    drop(registry);
    assert_eq!(
        fork.resolve_fallback(&query, &NoopCheckpoint)
            .unwrap()
            .unwrap()
            .face
            .instance_key(),
        selected.face.instance_key(),
    );
}

#[test]
fn admission_rejects_same_stamp_replacements_with_changed_metrics() {
    let temp = TempDir::new();
    let path = temp.path().join("metrics.ttf");
    let family = "Fonttide Metric Probe";
    let original = font(family, 400, &[('A', 1)]);
    fs::write(&path, &original).unwrap();
    let Some(native) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    let query = FontQuery::new([family]);
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
    };
    let catalog = CatalogBuilder::new()
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let control = CheckpointFn::new(|stage| match stage {
        Stage::Load => Err(Abort::Cancelled),
        _ => Ok(()),
    });
    assert!(matches!(
        registry.resolve(&query, &control),
        Err(Error::Aborted(Abort::Cancelled)),
    ));

    let raw = RawFace::parse(&original, 0).unwrap();
    let tables: Vec<_> = raw
        .table_records
        .into_iter()
        .map(|record| {
            let tag = record.tag.to_bytes();
            let mut bytes = raw.table(record.tag).unwrap().to_vec();
            if &tag == b"hmtx" {
                bytes[0] ^= 1;
            }
            (tag, bytes)
        })
        .collect();
    let replacement = sfnt(&tables);
    let stamp = fs::metadata(&path).unwrap().modified().unwrap();
    let raw_stamp = fs::metadata(&path).unwrap().last_write_time();
    fs::rename(&path, temp.path().join("original.ttf")).unwrap();
    fs::write(&path, replacement).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(stamp))
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().last_write_time(), raw_stamp);
    assert!(matches!(
        registry.resolve(&query, &NoopCheckpoint),
        Err(Error::SourceChanged { message, .. }) if message.contains("horizontal metrics changed")
    ));
    assert_eq!(registry.admitted_face_count(), 0);
}

fn windows_fonts() -> PathBuf {
    PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts")
}

#[test]
#[ignore = "requires installed Bahnschrift and the DirectWrite variable-font interfaces"]
fn modern_and_classic_selections_bind_the_native_variable_resource() {
    let path = windows_fonts().join("bahnschrift.ttf");
    let family = "Bahnschrift";
    let mut catalog = fixture_catalog(&[&path], &[('A', family, 1.125)]).unwrap();
    assert!(catalog.has_modern_fallback());
    let request = FontQuery {
        weight: FontWeight(625),
        ..FontQuery::default()
    };
    let query = FamilyQuery::new(family, &request, None);
    let candidates = catalog
        .family_candidates(&query, &NoopCheckpoint, &mut 0)
        .unwrap();
    let check = |candidate| {
        let (file, face) = physical_file(candidate);
        assert_eq!(file.canonicalize().unwrap(), path.canonicalize().unwrap());
        assert!(face.fvar_digest.is_some());
        check_file_identity(&file, &face);
        face
    };
    let assert_weight = |face: &PlatformFace| {
        let axis = face
            .variations
            .iter()
            .find(|axis| axis.tag == *b"wght")
            .unwrap();
        assert_eq!(axis.value, 625.0);
    };
    assert_weight(&check(candidates.into_iter().next().unwrap().candidate));

    for classic in [false, true] {
        if classic {
            catalog.disable_modern_fallback();
        }
        let base = base_metadata(if classic {
            FontWeight::NORMAL
        } else {
            FontWeight(625)
        });
        let mut attempts = 0;
        catalog
            .fallback(
                "A".into(),
                Some(&base),
                None,
                &NoopCheckpoint,
                &mut |candidate| {
                    let face = check(candidate);
                    assert_eq!(face.fallback_scale, 1.125);
                    if classic {
                        assert!(face.variations.is_empty());
                    } else {
                        assert_weight(&face);
                    }
                    attempts += 1;
                    Ok(None)
                },
            )
            .unwrap();
        assert_eq!(attempts, 1);
    }
}

#[test]
#[ignore = "requires installed Segoe UI Emoji and Segoe UI Symbol"]
fn native_fallback_orders_text_and_emoji_presentation() {
    let fonts = windows_fonts();
    let emoji = fonts.join("seguiemj.ttf");
    let symbol = fonts.join("seguisym.ttf");
    let catalog = fixture_catalog(&[&emoji, &symbol], &[('♥', "Segoe UI Emoji", 1.0)]).unwrap();
    let base = base_metadata(FontWeight::NORMAL);
    for (text, families) in [
        ("♥", ["Segoe UI Symbol", "Segoe UI Emoji"]),
        ("♥\u{fe0e}", ["Segoe UI Symbol", "Segoe UI Emoji"]),
        ("♥\u{fe0f}", ["Segoe UI Emoji", "Segoe UI Symbol"]),
    ] {
        let mut attempts = Vec::new();
        catalog
            .fallback(
                text.into(),
                Some(&base),
                None,
                &NoopCheckpoint,
                &mut |candidate| {
                    attempts.push(physical_file(candidate).1.family);
                    Ok(None)
                },
            )
            .unwrap();
        assert_eq!(attempts, families, "{text:?}");
    }
}
