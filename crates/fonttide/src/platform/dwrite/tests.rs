use super::{
    Catalog, TextSource, candidate_result, emoji_presentation, local_file_reference,
    optional_api_unavailable, physical_variations, unmapped_suffix,
};
use crate::budget::FontLimits;
use crate::catalog::CatalogBuilder;
use crate::control::{Abort, CheckpointFn, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{
    FaceMetadata, FaceProvenance, FontClassification, FontStretch, FontStyle, FontWeight, Variation,
};
use crate::platform::{FamilyQuery, FontCandidate, PlatformCatalog, PlatformFace};
use crate::query::{ClusterQuery, FontQuery, GlyphFallback, MatchSource};
use crate::registry::FontRegistry;
use crate::sfnt::{FvarTable, ParsedFace as Face, RawFace};
use crate::test_font::{TempDir, collection, font, names, put_u16, sfnt, tables};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr, slice,
    sync::Arc,
};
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
    let table = FvarTable::parse(&bytes).unwrap();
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
    let table = FvarTable::parse(&bytes).unwrap();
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
    let table = FvarTable::parse(&bytes).unwrap();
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
        color_tables: crate::face::ColorTableFlags::NONE,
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
        let bytes = raw.table(tag);
        assert_eq!(expected_len, bytes.map(<[u8]>::len), "{tag:?}");
        digest.update(bytes.unwrap_or_default());
    }
    let metrics: [u8; 32] = digest.finalize().into();
    assert_eq!(identity.metrics_digest, metrics);
    let fvar: Option<[u8; 32]> = raw.table(b"fvar").map(|table| Sha256::digest(table).into());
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
    let limits = FontLimits::default();
    let mut remaining = 4096;
    let (candidates, _) = catalog
        .family_candidates(&query, &limits, &NoopCheckpoint, &mut remaining)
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

    let (candidates, _) = catalog
        .family_candidates(&query, &limits, &NoopCheckpoint, &mut 0)
        .unwrap();
    assert_eq!(candidates.len(), 2);
    assert!(candidates.iter().all(|face| face.coverage.is_none()));

    let mut selected = Vec::new();
    catalog
        .fallback(
            "A".into(),
            Some(&base_metadata(FontWeight::BOLD)),
            None,
            crate::DisplayDensity::Standard,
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
        catalog.family_candidates(&query, &limits, &stop, &mut 0),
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
                crate::DisplayDensity::Standard,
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
        catalog.fallback(
            request,
            Some(&base),
            None,
            crate::DisplayDensity::Standard,
            &stop,
            &mut |_| panic!("cancelled admission")
        ),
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
        display_density: crate::DisplayDensity::Standard,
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
        display_density: crate::DisplayDensity::Standard,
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
        .table_records()
        .iter()
        .map(|record| {
            let tag = record.tag().to_be_bytes();
            let mut bytes = raw.table(&tag).unwrap().to_vec();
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
    let (candidates, _) = catalog
        .family_candidates(&query, &FontLimits::default(), &NoopCheckpoint, &mut 0)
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
                crate::DisplayDensity::Standard,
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
                crate::DisplayDensity::Standard,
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

fn localized_name_table(english: &str, zh_cn: &str, ps: &str) -> Vec<u8> {
    // Under `DWRITE_FONT_FAMILY_MODEL_WEIGHT_STRETCH_STYLE`, DirectWrite indexes the typographic
    // family (`name` ID 16) when present and misses legacy localized aliases (`name` ID 1), so
    // `zh_cn` exercises the `localized_aliases` fallback index directly.
    let records: &[(u16, u16, &str)] = &[
        (0x0409, 1, "Fonttide Legacy Alias"),
        (0x0409, 2, "Regular"),
        (0x0409, 4, english),
        (0x0409, 6, ps),
        (0x0409, 16, english),
        (0x0409, 17, "Regular"),
        (0x0804, 1, zh_cn),
    ];
    let mut strings = Vec::new();
    let mut entries = Vec::with_capacity(records.len());
    for &(lang_id, name_id, text) in records {
        let offset = u16::try_from(strings.len()).unwrap();
        let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let len = u16::try_from(encoded.len()).unwrap();
        strings.extend_from_slice(&encoded);
        entries.push((3_u16, 1_u16, lang_id, name_id, len, offset));
    }
    let header_len = 6 + entries.len() * 12;
    let mut table = Vec::with_capacity(header_len + strings.len());
    table.extend_from_slice(&0_u16.to_be_bytes());
    table.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
    table.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
    for (plat, enc, lang, id, len, off) in entries {
        for value in [plat, enc, lang, id, len, off] {
            table.extend_from_slice(&value.to_be_bytes());
        }
    }
    table.extend_from_slice(&strings);
    table
}

#[test]
fn localized_aliases_and_negative_misses_survive_for_operation_and_clear_on_invalidation() {
    let temp = TempDir::new();
    let path = temp.path().join("localized-alias.ttf");
    let english = "Fonttide Alias Base";
    let localized = "方体测试别名";
    let mut font_tables = tables(english, 400, &[('A', 1), ('中', 2)]);
    for (tag, data) in &mut font_tables {
        if tag == b"name" {
            *data = localized_name_table(english, localized, "FonttideAliasBase-Regular");
        }
    }
    fs::write(&path, sfnt(&font_tables)).unwrap();
    let Some(parent) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    // Exercise the legacy fallback path when `IDWriteFontCollection1::GetFontSet()` is unavailable.
    parent.disable_font_set();
    let limits = FontLimits::default();
    let req = FontQuery::default();

    // Cancelled lookup on a cold cache must not poison localized_aliases or missing_families.
    let cancel = CheckpointFn::new(|_| Err(Abort::Cancelled));
    assert!(matches!(
        parent.for_operation().family_candidates(
            &FamilyQuery::new("Songti SC", &req, None),
            &limits,
            &cancel,
            &mut 0
        ),
        Err(Error::Aborted(Abort::Cancelled))
    ));
    assert_eq!(parent.alias_build_count(), 0);

    // Tight metadata budget on a cold cache must fail without caching a false negative or
    // poisoning `localized_aliases`.
    let zero_meta = FontLimits {
        max_metadata_bytes: 0,
        ..FontLimits::default()
    };
    assert!(matches!(
        parent
            .for_operation()
            .family_candidates(&FamilyQuery::new("Songti SC", &req, None), &zero_meta, &NoopCheckpoint, &mut 0),
        Err(Error::Limit(limit)) if limit.resource == crate::budget::ResourceKind::MetadataBytes
    ));
    let builds_after_failed_budget = parent.alias_build_count();

    // First real miss populates localized_aliases once and caches negative misses across for_operation().
    for missing in ["Songti SC", "PingFang SC", "STSong", "songti sc"] {
        let op = parent.for_operation();
        let (candidates, _) = op
            .family_candidates(
                &FamilyQuery::new(missing, &req, None),
                &limits,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap();
        assert!(candidates.is_empty(), "expected miss for {missing}");
    }
    assert_eq!(
        parent.alias_build_count(),
        builds_after_failed_budget + 1,
        "localized_aliases must be built once across consecutive for_operation() calls"
    );

    // Resolving the localized CJK alias hits the shared warm alias index without rebuilding.
    let (alias_hits, _) = parent
        .for_operation()
        .family_candidates(
            &FamilyQuery::new(localized, &req, None),
            &limits,
            &NoopCheckpoint,
            &mut 0,
        )
        .unwrap();
    assert_eq!(alias_hits.len(), 1);
    assert_eq!(parent.alias_build_count(), builds_after_failed_budget + 1);

    // Tight metadata budget must still be enforced on warm shared hits AND cached negative misses.
    for family in [localized, "Songti SC"] {
        assert!(matches!(
            parent
                .for_operation()
                .family_candidates(&FamilyQuery::new(family, &req, None), &zero_meta, &NoopCheckpoint, &mut 0),
            Err(Error::Limit(limit)) if limit.resource == crate::budget::ResourceKind::MetadataBytes
        ));
    }

    // `without_localized_aliases` and `reset_for_invalidation` clear caches on the returned handle
    // without mutating existing parent/operation clones.
    let invalidated = parent.without_localized_aliases();
    assert_eq!(invalidated.alias_build_count(), 0);
    assert_eq!(parent.alias_build_count(), builds_after_failed_budget + 1);
    assert_eq!(
        invalidated
            .family_candidates(
                &FamilyQuery::new(localized, &req, None),
                &limits,
                &NoopCheckpoint,
                &mut 0
            )
            .unwrap()
            .0
            .len(),
        1
    );
    assert_eq!(invalidated.alias_build_count(), 1);
    assert_eq!(parent.alias_build_count(), builds_after_failed_budget + 1);

    let reset = parent.reset_for_invalidation();
    assert_eq!(reset.alias_build_count(), 0);
    assert_eq!(parent.alias_build_count(), builds_after_failed_budget + 1);
}

#[test]
fn concurrent_missing_family_lookups_build_localized_aliases_once() {
    let temp = TempDir::new();
    let path = temp.path().join("concurrent-alias.ttf");
    fs::write(&path, font("Fonttide Concurrent", 400, &[('A', 1)])).unwrap();
    let Some(parent) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    parent.disable_font_set();
    let limits = FontLimits::default();
    let req = FontQuery::default();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for idx in 0..4 {
            let op = parent.for_operation();
            let barrier = &barrier;
            let limits = &limits;
            let req = &req;
            scope.spawn(move || {
                barrier.wait();
                let name = format!("FonttideMissingConcurrent-{idx}");
                let (hits, _) = op
                    .family_candidates(
                        &FamilyQuery::new(&name, req, None),
                        limits,
                        &NoopCheckpoint,
                        &mut 0,
                    )
                    .unwrap();
                assert!(hits.is_empty());
            });
        }
    });
    assert_eq!(
        parent.alias_build_count(),
        1,
        "single-flight builder must prevent duplicate concurrent alias scans"
    );
}

#[test]
fn system_directwrite_retains_aliases_across_operations_and_pins_post_script_baseline() {
    let parent = Catalog::new().unwrap();
    let limits = FontLimits::default();
    let req = FontQuery::default();

    // PostScript-only operation must pin the collection baseline so refresh() has a baseline.
    let ps_op = parent.for_operation();
    let _ = ps_op
        .post_script_candidates("FonttideNonexistentPS-987654", &NoopCheckpoint)
        .unwrap();
    let (_, changed) = ps_op.refresh(&NoopCheckpoint).unwrap();
    assert!(!changed);

    // Immediate refresh on a freshly opened catalog (verifying the `check_for_updates = false`
    // startup handle against the synchronized handle) and repeated refreshes on the SAME parent
    // handle must all be no-ops and only compute the inventory fingerprint at most once.
    let (refreshed, parent_changed) = parent.refresh(&NoopCheckpoint).unwrap();
    assert!(!parent_changed);
    let checks_after_first = parent.fingerprint_check_count();
    let (_, second_changed) = parent.refresh(&NoopCheckpoint).unwrap();
    assert!(!second_changed);
    let (_, third_changed) = refreshed.refresh(&NoopCheckpoint).unwrap();
    assert!(!third_changed);
    assert_eq!(
        parent.fingerprint_check_count(),
        checks_after_first,
        "subsequent refresh() calls on the original parent handle must hit O(1) COM identity"
    );

    // Trimming caches (gentle and aggressive) keeps the DirectWrite service warm and usable.
    parent.trim_caches(false);
    parent.trim_caches(true);
    let (_, after_trim_changed) = parent.refresh(&NoopCheckpoint).unwrap();
    assert!(!after_trim_changed);

    // Refresh observes cooperative cancellation checkpoints.
    let token = crate::CancellationToken::new();
    token.cancel();
    assert_eq!(
        parent.refresh(&token).err().unwrap().kind(),
        crate::ErrorKind::Cancelled
    );

    // On Windows 10+ (`IDWriteFontCollection1::GetFontSet()`), missing EPUB/CJK family names must
    // resolve via DirectWrite's in-memory font-set index with zero face-table scans and zero
    // alias-index metadata bytes.
    let zero_meta = FontLimits {
        max_metadata_bytes: 0,
        ..FontLimits::default()
    };
    assert!(
        refreshed
            .family_candidates(
                &FamilyQuery::new("FonttideEpubMissing-ParentFirst-0", &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap()
            .0
            .is_empty()
    );
    for missing in [
        "FonttideEpubMissing-SongtiSC-1",
        "FonttideEpubMissing-PingFangSC-2",
        "FonttideEpubMissing-STSong-3",
        "FonttideEpubMissing-SongtiSC-1",
    ] {
        let op = refreshed.for_operation();
        let (hits, alias_bytes) = op
            .family_candidates(
                &FamilyQuery::new(missing, &req, None),
                &limits,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap();
        assert!(hits.is_empty());
        assert_eq!(alias_bytes, 0);
    }
    assert_eq!(refreshed.alias_build_count(), 0);

    // Explicit invalidation must preserve the pending update-check flag across `for_operation()`
    // until the first collection lookup completes, then clear it back to the fast path.
    let reset = refreshed.reset_for_invalidation();
    assert!(reset.has_pending_update_check());
    let derived = reset.for_operation();
    assert!(derived.has_pending_update_check());
    let _ = derived
        .family_candidates(
            &FamilyQuery::new("FonttideEpubMissing-AfterReset-4", &req, None),
            &zero_meta,
            &NoopCheckpoint,
            &mut 0,
        )
        .unwrap();
    assert!(!derived.has_pending_update_check());
    assert!(!reset.has_pending_update_check());
}

fn extended_localized_name_table(entries: &[(u16, u16, &str)]) -> Vec<u8> {
    let mut strings = Vec::new();
    let mut records = Vec::with_capacity(entries.len());
    for &(lang_id, name_id, text) in entries {
        let offset = u16::try_from(strings.len()).unwrap();
        let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let len = u16::try_from(encoded.len()).unwrap();
        strings.extend_from_slice(&encoded);
        records.push((3_u16, 1_u16, lang_id, name_id, len, offset));
    }
    let header_len = 6 + records.len() * 12;
    let mut table = Vec::with_capacity(header_len + strings.len());
    table.extend_from_slice(&0_u16.to_be_bytes());
    table.extend_from_slice(&u16::try_from(records.len()).unwrap().to_be_bytes());
    table.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
    for (plat, enc, lang, id, len, off) in records {
        for value in [plat, enc, lang, id, len, off] {
            table.extend_from_slice(&value.to_be_bytes());
        }
    }
    table.extend_from_slice(&strings);
    table
}

#[test]
fn font_set_resolves_localized_aliases_without_scanning_and_caches_canonical_paths() {
    let temp = TempDir::new();
    let regular_path = temp.path().join("fontset-regular.ttf");
    let bold_path = temp.path().join("fontset-bold.ttf");
    let english = "Fonttide FontSet Family";
    let mut regular_tables = tables(english, 400, &[('A', 1), ('中', 2)]);
    for (tag, data) in &mut regular_tables {
        if tag == b"name" {
            *data = extended_localized_name_table(&[
                (0x0409, 1, "Fonttide Legacy Alias"),
                (0x0409, 2, "Regular"),
                (0x0409, 4, "Fonttide FontSet Family Regular"),
                (0x0409, 6, "FonttideFontSet-Regular"),
                (0x0409, 16, english),
                (0x0409, 17, "Regular"),
                (0x0409, 21, "Fonttide WWS Alias"),
                (0x0804, 1, "方体内存索引别名"),
                (0x0407, 1, "Über Schrift"),
            ]);
        }
    }
    let mut bold_tables = tables(english, 700, &[('A', 1), ('中', 2)]);
    for (tag, data) in &mut bold_tables {
        match &*tag {
            b"head" => put_u16(data, 44, 1),
            b"name" => {
                *data = extended_localized_name_table(&[
                    (0x0409, 1, "Fonttide Legacy Alias"),
                    (0x0409, 2, "Bold"),
                    (0x0409, 4, "Fonttide FontSet Family Bold"),
                    (0x0409, 6, "FonttideFontSet-Bold"),
                    (0x0409, 16, english),
                    (0x0409, 17, "Bold"),
                    (0x0409, 21, "Fonttide WWS Alias"),
                    (0x0804, 1, "方体粗体专属别名"),
                ]);
            }
            _ => {}
        }
    }
    fs::write(&regular_path, sfnt(&regular_tables)).unwrap();
    fs::write(&bold_path, sfnt(&bold_tables)).unwrap();
    let Some(parent) = fixture_catalog(
        &[&regular_path, &bold_path],
        &[('A', english, 1.0), ('中', english, 1.0)],
    ) else {
        return;
    };
    let req = FontQuery::default();
    let zero_meta = FontLimits {
        max_metadata_bytes: 0,
        ..FontLimits::default()
    };

    // Cancelled lookup must not poison negative misses.
    let cancel = CheckpointFn::new(|_| Err(Abort::Cancelled));
    assert!(matches!(
        parent.for_operation().family_candidates(
            &FamilyQuery::new("PingFang SC", &req, None),
            &zero_meta,
            &cancel,
            &mut 0
        ),
        Err(Error::Aborted(Abort::Cancelled))
    ));

    // Missing EPUB families must miss with 0 metadata bytes and 0 legacy alias scans.
    for missing in [
        "PingFang SC",
        "Songti SC",
        "STSong",
        "方正书宋",
        "pingfang sc",
    ] {
        let (hits, alias_bytes) = parent
            .for_operation()
            .family_candidates(
                &FamilyQuery::new(missing, &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap();
        assert!(hits.is_empty(), "unexpected hit for {missing}");
        assert_eq!(alias_bytes, 0);
    }

    // Legacy ID 1, WWS ID 21, zh-CN ID 1, and German Unicode case-folded aliases must all hit via
    // `IDWriteFontSet::GetMatchingFonts2` without triggering `build_localized_alias_index`.
    for (query_name, expected_count) in [
        ("Fonttide Legacy Alias", 2),
        ("fonttide legacy alias", 2),
        ("Fonttide WWS Alias", 2),
        ("方体内存索引别名", 1),
        ("über schrift", 1),
        ("ÜBER SCHRIFT", 1),
        ("方体粗体专属别名", 1),
    ] {
        let (hits, alias_bytes) = parent
            .for_operation()
            .family_candidates(
                &FamilyQuery::new(query_name, &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap();
        assert_eq!(
            hits.len(),
            expected_count,
            "unexpected hit count for {query_name}"
        );
        assert_eq!(alias_bytes, 0);
        if query_name == "方体粗体专属别名" {
            let (file, _) = physical_file(hits.into_iter().next().unwrap().candidate);
            assert_eq!(
                file.canonicalize().unwrap(),
                bold_path.canonicalize().unwrap()
            );
        }
    }
    assert_eq!(parent.alias_build_count(), 0);

    // Non-ASCII spellings that fold differently under Unicode `UniCase` vs DirectWrite (for
    // example U+017F long s `ſ` vs ASCII `s`) must NEVER poison an installed primary family or
    // legacy alias in the negative miss cache.
    assert!(
        parent
            .for_operation()
            .family_candidates(
                &FamilyQuery::new("Fonttide Font\u{017f}et Family", &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap()
            .0
            .is_empty()
    );
    assert_eq!(
        parent
            .for_operation()
            .family_candidates(
                &FamilyQuery::new(english, &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap()
            .0
            .len(),
        2,
        "miss on U+017F spelling must not poison installed primary family"
    );
    assert!(
        parent
            .for_operation()
            .family_candidates(
                &FamilyQuery::new("Fonttide Legacy Alia\u{017f}", &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap()
            .0
            .is_empty()
    );
    assert_eq!(
        parent
            .for_operation()
            .family_candidates(
                &FamilyQuery::new("Fonttide Legacy Alias", &req, None),
                &zero_meta,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap()
            .0
            .len(),
        2,
        "miss on U+017F spelling must not poison installed legacy alias"
    );

    // Snapshot-aligned PostScript lookup must work directly via `snapshot.active_font_set()`.
    let ps_hits = parent
        .for_operation()
        .post_script_candidates("FonttideFontSet-Bold", &NoopCheckpoint)
        .unwrap();
    assert_eq!(ps_hits.len(), 1);
    let (ps_file, _) = physical_file(ps_hits.into_iter().next().unwrap().candidate);
    assert_eq!(
        ps_file.canonicalize().unwrap(),
        bold_path.canonicalize().unwrap()
    );

    // Repeated fallback probes across `for_operation()` must reuse cached canonical paths.
    let base = base_metadata(FontWeight::NORMAL);
    for _ in 0..3 {
        let mut seen = 0usize;
        parent
            .for_operation()
            .fallback(
                "A".into(),
                Some(&base),
                None,
                crate::DisplayDensity::Standard,
                &NoopCheckpoint,
                &mut |_| {
                    seen += 1;
                    Ok(None)
                },
            )
            .unwrap();
        assert!(seen >= 1);
    }
    assert_eq!(
        parent.canonicalize_call_count(),
        1,
        "fallback probes for the same file and stamp must reuse the cached canonical path"
    );
    let invalidated = parent.without_localized_aliases();
    assert_eq!(invalidated.canonicalize_call_count(), 0);

    // A zero-cost `IDWriteFontSet` negative miss must NOT inherit `MetadataBytes` cost if a
    // different query on the same snapshot later builds the legacy alias index.
    let (hits, meta) = parent
        .for_operation()
        .family_candidates(
            &FamilyQuery::new("FonttideZeroCostModernMiss", &req, None),
            &zero_meta,
            &NoopCheckpoint,
            &mut 0,
        )
        .unwrap();
    assert!(hits.is_empty());
    assert_eq!(meta, 0);
    parent.set_font_set_disabled(true);
    let _ = parent
        .for_operation()
        .family_candidates(
            &FamilyQuery::new("FonttideOtherLegacyMiss", &req, None),
            &FontLimits::default(),
            &NoopCheckpoint,
            &mut 0,
        )
        .unwrap();
    assert_eq!(parent.alias_build_count(), 1);
    parent.set_font_set_disabled(false);
    let (hits_after, meta_after) = parent
        .for_operation()
        .family_candidates(
            &FamilyQuery::new("FonttideZeroCostModernMiss", &req, None),
            &zero_meta,
            &NoopCheckpoint,
            &mut 0,
        )
        .unwrap();
    assert!(hits_after.is_empty());
    assert_eq!(
        meta_after, 0,
        "modern font-set negative miss must stay zero-cost even after legacy index is built"
    );
}

#[test]
fn preflight_bytes_are_preserved_when_native_probe_aborts() {
    let temp = TempDir::new();
    let path = temp.path().join("preflight-abort.ttf");
    let family = "Fonttide Preflight Abort";
    fs::write(&path, font(family, 400, &[('A', 1)])).unwrap();
    let Some(native) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
        display_density: crate::DisplayDensity::Standard,
    };
    let catalog = CatalogBuilder::new()
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Allow the first few Stage::Load checkpoints so `opened.probe()` reads font tables and
    // charges `preflight_bytes`, then abort mid-load.
    let load_checks = std::cell::Cell::new(0usize);
    let abort_mid_load = CheckpointFn::new(|stage| {
        if stage == Stage::Load {
            let next = load_checks.get() + 1;
            load_checks.set(next);
            if next >= 6 {
                return Err(Abort::Cancelled);
            }
        }
        Ok(())
    });
    assert!(matches!(
        registry.resolve(&FontQuery::new([family]), &abort_mid_load),
        Err(Error::Aborted(Abort::Cancelled))
    ));
    assert!(
        registry.stats().preflight_bytes > 0,
        "consumed preflight bytes must not roll back when prepare_native aborts"
    );
}

#[test]
fn shared_platform_enforces_metadata_limit_on_warm_family_cache_and_rejects_reentrant_init() {
    let temp = TempDir::new();
    let path = temp.path().join("dwrite-round1.ttf");
    let family = "Fonttide DWrite Round1";
    fs::write(&path, font(family, 400, &[('A', 1)])).unwrap();
    let Some(native) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    native.disable_font_set();
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
        display_density: crate::DisplayDensity::Standard,
    };

    // 1. Cross-registry same-thread re-entrant initialization via Checkpoint must fail cleanly
    //    with `Error::State` instead of deadlocking on `SingleFlightCache`.
    let reg_a = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(platform.clone())
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let reg_b = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(platform.clone())
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let reentrant_err = std::cell::RefCell::new(None);
    let triggered = std::cell::Cell::new(false);
    let cp = CheckpointFn::new(|stage| {
        if stage == Stage::Query
            && platform.dwrite.alias_build_count() > 0
            && !triggered.replace(true)
        {
            // Trigger `reg_b` deterministically while `reg_a` is inside `build_localized_alias_index`.
            let res = reg_b.resolve(
                &FontQuery::new(["FonttideReentrantMissing-B"]),
                &NoopCheckpoint,
            );
            *reentrant_err.borrow_mut() = res.err();
        }
        Ok(())
    });
    let _ = reg_a
        .resolve(&FontQuery::new(["FonttideReentrantMissing-A"]), &cp)
        .unwrap();
    let err = reentrant_err
        .into_inner()
        .expect("re-entrant cross-registry init must return an error instead of deadlocking");
    assert!(matches!(err, Error::State(_)));

    // 2. Warm `family_cache` hit on a shared PlatformCatalog must still enforce a stricter
    //    catalog's `max_metadata_bytes` (P2-14).
    let loose_reg = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(platform.clone())
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let strict_reg = FontRegistry::new(
        CatalogBuilder::new()
            .with_limits(FontLimits {
                max_metadata_bytes: 0,
                ..FontLimits::default()
            })
            .with_platform(platform.clone())
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    assert!(
        loose_reg
            .resolve(
                &FontQuery::new(["FonttideSharedWarmMissing"]),
                &NoopCheckpoint
            )
            .unwrap()
            .is_none()
    );
    let err = strict_reg
        .resolve(
            &FontQuery::new(["FonttideSharedWarmMissing"]),
            &NoopCheckpoint,
        )
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|l| l.resource),
        Some(crate::budget::ResourceKind::MetadataBytes)
    );

    // 3. `family_face_infos` enforces full owned `PlatformFaceInfo` bytes against `max_metadata_bytes` (P2-15).
    let zero_meta = FontLimits {
        max_metadata_bytes: 0,
        ..FontLimits::default()
    };
    let err = platform
        .dwrite
        .family_face_infos(family, &zero_meta, &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|l| l.resource),
        Some(crate::budget::ResourceKind::MetadataBytes)
    );
}

#[cfg(feature = "system-scan")]
#[test]
fn native_admission_followed_by_lazy_scanned_admit_does_not_double_charge_faces() {
    let temp = TempDir::new();
    let path = temp.path().join("native-then-lazy.ttf");
    let english = "Fonttide LazyNative Base";
    let localized = "方体懒加载重复计费";
    let mut font_tables = tables(english, 400, &[('A', 1), ('中', 2)]);
    for (tag, data) in &mut font_tables {
        if tag == b"name" {
            *data = localized_name_table(english, localized, "FonttideLazyNative-Regular");
        }
    }
    fs::write(&path, sfnt(&font_tables)).unwrap();
    let Some(native) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
        display_density: crate::DisplayDensity::Standard,
    };
    let catalog = CatalogBuilder::new()
        .with_limits(FontLimits {
            max_faces: 1,
            ..FontLimits::default()
        })
        .with_primary_names()
        .with_platform(platform)
        .with_system_scanner(
            crate::SystemScanner::from_roots([temp.path()]).with_lazy_hashing(true),
        )
        .build(&NoopCheckpoint)
        .unwrap();
    let scanned_face = catalog.faces().next().expect("scanned face present");
    assert!(!scanned_face.has_full_digest());
    // English ID 1 (`Fonttide Legacy Alias`) is dropped by `with_primary_names()` when ID 16 is
    // present, so querying it must miss the static scan index and admit strictly via DirectWrite.
    assert!(
        catalog
            .faces_by_family("Fonttide Legacy Alias")
            .next()
            .is_none()
    );

    let registry = FontRegistry::new(catalog.clone());
    // Step 1: Admit the physical file via native DirectWrite alias lookup.
    let native_hit = registry
        .resolve(&FontQuery::new(["Fonttide Legacy Alias"]), &NoopCheckpoint)
        .unwrap()
        .expect("native legacy alias must resolve");
    assert_eq!(native_hit.source, MatchSource::Platform);
    assert_eq!(registry.stats().admitted_faces, 1);
    assert!(!catalog.faces().next().unwrap().has_full_digest());

    // Step 2: Admit the same physical face via the lazy-scanned CatalogFace under `max_faces = 1`.
    let lazy_admitted = registry
        .admit(catalog.faces().next().unwrap(), &NoopCheckpoint)
        .unwrap();
    assert_eq!(lazy_admitted.face_key(), native_hit.face.face_key());
    assert_eq!(registry.stats().admitted_faces, 1);
}

#[test]
fn cross_registry_checkpoint_during_shared_alias_build_fails_without_deadlocking() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Barrier, Mutex};

    let temp = TempDir::new();
    let path = temp.path().join("cross-reg-deadlock.ttf");
    fs::write(&path, font("Fonttide CrossReg", 400, &[('A', 1)])).unwrap();
    let Some(native) = fixture_catalog(&[&path], &[]) else {
        return;
    };
    native.disable_font_set();
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
        display_density: crate::DisplayDensity::Standard,
    };
    let catalog = CatalogBuilder::new()
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();
    let reg_a = Arc::new(FontRegistry::new(catalog.clone()));
    let reg_b = Arc::new(FontRegistry::new(catalog));

    let a_in_build = Arc::new(Barrier::new(2));
    let b_holds_op_lock = Arc::new(Barrier::new(2));
    let observed_nested_error: Arc<Mutex<Option<crate::error::ErrorKind>>> =
        Arc::new(Mutex::new(None));

    let reg_b_for_b = Arc::clone(&reg_b);
    let a_in_build_b = Arc::clone(&a_in_build);
    let b_holds_op_lock_b = Arc::clone(&b_holds_op_lock);
    let thread_b = std::thread::spawn(move || {
        // Wait until Thread A is actively inside the shared `SingleFlightCache` alias build.
        a_in_build_b.wait();
        // `crate::registry::in_registry_operation()` becomes true ONLY after `OperationLock::acquire`
        // sets `held = true` and increments `ACTIVE_REGISTRY_OPS`. Signal Thread A from inside the
        // held operation lock so Thread A deterministically hits cross-registry lock contention.
        let signaled = AtomicBool::new(false);
        let checkpoint_b = CheckpointFn::new(|stage| {
            if stage == Stage::Query
                && crate::registry::in_registry_operation()
                && !signaled.swap(true, Ordering::SeqCst)
            {
                b_holds_op_lock_b.wait();
            }
            Ok(())
        });
        let res = reg_b_for_b.resolve(&FontQuery::new(["FonttideMissingCrossB"]), &checkpoint_b);
        assert!(signaled.load(Ordering::SeqCst));
        assert!(res.unwrap().is_none());
    });

    let triggered = AtomicBool::new(false);
    let checkpoint_a = CheckpointFn::new(|stage| {
        if stage == Stage::Query
            && crate::platform::cache::in_single_flight_build()
            && !triggered.swap(true, Ordering::SeqCst)
        {
            a_in_build.wait();
            // Deterministically wait until Thread B has acquired `reg_b.operation`.
            b_holds_op_lock.wait();
            let err = reg_b
                .resolve(
                    &FontQuery::new(["FonttideMissingCrossNested"]),
                    &NoopCheckpoint,
                )
                .unwrap_err();
            *observed_nested_error.lock().unwrap() = Some(err.kind());
        }
        Ok(())
    });

    let res_a = reg_a
        .resolve(&FontQuery::new(["FonttideMissingCrossA"]), &checkpoint_a)
        .unwrap();
    assert!(res_a.is_none());
    thread_b.join().unwrap();
    assert_eq!(
        *observed_nested_error.lock().unwrap(),
        Some(crate::error::ErrorKind::State),
        "cross-registry call while holding a SingleFlightCache build must reject lock wait instead of deadlocking"
    );
}

#[test]
fn windows_display_density_switches_cjk_generic_priority_between_yahei_and_noto() {
    use crate::{DisplayDensity, GenericFamily};

    let temp = TempDir::new();
    let yahei_path = temp.path().join("msyh.ttf");
    let yahei_ui_path = temp.path().join("msyhui.ttf");
    let noto_path = temp.path().join("notosanscjksc.ttf");
    fs::write(&yahei_path, font("Microsoft YaHei", 400, &[('中', 1)])).unwrap();
    fs::write(
        &yahei_ui_path,
        font("Microsoft YaHei UI", 400, &[('中', 1)]),
    )
    .unwrap();
    fs::write(&noto_path, font("Noto Sans CJK SC", 400, &[('中', 1)])).unwrap();

    let Some(native) = fixture_catalog(&[&yahei_path, &yahei_ui_path, &noto_path], &[]) else {
        return;
    };
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
        display_density: DisplayDensity::Standard,
    };

    // Standard DPI (100% / 96 DPI): SansSerif + zh-CN prioritizes Microsoft YaHei over Noto.
    let std_platform = platform
        .clone()
        .with_display_density(DisplayDensity::from_dpi(96.0));
    assert_eq!(std_platform.display_density(), DisplayDensity::Standard);
    let std_reg = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(std_platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let mut sans_zh = FontQuery::new([GenericFamily::SansSerif]);
    sans_zh.language = Some("zh-CN".to_owned());
    let std_hit = std_reg
        .resolve(&sans_zh, &NoopCheckpoint)
        .unwrap()
        .expect("Standard DPI zh-CN SansSerif");
    assert_eq!(std_hit.face.metadata().family(), Some("Microsoft YaHei"));

    // High DPI (150% / 144+ DPI): SansSerif + zh-CN prioritizes Noto Sans CJK SC when installed,
    // and preserves display_density across `for_operation()`.
    let hi_platform = platform.with_display_density(DisplayDensity::from_scale_factor(1.5));
    assert_eq!(hi_platform.display_density(), DisplayDensity::High);
    assert_eq!(
        hi_platform.for_operation().display_density(),
        DisplayDensity::High
    );
    let hi_reg = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(hi_platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let hi_hit = hi_reg
        .for_operation()
        .resolve(&sans_zh, &NoopCheckpoint)
        .unwrap()
        .expect("High DPI zh-CN SansSerif");
    assert_eq!(hi_hit.face.metadata().family(), Some("Noto Sans CJK SC"));

    // SystemUi remains native Windows UI chrome at both Standard and High DPI.
    let mut ui_zh = FontQuery::new([GenericFamily::SystemUi]);
    ui_zh.language = Some("zh-CN".to_owned());
    let hi_ui = hi_reg
        .resolve(&ui_zh, &NoopCheckpoint)
        .unwrap()
        .expect("High DPI zh-CN SystemUi");
    assert_eq!(hi_ui.face.metadata().family(), Some("Microsoft YaHei UI"));
}

#[test]
fn platform_file_admission_auto_evicts_lru_under_resident_eviction_policy() {
    use crate::{DisplayDensity, FontLimits, ResidentEvictionPolicy, ResourceKind};

    let temp = TempDir::new();
    let a_path = temp.path().join("native-a.ttf");
    let b_path = temp.path().join("native-b.ttf");
    let c_path = temp.path().join("native-c.ttf");
    let a_bytes = font("NativeLruA", 400, &[('A', 1)]);
    let b_bytes = font("NativeLruB", 400, &[('B', 1)]);
    let c_bytes = font("NativeLruC", 400, &[('C', 1)]);
    fs::write(&a_path, &a_bytes).unwrap();
    fs::write(&b_path, &b_bytes).unwrap();
    fs::write(&c_path, &c_bytes).unwrap();

    let Some(native) = fixture_catalog(&[&a_path, &b_path, &c_path], &[]) else {
        return;
    };
    let platform = PlatformCatalog {
        dwrite: Arc::new(native),
        family_cache: Arc::default(),
        post_script_cache: Arc::default(),
        hant_region: None,
        display_density: DisplayDensity::Standard,
    };
    let two_limit = a_bytes.len() + b_bytes.len();
    let catalog = CatalogBuilder::new()
        .with_limits(FontLimits {
            max_bytes: two_limit,
            ..FontLimits::default()
        })
        .with_platform(platform)
        .build(&NoopCheckpoint)
        .unwrap();

    let reg = FontRegistry::new(catalog);
    let _a = reg
        .resolve(&FontQuery::new(["NativeLruA"]), &NoopCheckpoint)
        .unwrap()
        .expect("NativeLruA");
    let held_b = reg
        .resolve(&FontQuery::new(["NativeLruB"]), &NoopCheckpoint)
        .unwrap()
        .expect("NativeLruB");
    // Touch A so B is LRU.
    let _ = reg
        .resolve(&FontQuery::new(["NativeLruA"]), &NoopCheckpoint)
        .unwrap()
        .expect("NativeLruA hit");

    // Reject by default.
    let err = reg
        .resolve(&FontQuery::new(["NativeLruC"]), &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|l| l.resource),
        Some(ResourceKind::ResidentBytes)
    );

    // EvictLru automatically evicts B and admits C.
    reg.set_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    let c = reg
        .resolve(&FontQuery::new(["NativeLruC"]), &NoopCheckpoint)
        .unwrap()
        .expect("NativeLruC should auto-evict NativeLruB");
    assert_eq!(c.face.bytes(), c_bytes.as_slice());
    assert_eq!(held_b.face.bytes(), b_bytes.as_slice());
    assert_eq!(reg.stats().snapshot_files, 2);
    assert!(reg.stats().resident_font_bytes <= two_limit);
}

#[test]
fn family_faces_with_availability_returns_local_faces_and_respects_budget() {
    use crate::{FaceAvailability, FontLimits, ResourceKind};

    let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(platform.clone())
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let local_only = platform.family_faces("Segoe UI", &NoopCheckpoint).unwrap();
    assert!(!local_only.is_empty());

    let with_avail = registry
        .platform_family_faces_with_availability("Segoe UI", &NoopCheckpoint)
        .unwrap();
    assert!(with_avail.len() >= local_only.len());
    let local_count = with_avail
        .iter()
        .filter(|face| face.availability == FaceAvailability::Local)
        .count();
    assert_eq!(local_count, local_only.len());
    // Must not admit any resident font bytes.
    assert_eq!(registry.resident_font_bytes(), 0);

    // Non-existent family returns empty cleanly.
    assert!(
        registry
            .platform_family_faces_with_availability(
                "FonttideNoSuchCloudFamily-99",
                &NoopCheckpoint
            )
            .unwrap()
            .is_empty()
    );

    // Tight metadata budget is enforced.
    let tight = FontRegistry::new(
        CatalogBuilder::new()
            .with_limits(FontLimits {
                max_metadata_bytes: 1,
                ..FontLimits::default()
            })
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let err = tight
        .platform_family_faces_with_availability("Segoe UI", &NoopCheckpoint)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().map(|limit| limit.resource),
        Some(ResourceKind::MetadataBytes)
    );
}
