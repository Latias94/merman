use std::ffi::{CString, OsStr};
use std::fs::{self, FileTimes};
use std::io;
use std::os::unix::{ffi::OsStrExt, fs::symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use crate::sfnt::RawFace;

use crate::catalog::CatalogBuilder;
use crate::control::{Abort, CheckpointFn, NoopCheckpoint, Stage};
use crate::error::{Error, io_error, source_changed, source_error};
use crate::face::{
    FontStretch as Stretch, FontStyle as Style, FontWeight as Weight, ResolvedFace, Variation,
};
use crate::platform::{ExplicitFaces, FontCandidate, FontSelection, PlatformCatalog, PlatformFace};
use crate::query::{ClusterQuery, FontMatch, FontQuery, GenericFamily, GlyphFallback, MatchSource};
use crate::registry::FontRegistry;
use crate::source::FontSource;
use crate::test_font::{TempDir, collection, font, sfnt};

use super::ffi::Api;
use super::{
    Catalog, FC_FAMILY, FC_FILE, FC_FONT_VARIATIONS, FC_INDEX, FC_POSTSCRIPT_NAME, Pattern, Query,
    VariationPass, defer_missing_source,
};

fn with_catalog(rules: &str, setup: impl FnOnce(&Path), test: impl FnOnce(&Path)) {
    if Api::get().is_none() {
        eprintln!("Fontconfig is unavailable");
        return;
    }
    // Fontconfig reads process-wide settings. Use a separate process for each config.
    const ROOT: &str = "FONTTIDE_TEST_FONTCONFIG_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        test(Path::new(&root));
        return;
    }
    let directory = TempDir::new();
    let root = directory.path().canonicalize().unwrap();
    fs::create_dir(root.join("fonts")).unwrap();
    setup(&root);
    let config = root.join("fonts.conf");
    fs::write(
        &config,
        format!(
            r#"<fontconfig><dir prefix="xdg">fonts</dir><cachedir prefix="xdg">cache</cachedir>{rules}</fontconfig>"#
        ),
    )
    .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(ROOT, &root)
        .env("FONTCONFIG_FILE", config)
        .env_remove("FONTCONFIG_SYSROOT")
        .env("XDG_DATA_HOME", &root)
        .env("XDG_CACHE_HOME", &root)
        .env("FC_LANG", "en")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn install(root: &Path, family: &str) {
    fs::write(
        root.join("fonts").join(format!("{family}.ttf")),
        font(family, 400, &[('A', 1)]),
    )
    .unwrap();
}

fn resolved(bytes: Vec<u8>, index: u32) -> ResolvedFace {
    CatalogBuilder::new()
        .with_source(FontSource::Bytes(bytes))
        .build(&NoopCheckpoint)
        .unwrap()
        .initial_faces()
        .iter()
        .find(|face| face.face_index() == index)
        .unwrap()
        .clone()
}

fn query<'a>(families: &'a [&'a str], text: Option<&'a str>) -> Query<'a> {
    Query {
        families,
        weight: Weight::NORMAL,
        stretch: Stretch::Normal,
        style: Style::Normal,
        preferred_axes: &[],
        text,
        language: Some("en"),
        hant_region: None,
        rtl: false,
        variation_pass: VariationPass::ExactThenNominal,
    }
}

fn admit(selection: FontSelection, _: bool) -> Result<Option<FontMatch>, Error> {
    let (face, source) = match selection.candidate {
        FontCandidate::Loaded(face) => (face, MatchSource::Explicit),
        FontCandidate::File { path, index, .. } => {
            let bytes = fs::read(&path).map_err(|error| io_error(&path, error))?;
            (resolved(bytes, index), MatchSource::Platform)
        }
    };
    Ok(Some(FontMatch {
        face,
        source,
        family_fallback_used: selection.family_fallback_used,
        variation_match: None,
    }))
}

fn selected(catalog: &Catalog, request: &FontQuery, explicit: &[ResolvedFace]) -> FontMatch {
    catalog
        .select(
            request,
            ExplicitFaces::new(explicit, None),
            None,
            &NoopCheckpoint,
            &mut admit,
        )
        .unwrap()
        .unwrap()
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
#[test]
#[ignore = "requires the host Fontconfig catalog and its installed Han fonts"]
fn default_cluster_query_uses_the_host_fontconfig_cascade() {
    let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
    let registry = FontRegistry::new(
        CatalogBuilder::new()
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap(),
    );
    let query = ClusterQuery::new("中");
    let selected = registry
        .resolve_fallback(&query, &NoopCheckpoint)
        .unwrap()
        .unwrap();
    assert_eq!(selected.source, MatchSource::Platform);
    assert!(crate::coverage::may_shape_cluster(&selected.face, &query));
}

#[test]
fn ordered_aliases_compete_with_explicit_faces() {
    with_catalog(
        r#"
        <alias binding="strong"><family>Strong Body</family><prefer><family>Native Body</family></prefer></alias>
        <alias binding="same"><family>Same Body</family><prefer><family>Native Body</family></prefer></alias>
        <alias binding="weak"><family>Weak Body</family><prefer><family>Native Body</family></prefer></alias>
        <match target="pattern"><test name="family"><string>All Weak</string></test>
        <edit name="family" mode="assign_replace" binding="weak"><string>Native Body</string></edit></match>"#,
        |root| {
            install(root, "Native Body");
            install(root, "Caller Body");
        },
        |_| {
            let catalog = Catalog::new().unwrap();
            let caller = resolved(font("Caller Body", 400, &[('A', 1)]), 0);
            for (alias, source, family) in [
                ("Strong Body", MatchSource::Platform, "Native Body"),
                ("Same Body", MatchSource::Platform, "Native Body"),
                ("Weak Body", MatchSource::Explicit, "Caller Body"),
            ] {
                let request = FontQuery::new([alias, "Caller Body"]);
                let matched = selected(&catalog, &request, std::slice::from_ref(&caller));
                assert_eq!(matched.source, source, "{alias}");
                assert_eq!(matched.face.metadata().family(), Some(family), "{alias}");
            }
            let matched = selected(&catalog, &FontQuery::new(["All Weak"]), &[]);
            assert_eq!(matched.face.metadata().family(), Some("Native Body"));
        },
    );
}

#[test]
fn system_ui_weak_memory_alias_preserves_native_language_order() {
    with_catalog(
        r#"
        <alias binding="weak"><family>system-ui</family><prefer><family>Caller UI</family><family>English UI</family><family>Japanese UI</family></prefer></alias>
        <match target="scan"><test name="family"><string>Caller UI</string></test>
        <edit name="lang" mode="assign"><langset><string>en</string></langset></edit></match>
        <match target="scan"><test name="family"><string>English UI</string></test>
        <edit name="lang" mode="assign"><langset><string>en</string></langset></edit></match>
        <match target="scan"><test name="family"><string>Japanese UI</string></test>
        <edit name="lang" mode="assign"><langset><string>ja</string></langset></edit></match>"#,
        |root| {
            install(root, "English UI");
            install(root, "Japanese UI");
        },
        |_| {
            let catalog = Catalog::new().unwrap();
            let caller = resolved(font("Caller UI", 400, &[('A', 1)]), 0);
            let mut request = FontQuery::new([GenericFamily::SystemUi]);
            for (language, source, family) in [
                ("en", MatchSource::Explicit, "Caller UI"),
                ("ja", MatchSource::Platform, "Japanese UI"),
            ] {
                request.language = Some(language.into());
                let matched = selected(&catalog, &request, std::slice::from_ref(&caller));
                assert_eq!(matched.source, source);
                assert_eq!(matched.face.metadata().family(), Some(family));
            }
        },
    );
}

#[test]
fn explicit_generics_precede_native_generics_and_recover_from_deleted_files() {
    with_catalog(
        r#"<alias binding="strong"><family>sans-serif</family><prefer><family>Deleted Body</family><family>Native Body</family></prefer></alias>"#,
        |root| {
            install(root, "Deleted Body");
            install(root, "Native Body");
        },
        |root| {
            let catalog = Catalog::new().unwrap();
            assert_eq!(
                catalog.default_family(&NoopCheckpoint).unwrap().as_deref(),
                Some("Deleted Body"),
            );
            fs::remove_file(root.join("fonts/Deleted Body.ttf")).unwrap();
            assert_eq!(
                catalog.default_family(&NoopCheckpoint).unwrap().as_deref(),
                Some("Native Body"),
            );
            let caller = resolved(font("Explicit Body", 400, &[('A', 1)]), 0);
            let explicit = std::slice::from_ref(&caller);
            let candidates = ExplicitFaces::new(explicit, None);
            for request in [FontQuery::default(), FontQuery::new([""])] {
                assert!(
                    catalog
                        .select(&request, candidates, None, &NoopCheckpoint, &mut admit)
                        .unwrap()
                        .is_none()
                );
            }
            for generic in [GenericFamily::SansSerif, GenericFamily::SystemUi] {
                let request = FontQuery::new([generic]);
                let matched = selected(&catalog, &request, explicit);
                assert_eq!(matched.source, MatchSource::Explicit);
                assert!(!matched.family_fallback_used);
            }
            let mut request = FontQuery::new(["Deleted Body"]);
            assert!(matches!(
                catalog.select(&request, candidates, None, &NoopCheckpoint, &mut admit),
                Err(Error::Io { .. })
            ));
            request.family_fallback = Some(GenericFamily::SansSerif);
            let matched = selected(&catalog, &request, explicit);
            assert_eq!(matched.source, MatchSource::Explicit);
            assert!(matched.family_fallback_used);
            assert!(
                catalog
                    .select(
                        &request,
                        candidates,
                        Some(GlyphFallback::from("A")),
                        &NoopCheckpoint,
                        &mut admit,
                    )
                    .unwrap()
                    .is_none()
            );
        },
    );
}

#[test]
fn refreshed_config_preserves_the_previous_generation() {
    with_catalog(
        r#"<alias binding="strong"><family>Body</family><prefer><family>Draft</family></prefer></alias>"#,
        |root| {
            install(root, "Draft");
            install(root, "Final");
        },
        |root| {
            let pinned = Arc::new(Catalog::new().unwrap());
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let indexed = CatalogBuilder::new()
                .with_platform(platform)
                .build(&NoopCheckpoint)
                .unwrap();
            assert!(Arc::ptr_eq(
                &pinned,
                &pinned.refreshed(false, None).unwrap()
            ));
            let config = root.join("fonts.conf");
            let previous = config.metadata().unwrap();
            let next_path = root.join("replacement.conf");
            let rules = fs::read_to_string(&config)
                .unwrap()
                .replace("Draft", "Final");
            fs::write(&next_path, rules).unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(&next_path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(previous.modified().unwrap()))
                .unwrap();
            fs::rename(next_path, config).unwrap();
            let current = pinned.refreshed(false, None).unwrap();
            assert!(!Arc::ptr_eq(&pinned, &current));
            let request = FontQuery::new(["Body"]);
            for (catalog, family) in [(&pinned, "Draft"), (&current, "Final")] {
                let matched = selected(catalog, &request, &[]);
                assert_eq!(matched.face.metadata().family(), Some(family));
            }
            let initial = FontRegistry::new(indexed);
            for (registry, family) in [(&initial, "Draft"), (&initial.for_operation(), "Final")] {
                let matched = registry
                    .resolve(&request, &NoopCheckpoint)
                    .unwrap()
                    .unwrap();
                assert_eq!(matched.face.metadata().family(), Some(family));
            }
        },
    );
}

#[test]
fn collection_path_and_named_instance_preserve_physical_identity() {
    let filename = OsStr::from_bytes(b"non-utf8-\xff.ttc");
    with_catalog(
        "",
        |root| {
            let fonts = [
                font("First Face", 400, &[('A', 1)]),
                font("Second Face", 400, &[('A', 1)]),
            ];
            fs::write(root.join("fonts").join(filename), collection(&fonts)).unwrap();
        },
        |root| {
            let mut catalog = Catalog::new().unwrap();
            let (path, base) = catalog
                .candidates(
                    query(&["Second Face"], None),
                    &NoopCheckpoint,
                    Some(&[]),
                    file_descriptor,
                )
                .unwrap()
                .unwrap();
            assert_eq!(path, root.join("fonts").join(filename));
            assert_eq!(base.index, 1);
            assert_eq!(base.named_instance, None);
            assert!(base.post_script_name.is_some());
            let snapshot = fs::read(&path).unwrap();
            base.validate(&resolved(snapshot.clone(), 1), &path)
                .unwrap();
            assert!(matches!(
                base.validate(&resolved(snapshot, 0), &path),
                Err(Error::SourceChanged { path: actual, .. }) if actual == path
            ));

            let mut lock = catalog.api.lock();
            let fc = catalog.api;
            // Model an encoded instance as seen in a scan pattern for this collection.
            // SAFETY: The pattern is owned locally and is destroyed under the native lock.
            let instance = Pattern::from_raw(fc, unsafe { (fc.FcPatternCreate)() }).unwrap();
            instance.add_string(FC_FAMILY, "Named Face", false).unwrap();
            instance
                .add_string(FC_POSTSCRIPT_NAME, "NamedFace-Instance", false)
                .unwrap();
            instance
                .add_string(FC_FONT_VARIATIONS, "wght=550,bad,wght=500,wdth=NaN", false)
                .unwrap();
            let native_path = CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: The live pattern copies both values.
            unsafe {
                let added_file = (fc.FcPatternAddString)(
                    instance.as_ptr(),
                    FC_FILE.as_ptr(),
                    native_path.as_ptr().cast(),
                );
                let added_index =
                    (fc.FcPatternAddInteger)(instance.as_ptr(), FC_INDEX.as_ptr(), (3 << 16) | 1);
                assert_ne!(added_file, 0);
                assert_ne!(added_index, 0);
            }
            let (instance_path, face) = catalog
                .file_face(instance.as_ref(), &mut None, &mut lock, None, Stage::Query)
                .unwrap()
                .unwrap();
            assert_eq!(instance_path, path);
            assert_eq!(face.index, 1);
            assert_eq!(face.named_instance, Some(3));
            assert_eq!(face.family, "Second Face");
            assert_eq!(face.post_script_name, base.post_script_name);
            assert_eq!(
                instance.as_ref().variations(),
                [Variation {
                    tag: *b"wght",
                    value: 500.0,
                }],
            );
            catalog.sysroot = Some(root.to_owned());
            assert_eq!(
                catalog.resolve_path(&Path::new("/fonts").join(filename)),
                path,
            );
            assert_eq!(catalog.resolve_path(&path), path);
        },
    );
}

fn file_descriptor(
    candidate: FontCandidate,
    _: bool,
) -> Result<Option<(PathBuf, PlatformFace)>, Error> {
    let FontCandidate::File {
        path,
        index,
        expected: face,
    } = candidate
    else {
        panic!("expected a native file candidate");
    };
    assert_eq!(index, face.index);
    Ok(Some((path, Arc::unwrap_or_clone(face))))
}

#[test]
fn scan_coverage_reports_variation_and_symbol_constraints() {
    with_catalog(
        r#"
        <match target="scan"><test name="family"><string>Legacy Body</string></test>
        <edit name="charset" mode="assign"><charset><int>61761</int></charset></edit></match>
        <match target="scan"><test name="family"><string>Excluded Legacy</string></test>
        <edit name="charset" mode="assign"><charset><int>61762</int></charset></edit></match>"#,
        |root| {
            let variation = font("Variation Body", 400, &[('B', 1)]);
            fs::write(
                root.join("fonts/Variant.ttf"),
                with_table(&variation, *b"cmap", cmap('B', 10, Some('A'))),
            )
            .unwrap();
            for family in ["Legacy Body", "Excluded Legacy"] {
                let legacy = font(family, 400, &[('\u{f141}', 1)]);
                let face = RawFace::parse(&legacy, 0).unwrap();
                let mut os2 = face.table(b"OS/2").unwrap()[..78].to_vec();
                os2[..2].fill(0);
                os2[62] = 0xb2;
                let legacy = with_table(&legacy, *b"OS/2", os2);
                fs::write(
                    root.join("fonts").join(format!("{family}.ttf")),
                    with_table(&legacy, *b"cmap", cmap('\u{f141}', 0, None)),
                )
                .unwrap();
            }
        },
        |_| {
            let catalog = Catalog::new().unwrap();
            let evidence = |name, text| {
                catalog
                    .candidates(
                        query(&[name], Some(text)),
                        &NoopCheckpoint,
                        Some(&[]),
                        file_descriptor,
                    )
                    .unwrap()
                    .map(|(_, face)| face)
            };
            let variation = evidence("Variation Body", "A\u{fe0f}\u{301}").unwrap();
            assert_eq!(variation.required_uvs, Some(vec![('A', '\u{fe0f}')]));
            assert_eq!(variation.unmapped_uvs_marks, ['\u{301}']);
            let legacy = evidence("Legacy Body", "ا").unwrap();
            assert!(legacy.allowed_symbol_pages.unwrap()[0]);
            assert!(evidence("Excluded Legacy", "ا").is_none());
        },
    );
}

#[test]
fn fallback_rechecks_required_variation_on_cached_snapshot() {
    with_catalog(
        r#"
        <match target="scan"><test name="family"><string>Nominal Body</string></test>
        <edit name="lang" mode="assign"><langset><string>en</string></langset></edit></match>
        <match target="scan"><test name="family"><string>Variation Body</string></test>
        <edit name="lang" mode="assign"><langset><string>ja</string></langset></edit></match>"#,
        |root| {
            install(root, "Nominal Body");
            let variation = font("Variation Body", 400, &[('A', 1)]);
            fs::write(
                root.join("fonts/Variant.ttf"),
                with_table(&variation, *b"cmap", cmap('A', 10, Some('A'))),
            )
            .unwrap();
        },
        |_| {
            let catalog = CatalogBuilder::new()
                .with_platform(PlatformCatalog::open(&NoopCheckpoint).unwrap())
                .with_source(FontSource::Bytes(font("Caller Base", 400, &[('B', 1)])))
                .build(&NoopCheckpoint)
                .unwrap();
            let base = catalog.initial_faces()[0].clone();
            let registry = FontRegistry::new(catalog);
            let nominal = registry
                .resolve(&FontQuery::new(["Nominal Body"]), &NoopCheckpoint)
                .unwrap()
                .unwrap();
            assert_eq!(nominal.face.metadata().family(), Some("Nominal Body"));
            assert_eq!(registry.stats().snapshot_files, 1);

            let cluster = ClusterQuery {
                base: Some(&base),
                language: Some("en"),
                ..ClusterQuery::new("A\u{fe0f}")
            };
            let variant = registry
                .resolve_fallback(&cluster, &NoopCheckpoint)
                .unwrap()
                .unwrap();
            assert_eq!(variant.face.metadata().family(), Some("Variation Body"));
            assert_eq!(
                variant.variation_match,
                Some(crate::VariationMatch::ExactVariant)
            );
            assert_eq!(registry.stats().snapshot_files, 2);
        },
    );
}

#[test]
fn refresh_platform_invalidates_misses_bumps_generation_and_keeps_warm_admissions() {
    with_catalog(
        "",
        |root| {
            install(root, "Warm Body");
        },
        |root| {
            let catalog = CatalogBuilder::new()
                .with_platform(PlatformCatalog::open(&NoopCheckpoint).unwrap())
                .build(&NoopCheckpoint)
                .unwrap();
            let registry = FontRegistry::new(catalog);
            assert_eq!(registry.generation(), 1);

            let warm = registry
                .resolve(&FontQuery::new(["Warm Body"]), &NoopCheckpoint)
                .unwrap()
                .expect("Warm Body installed");
            assert_eq!(registry.stats().snapshot_files, 1);
            let warm_bytes = registry.resident_font_bytes();
            assert!(warm_bytes > 0);

            assert!(
                registry
                    .resolve(&FontQuery::new(["Newly Added"]), &NoopCheckpoint)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(registry.stats().cached_misses, 1);
            assert!(!registry.refresh_platform(&NoopCheckpoint).unwrap());
            assert_eq!(registry.generation(), 1);

            install(root, "Newly Added");
            assert!(registry.refresh_platform(&NoopCheckpoint).unwrap());
            assert_eq!(registry.generation(), 2);
            assert_eq!(registry.stats().cached_misses, 0);
            // Untouched warm admission stays resident across platform refresh.
            assert_eq!(registry.stats().snapshot_files, 1);
            assert_eq!(registry.resident_font_bytes(), warm_bytes);

            let added = registry
                .resolve(&FontQuery::new(["Newly Added"]), &NoopCheckpoint)
                .unwrap()
                .expect("Newly Added becomes visible after refresh_platform");
            assert_eq!(added.face.metadata().family(), Some("Newly Added"));
            let warm_again = registry
                .resolve(&FontQuery::new(["Warm Body"]), &NoopCheckpoint)
                .unwrap()
                .unwrap();
            assert_eq!(warm_again.face.face_key(), warm.face.face_key());
        },
    );
}

#[test]
fn fontconfig_lang_tags_handle_underscores_and_keep_regionless_zh_hant_non_forced() {
    use super::fontconfig_lang_tags;

    // Regionless zh-Hant with non-Traditional host locale must NOT force zh-tw.
    assert_eq!(
        fontconfig_lang_tags("zh-Hant", Some("en_US.UTF-8"), None),
        vec![("zh-Hant".to_owned(), false)]
    );
    // Regionless zh-Hant respects a Traditional Chinese host locale weakly.
    assert_eq!(
        fontconfig_lang_tags("zh-Hant", Some("zh_HK.UTF-8"), None),
        vec![("zh-Hant".to_owned(), false), ("zh-hk".to_owned(), true)]
    );
    // Explicit configuration takes precedence weakly over host locale.
    assert_eq!(
        fontconfig_lang_tags("zh-Hant", Some("zh_TW.UTF-8"), Some("HK")),
        vec![("zh-Hant".to_owned(), false), ("zh-hk".to_owned(), true)]
    );
    // Underscore separator + explicit region produces strong territory orthography.
    assert_eq!(
        fontconfig_lang_tags("zh_Hant_HK.UTF-8", None, None),
        vec![
            ("zh-Hant-HK".to_owned(), false),
            ("zh-hk".to_owned(), false)
        ]
    );
    // Korean/Japanese regional tags append weak base language for ko.orth / ja.orth.
    assert_eq!(
        fontconfig_lang_tags("ko_KR.UTF-8", None, None),
        vec![("ko-KR".to_owned(), false), ("ko".to_owned(), true)]
    );
}

fn cmap(ch: char, encoding: u8, vs16_base: Option<char>) -> Vec<u8> {
    let nominal_offset: u32 = if vs16_base.is_some() { 20 } else { 12 };
    let mut cmap = vec![0, 0, 0, if vs16_base.is_some() { 2 } else { 1 }];
    if vs16_base.is_some() {
        cmap.extend_from_slice(&[0, 0, 0, 5]);
        cmap.extend_from_slice(&(nominal_offset + 28).to_be_bytes());
    }
    cmap.extend_from_slice(&[0, 3, 0, encoding]);
    cmap.extend_from_slice(&nominal_offset.to_be_bytes());
    cmap.extend_from_slice(&[0, 12, 0, 0, 0, 0, 0, 28, 0, 0, 0, 0, 0, 0, 0, 1]);
    let code = u32::from(ch).to_be_bytes();
    cmap.extend_from_slice(&code);
    cmap.extend_from_slice(&code);
    cmap.extend_from_slice(&1u32.to_be_bytes());
    if let Some(base) = vs16_base {
        cmap.extend_from_slice(&[0, 14, 0, 0, 0, 30, 0, 0, 0, 1]);
        cmap.extend_from_slice(&[0, 0xfe, 0x0f, 0, 0, 0, 0, 0, 0, 0, 21]);
        cmap.extend_from_slice(&1u32.to_be_bytes());
        cmap.extend_from_slice(&u32::from(base).to_be_bytes()[1..]);
        cmap.extend_from_slice(&1u16.to_be_bytes());
    }
    cmap
}

fn with_table(bytes: &[u8], tag: [u8; 4], table: Vec<u8>) -> Vec<u8> {
    let raw = RawFace::parse(bytes, 0).unwrap();
    let mut tables: Vec<_> = raw
        .table_records()
        .iter()
        .filter(|record| record.tag().to_be_bytes() != tag)
        .map(|record| {
            let rec_tag = record.tag().to_be_bytes();
            (rec_tag, raw.table(&rec_tag).unwrap().to_vec())
        })
        .collect();
    tables.push((tag, table));
    sfnt(&tables)
}

#[test]
fn missing_source_errors_defer_but_dangling_links_and_replacements_surface() {
    let directory = TempDir::new();
    let root = directory.path();
    let missing = root.join("missing.ttf");
    let replacement = root.join("replacement.ttf");
    fs::write(&replacement, []).unwrap();
    let link = root.join("link");
    symlink(&missing, &link).unwrap();
    let linked_directory = root.join("linked-directory");
    symlink(root, &linked_directory).unwrap();
    let disappeared_leaf = linked_directory.join("gone.ttf");
    let mut deferred = None;
    for error in [
        io_error(&missing, io::Error::from(io::ErrorKind::NotFound)),
        source_error(&disappeared_leaf, "font disappeared"),
        source_changed(&missing, "font disappeared"),
    ] {
        assert!(
            defer_missing_source::<()>(error, &mut deferred)
                .unwrap()
                .is_none()
        );
    }
    assert!(matches!(deferred, Some(Error::Io { path, .. }) if path == missing));
    for path in [replacement, link.join("font.ttf"), link] {
        assert!(matches!(
            defer_missing_source::<()>(source_changed(&path, "font changed"), &mut None),
            Err(Error::SourceChanged { path: actual, .. }) if actual == path
        ));
    }
}

#[test]
fn native_query_and_fallback_use_distinct_checkpoints() {
    with_catalog(
        "",
        |root| install(root, "Body"),
        |_| {
            let catalog = Catalog::new().unwrap();
            for (text, expected) in [(None, Stage::Query), (Some("A"), Stage::Fallback)] {
                let control = CheckpointFn::new(|stage| {
                    assert_eq!(stage, expected);
                    Err(Abort::Cancelled)
                });
                assert!(matches!(
                    catalog.candidates(query(&[], text), &control, None, |_, _| Ok(Some(()))),
                    Err(Error::Aborted(Abort::Cancelled))
                ));
            }
        },
    );
}

#[test]
fn explicit_weight_ranking_and_cluster_fallback_members_match_core_policy() {
    use crate::FontWeight;
    with_catalog(
        "",
        |root| install(root, "SystemFallback"),
        |_| {
            let catalog = Catalog::new().unwrap();
            let regular = resolved(font("DualWeight", 400, &[('A', 1)]), 0);
            let medium = resolved(font("DualWeight", 480, &[('A', 1), ('B', 2)]), 0);
            let explicit = [regular, medium];

            // CSS Fonts Level 4: requested weight 450 prefers 480 (in 400..=500 ascending
            // range) over 400, matching core `query::style_rank`.
            let mut weight_query = query(&["DualWeight"], None);
            weight_query.weight = FontWeight(450);
            let picked = catalog
                .candidates(
                    weight_query,
                    &NoopCheckpoint,
                    Some(&explicit),
                    |candidate, _| {
                        let FontCandidate::Loaded(face) = candidate else {
                            panic!("expected explicit loaded face");
                        };
                        Ok(Some(face.metadata().weight))
                    },
                )
                .unwrap()
                .unwrap();
            assert_eq!(picked, FontWeight(480));

            // Cluster fallback must try secondary members of the same explicit family when
            // the best-ranked member does not cover the requested cluster.
            let mut seen_weights = Vec::new();
            let chosen = catalog
                .candidates(
                    query(&["DualWeight"], Some("B")),
                    &NoopCheckpoint,
                    Some(&explicit),
                    |candidate, _| {
                        if let FontCandidate::Loaded(face) = candidate {
                            seen_weights.push(face.metadata().weight);
                            if face.metadata().weight == FontWeight(480) {
                                return Ok(Some(face.metadata().weight));
                            }
                        }
                        Ok(None)
                    },
                )
                .unwrap()
                .unwrap();
            assert_eq!(chosen, FontWeight(480));
            assert_eq!(seen_weights, [FontWeight(400), FontWeight(480)]);
        },
    );
}

#[test]
fn missing_family_prefilter_honors_cancellation() {
    with_catalog(
        "",
        |root| install(root, "PresentFamily"),
        |_| {
            let catalog = Catalog::new().unwrap();
            let cancel = CheckpointFn::new(|stage| {
                assert_eq!(stage, Stage::Query);
                Err(Abort::Cancelled)
            });
            assert!(matches!(
                catalog.candidates(
                    query(&["MissingFontconfigFamily"], None),
                    &cancel,
                    None,
                    |_, _| Ok(None::<()>),
                ),
                Err(Error::Aborted(Abort::Cancelled))
            ));
        },
    );
}

#[test]
fn explicit_mixed_case_cluster_fallback_tries_same_family_before_next_family() {
    use crate::FontWeight;
    with_catalog(
        "",
        |root| install(root, "SystemFallback"),
        |_| {
            let catalog = Catalog::new().unwrap();
            let foo_regular = resolved(font("Foo", 400, &[('A', 1)]), 0);
            let foo_bold_upper = resolved(font("FOO", 700, &[('A', 1), ('Ω', 2)]), 0);
            let bar_regular = resolved(font("Bar", 400, &[('A', 1), ('Ω', 2)]), 0);
            let explicit = [foo_regular, foo_bold_upper, bar_regular];

            let mut seen = Vec::new();
            let chosen = catalog
                .candidates(
                    query(&["Foo", "Bar"], Some("Ω")),
                    &NoopCheckpoint,
                    Some(&explicit),
                    |candidate, _| {
                        if let FontCandidate::Loaded(face) = candidate {
                            seen.push((
                                face.metadata().family().unwrap_or_default().to_owned(),
                                face.metadata().weight,
                            ));
                            if face.metadata().weight == FontWeight(700) {
                                return Ok(Some(face.metadata().weight));
                            }
                        }
                        Ok(None)
                    },
                )
                .unwrap()
                .unwrap();
            assert_eq!(chosen, FontWeight(700));
            assert_eq!(
                seen,
                vec![
                    ("Foo".to_owned(), FontWeight(400)),
                    ("FOO".to_owned(), FontWeight(700))
                ]
            );
        },
    );
}

#[test]
fn family_face_infos_enforces_metadata_limit_and_refreshed_detects_in_place_file_update() {
    use crate::FontLimits;
    with_catalog(
        "",
        |root| {
            std::fs::write(
                root.join("fonts").join("mutable.ttf"),
                font("BeforeEdit", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |root| {
            let catalog = std::sync::Arc::new(Catalog::new().unwrap());
            let mut preflight = 0;
            let infos = catalog
                .family_face_infos(
                    "BeforeEdit",
                    &FontLimits::default(),
                    &mut preflight,
                    &NoopCheckpoint,
                )
                .unwrap();
            assert_eq!(infos.len(), 1);

            // `max_metadata_bytes = 0` must reject non-empty `family_face_infos` results (P2-15).
            let zero_meta = FontLimits {
                max_metadata_bytes: 0,
                ..FontLimits::default()
            };
            let err = catalog
                .family_face_infos("BeforeEdit", &zero_meta, &mut preflight, &NoopCheckpoint)
                .unwrap_err();
            assert_eq!(
                err.resource_limit().map(|l| l.resource),
                Some(crate::budget::ResourceKind::MetadataBytes)
            );

            // Overwrite the font file in-place (preserving parent directory entries and mtime)
            // and clear Fontconfig's binary dir cache (simulating `fc-cache -f` while `fonts/`
            // mtime and `fonts.conf` stay unchanged so `FcConfigUptoDate` still returns true):
            // `refreshed(true)` must detect the file watch change and reload `AfterEditLonger` (P2-16).
            let fonts_dir = root.join("fonts");
            let orig_dir_mtime = fonts_dir.metadata().unwrap().modified().unwrap();
            std::fs::write(
                fonts_dir.join("mutable.ttf"),
                font("AfterEditLonger", 400, &[('A', 1), ('B', 2)]),
            )
            .unwrap();
            let _ = std::fs::remove_dir_all(root.join("cache"));
            std::fs::create_dir_all(root.join("cache")).unwrap();
            let _ = std::fs::File::open(&fonts_dir)
                .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_dir_mtime)));
            let refreshed = catalog.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                !std::sync::Arc::ptr_eq(&catalog, &refreshed),
                "in-place font file modification must invalidate cached Fontconfig catalog"
            );
            let after_infos = refreshed
                .family_face_infos(
                    "AfterEditLonger",
                    &FontLimits::default(),
                    &mut preflight,
                    &NoopCheckpoint,
                )
                .unwrap();
            assert_eq!(after_infos.len(), 1);
        },
    );
}

#[test]
fn static_scan_rule_postscript_alias_absent_from_physical_id6_falls_through_to_real_face() {
    for mode in ["append", "prepend", "assign"] {
        let rule = format!(
            r#"<match target="scan">
                 <test name="family"><string>FakeAliasFont</string></test>
                 <edit name="postscriptname" mode="{mode}"><string>RealTarget-400</string></edit>
               </match>"#
        );
        with_catalog(
            &rule,
            |root| {
                // Sort FakeAliasFont before RealTarget so Fontconfig sees the synthetic alias first.
                fs::write(
                    root.join("fonts/00-fake.ttf"),
                    font("FakeAliasFont", 400, &[('A', 1)]),
                )
                .unwrap();
                fs::write(
                    root.join("fonts/01-real.ttf"),
                    font("RealTarget", 400, &[('A', 1)]),
                )
                .unwrap();
            },
            |_| {
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let catalog = CatalogBuilder::new()
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let registry = FontRegistry::new(catalog);
                let matched = registry
                    .resolve_post_script_name("RealTarget-400", &NoopCheckpoint)
                    .unwrap()
                    .expect("real face with matching physical ID 6 must be selected");
                assert_eq!(matched.face.metadata().family(), Some("RealTarget"));
                assert_eq!(
                    matched.face.metadata().post_script_name.as_deref(),
                    Some("RealTarget-400")
                );
            },
        );
    }
}

#[test]
fn secondary_post_script_name_lookup_uses_retained_snapshot_after_disk_deletion() {
    use crate::test_font::{sfnt, tables};

    fn dual_ps_name_table(family: &str, primary_ps: &str, secondary_ps: &str) -> Vec<u8> {
        let records: &[(u16, u16, &str)] = &[
            (0x0409, 1, family),
            (0x0409, 2, "Regular"),
            (0x0409, 4, family),
            (0x0409, 6, primary_ps),
            (0x0804, 6, secondary_ps),
        ];
        let mut strings = Vec::new();
        let mut entries = Vec::with_capacity(records.len());
        for &(lang, id, text) in records {
            let offset = u16::try_from(strings.len()).unwrap();
            let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let len = u16::try_from(encoded.len()).unwrap();
            strings.extend_from_slice(&encoded);
            entries.push((3_u16, 1_u16, lang, id, len, offset));
        }
        let header_len = 6 + entries.len() * 12;
        let mut out = Vec::with_capacity(header_len + strings.len());
        out.extend_from_slice(&0_u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
        for (p, e, l, id, len, off) in entries {
            for v in [p, e, l, id, len, off] {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        out.extend_from_slice(&strings);
        out
    }

    with_catalog(
        r#"<match target="scan">
             <test name="family"><string>RetainedDualPS</string></test>
             <edit name="postscriptname" mode="append"><string>RetainedSecondary-400</string></edit>
           </match>"#,
        |root| {
            let mut tbls = tables("RetainedDualPS", 400, &[('A', 1)]);
            for (tag, data) in &mut tbls {
                if tag == b"name" {
                    *data = dual_ps_name_table(
                        "RetainedDualPS",
                        "RetainedPrimary-400",
                        "RetainedSecondary-400",
                    );
                }
            }
            fs::write(root.join("fonts/dual-ps.ttf"), sfnt(&tbls)).unwrap();
        },
        |root| {
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let catalog = CatalogBuilder::new()
                .with_platform(platform)
                .build(&NoopCheckpoint)
                .unwrap();
            let registry = FontRegistry::new(catalog);
            // Step 1: Admit the font into immutable registry snapshots via family lookup.
            let admitted = registry
                .resolve(&FontQuery::new(["RetainedDualPS"]), &NoopCheckpoint)
                .unwrap()
                .expect("family must resolve");
            // Step 2: Delete the backing file on disk.
            fs::remove_file(root.join("fonts/dual-ps.ttf")).unwrap();
            // Step 3: Querying the genuine secondary ID 6 name must reuse the retained snapshot
            // without reopening the deleted disk file.
            let matched = registry
                .resolve_post_script_name("RetainedSecondary-400", &NoopCheckpoint)
                .unwrap()
                .expect("retained snapshot must satisfy secondary ID 6 query after disk deletion");
            assert_eq!(matched.face.face_key(), admitted.face.face_key());
        },
    );
}

#[test]
fn truncated_font_file_watches_do_not_report_false_refresh_and_detect_tail_edits() {
    with_catalog(
        "",
        |root| {
            for idx in 0..5usize {
                fs::write(
                    root.join("fonts").join(format!("font-{idx:02}.ttf")),
                    font(&format!("TruncFont{idx}"), 400, &[('A', 1)]),
                )
                .unwrap();
            }
        },
        |root| {
            let catalog = Arc::new(Catalog::new_with_watch_limit(2).unwrap());
            assert!(catalog.font_file_watches_truncated);

            // Unchanged environment with truncated watch list must NOT report false changes.
            let r1 = catalog.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(Arc::ptr_eq(&catalog, &r1));
            let r2 = r1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(Arc::ptr_eq(&catalog, &r2));

            // Modifying a file beyond the truncated watch limit must be detected via the full
            // inventory digest even when parent dir mtime is preserved.
            let fonts_dir = root.join("fonts");
            let orig_dir_mtime = fonts_dir.metadata().unwrap().modified().unwrap();
            fs::write(
                fonts_dir.join("font-04.ttf"),
                font("TruncFont4Edited", 400, &[('A', 1), ('B', 2)]),
            )
            .unwrap();
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();
            let _ = fs::File::open(&fonts_dir)
                .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_dir_mtime)));
            let r3 = r2.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                !Arc::ptr_eq(&r2, &r3),
                "in-place edit past truncated watch limit must trigger reload"
            );
            let mut preflight = 0;
            let infos = r3
                .family_face_infos(
                    "TruncFont4Edited",
                    &crate::FontLimits::default(),
                    &mut preflight,
                    &NoopCheckpoint,
                )
                .unwrap();
            assert_eq!(infos.len(), 1);
        },
    );
}

#[test]
fn large_raw_name_table_cold_postscript_lookup_succeeds() {
    use crate::test_font::{sfnt, tables};

    fn font_with_large_license(family: &str, ps: &str, license_len: usize) -> Vec<u8> {
        let license = "L".repeat(license_len);
        let records: &[(u16, u16, &str)] = &[
            (0x0409, 1, family),
            (0x0409, 2, "Regular"),
            (0x0409, 4, family),
            (0x0409, 6, ps),
            (0x0409, 13, &license),
        ];
        let mut strings = Vec::new();
        let mut entries = Vec::with_capacity(records.len());
        for &(lang, id, text) in records {
            let offset = u16::try_from(strings.len()).unwrap();
            let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let len = u16::try_from(encoded.len()).unwrap();
            strings.extend_from_slice(&encoded);
            entries.push((3_u16, 1_u16, lang, id, len, offset));
        }
        let header_len = 6 + entries.len() * 12;
        let mut out = Vec::with_capacity(header_len + strings.len());
        out.extend_from_slice(&0_u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
        for (p, e, l, id, len, off) in entries {
            for v in [p, e, l, id, len, off] {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        out.extend_from_slice(&strings);
        let mut tbls = tables(family, 400, &[('A', 1)]);
        for (tag, data) in &mut tbls {
            if tag == b"name" {
                *data = out.clone();
            }
        }
        sfnt(&tbls)
    }

    // P2-8: A font whose raw `name` table has a large license (> tight `max_metadata_bytes`)
    // must still resolve on cold PostScript lookup and fall through cleanly when carrying a
    // synthetic scan-rule alias.
    with_catalog(
        r#"<match target="scan">
             <test name="family"><string>BigLicenseFake</string></test>
             <edit name="postscriptname" mode="prepend"><string>BigLicenseReal-400</string></edit>
           </match>"#,
        |root| {
            fs::write(
                root.join("fonts/00-big-fake.ttf"),
                font_with_large_license("BigLicenseFake", "BigLicenseFake-400", 12_000),
            )
            .unwrap();
            fs::write(
                root.join("fonts/01-big-real.ttf"),
                font_with_large_license("BigLicenseReal", "BigLicenseReal-400", 12_000),
            )
            .unwrap();
        },
        |_| {
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            // Raw `name` table is ~24 KiB (> 16 KiB), while parsed metadata is < 4 KiB.
            let catalog = CatalogBuilder::new()
                .with_limits(crate::FontLimits {
                    max_metadata_bytes: 16 * 1024,
                    ..crate::FontLimits::default()
                })
                .with_platform(platform)
                .build(&NoopCheckpoint)
                .unwrap();
            let registry = FontRegistry::new(catalog);
            let matched = registry
                .resolve_post_script_name("BigLicenseReal-400", &NoopCheckpoint)
                .unwrap()
                .expect("cold PostScript lookup with large raw name table must succeed");
            assert_eq!(matched.face.metadata().family(), Some("BigLicenseReal"));
            assert!(
                registry.stats().preflight_bytes < 8 * 1024,
                "targeted ID 6 probe must not read the 24 KiB raw license string (preflight_bytes={})",
                registry.stats().preflight_bytes
            );
        },
    );
}

#[test]
fn large_multi_megabyte_name_table_cold_postscript_probe_stays_small() {
    use crate::test_font::{sfnt, tables};

    // Build a font whose raw `name` table has > 3 MiB of trailing padding/strings while
    // `max_metadata_bytes` stays at the 64 MiB default: the targeted ID 6 preflight probe must
    // read only the record headers and ID 6 string slice, never the full 3 MiB table.
    fn font_with_padded_name_table(family: &str, ps: &str, pad_bytes: usize) -> Vec<u8> {
        let records: &[(u16, u16, &str)] = &[
            (0x0409, 1, family),
            (0x0409, 2, "Regular"),
            (0x0409, 4, family),
            (0x0409, 6, ps),
        ];
        let mut strings = Vec::new();
        let mut entries = Vec::with_capacity(records.len());
        for &(lang, id, text) in records {
            let offset = u16::try_from(strings.len()).unwrap();
            let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let len = u16::try_from(encoded.len()).unwrap();
            strings.extend_from_slice(&encoded);
            entries.push((3_u16, 1_u16, lang, id, len, offset));
        }
        let header_len = 6 + entries.len() * 12;
        let mut out = Vec::with_capacity(header_len + strings.len() + pad_bytes);
        out.extend_from_slice(&0_u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
        for (p, e, l, id, len, off) in entries {
            for v in [p, e, l, id, len, off] {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        out.extend_from_slice(&strings);
        out.resize(out.len() + pad_bytes, b'P');
        let mut tbls = tables(family, 400, &[('A', 1)]);
        for (tag, data) in &mut tbls {
            if tag == b"name" {
                *data = out.clone();
            }
        }
        sfnt(&tbls)
    }

    with_catalog(
        r#"<match target="scan">
             <test name="family"><string>HugeNameFake</string></test>
             <edit name="postscriptname" mode="prepend"><string>HugeNameReal-400</string></edit>
           </match>"#,
        |root| {
            fs::write(
                root.join("fonts/00-huge-fake.ttf"),
                font_with_padded_name_table("HugeNameFake", "HugeNameFake-400", 3 * 1024 * 1024),
            )
            .unwrap();
            fs::write(
                root.join("fonts/01-huge-real.ttf"),
                font("HugeNameReal", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |_| {
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let catalog = CatalogBuilder::new()
                .with_platform(platform)
                .build(&NoopCheckpoint)
                .unwrap();
            let registry = FontRegistry::new(catalog);
            let matched = registry
                .resolve_post_script_name("HugeNameReal-400", &NoopCheckpoint)
                .unwrap()
                .expect("must fall through synthetic alias to real face");
            assert_eq!(matched.face.metadata().family(), Some("HugeNameReal"));
            assert!(
                registry.stats().preflight_bytes < 64 * 1024,
                "3 MiB raw name table must never be read in full during ID 6 probe (preflight_bytes={})",
                registry.stats().preflight_bytes
            );
        },
    );
}

fn assert_delayed_binary_cache_rebuild_refreshes(watch_limit: usize) {
    // P2-10: Delayed Fontconfig binary cache rebuild after an earlier refresh with stale cache
    // must be detected for both full and truncated font watch lists even when font/dir/config
    // timestamps no longer change.
    with_catalog(
        "",
        |root| {
            fs::write(
                root.join("fonts/00-other.ttf"),
                font("OtherStatic", 400, &[('A', 1)]),
            )
            .unwrap();
            fs::write(
                root.join("fonts/01-mutable.ttf"),
                font("BeforeDelayedCache", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |root| {
            let c0 = Arc::new(Catalog::new_with_watch_limit(watch_limit).unwrap());
            let fonts_dir = root.join("fonts");
            let orig_dir_mtime = fonts_dir.metadata().unwrap().modified().unwrap();
            // Step 1: Edit font in-place while preserving dir mtime so Fontconfig's binary
            // `.cache-*` file remains stale, then refresh once (captures new file stamp + old pattern).
            fs::write(
                fonts_dir.join("01-mutable.ttf"),
                font("AfterDelayedCache", 400, &[('A', 1), ('B', 2)]),
            )
            .unwrap();
            let _ = fs::File::open(&fonts_dir)
                .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_dir_mtime)));
            let c1 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(!Arc::ptr_eq(&c0, &c1));

            // Step 2: Now clear/rebuild the binary cache directory while keeping `fonts/`,
            // `fonts.conf`, and `01-mutable.ttf` completely untouched -> second refresh MUST
            // detect the cache change and expose `AfterDelayedCache`!
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();
            let c2 = c1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                !Arc::ptr_eq(&c1, &c2),
                "delayed binary cache rebuild must trigger reload (watch_limit={watch_limit})"
            );
            let mut preflight = 0;
            let infos = c2
                .family_face_infos(
                    "AfterDelayedCache",
                    &crate::FontLimits::default(),
                    &mut preflight,
                    &NoopCheckpoint,
                )
                .unwrap();
            assert_eq!(infos.len(), 1);
        },
    );
}

#[test]
fn delayed_binary_cache_rebuild_refreshes_full_watch_list() {
    assert_delayed_binary_cache_rebuild_refreshes(4096);
}

#[test]
fn delayed_binary_cache_rebuild_refreshes_truncated_watch_list() {
    assert_delayed_binary_cache_rebuild_refreshes(1);
}

#[test]
fn truncated_cache_file_watches_detect_tail_cache_rebuild_without_false_refresh() {
    // P2-7 & P2-8: When `.cache-*` files exceed the cache watch cap, unchanged refreshes must
    // still be idempotent (`Arc::ptr_eq`), and an in-place/tail cache rebuild while keeping dir
    // and font timestamps unchanged must still be detected via full inventory digest comparison.
    with_catalog(
        "",
        |root| {
            fs::create_dir_all(root.join("cache")).unwrap();
            // Seed an extra decoy `.cache-` file so the cache watch limit of 1 truncates.
            fs::write(root.join("cache/00000000-decoy.cache-9"), b"decoy").unwrap();
            fs::write(
                root.join("fonts/00-mutable.ttf"),
                font("BeforeTruncCache", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |root| {
            let c0 = Arc::new(Catalog::new_with_watch_limits(4096, 1, 2048).unwrap());
            // First explicit refresh with nothing changed must remain idempotent.
            let c0_same = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                Arc::ptr_eq(&c0, &c0_same),
                "unchanged refresh with truncated cache watch list must not false-reload"
            );

            let fonts_dir = root.join("fonts");
            let orig_dir_mtime = fonts_dir.metadata().unwrap().modified().unwrap();
            fs::write(
                fonts_dir.join("00-mutable.ttf"),
                font("AfterTruncCache", 400, &[('A', 1), ('B', 2)]),
            )
            .unwrap();
            let _ = fs::File::open(&fonts_dir)
                .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_dir_mtime)));
            let c1 = c0_same.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(!Arc::ptr_eq(&c0_same, &c1));

            // Rebuild binary cache while preserving `cache/` directory mtime and keeping `fonts/`,
            // `fonts.conf`, and `00-mutable.ttf` completely untouched.
            let cache_dir = root.join("cache");
            let orig_cache_mtime = cache_dir.metadata().unwrap().modified().unwrap();
            for entry in fs::read_dir(&cache_dir).unwrap().flatten() {
                let p = entry.path();
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains(".cache-") && !n.contains("decoy"))
                {
                    let _ = fs::remove_file(p);
                }
            }
            let _ = fs::File::open(&cache_dir)
                .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_cache_mtime)));

            let c2 = c1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                !Arc::ptr_eq(&c1, &c2),
                "truncated cache watch list must still detect tail binary cache rebuild"
            );
            let mut preflight = 0;
            let infos = c2
                .family_face_infos(
                    "AfterTruncCache",
                    &crate::FontLimits::default(),
                    &mut preflight,
                    &NoopCheckpoint,
                )
                .unwrap();
            assert_eq!(infos.len(), 1);
        },
    );
}

#[test]
fn refresh_checkpoint_reentrant_open_does_not_deadlock() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    // P1-1 & P2-9: Calling `PlatformCatalog::open` from inside `load_with_watch_limits`'s
    // `scan_patterns` loop (deterministically AFTER `FcInitLoadConfigAndFonts`, via
    // `guard.outside`) must never deadlock on `CONFIG_LOCK`, `LEGACY_ABI`, or `self.fontconfig`.
    with_catalog(
        "",
        |root| {
            install(root, "ReentrantAlpha");
        },
        |_| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let opened_nested = Arc::new(AtomicBool::new(false));
                let opened_flag = Arc::clone(&opened_nested);
                super::config::set_test_after_fc_load_hook(Some(Box::new(move || {
                    let _nested = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                    opened_flag.store(true, Ordering::SeqCst);
                })));
                let changed = platform.refresh(&NoopCheckpoint).unwrap();
                super::config::set_test_after_fc_load_hook(None);
                let _ = tx.send((opened_nested.load(Ordering::SeqCst), changed));
            });
            let (nested_ran, changed) = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("re-entrant PlatformCatalog::open inside refresh scan_patterns deadlocked");
            assert!(
                nested_ran,
                "expected nested PlatformCatalog::open to run inside scan_patterns after FcInitLoadConfigAndFonts"
            );
            assert!(!changed);
        },
    );
}

#[test]
fn cache_dir_entry_scan_cap_and_watch_adoption_on_unchanged_refresh() {
    // P2-5: A cache directory with many non-`.cache-*` files bounds scanning via
    // `cache_scan_entry_limit`, while a normal cache dir adopts complete watches on the first
    // unchanged refresh so subsequent refreshes stay on the fast path.
    with_catalog(
        "",
        |root| {
            fs::create_dir_all(root.join("cache")).unwrap();
            for i in 0..8 {
                fs::write(root.join(format!("cache/noise-{i:02}.tmp")), b"noise").unwrap();
            }
            fs::write(
                root.join("fonts/00-mutable.ttf"),
                font("BeforeNoiseCap", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |_| {
            // Case A: With entry cap smaller than the 8 noise files, watches stay incomplete
            // (bounded scan) without false reloads on unchanged refresh.
            let c_capped = Arc::new(Catalog::new_with_watch_limits(4096, 256, 4).unwrap());
            let c_capped_same = c_capped.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(Arc::ptr_eq(&c_capped, &c_capped_same));

            // Case B: With generous entry cap, unchanged refresh adopts complete cache watches on
            // the existing `Arc` (keeping `Arc::ptr_eq`) and subsequent unchanged refreshes remain
            // idempotent.
            let c_full = Arc::new(Catalog::new_with_watch_limits(4096, 256, 2048).unwrap());
            let c_full_1 = c_full.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(Arc::ptr_eq(&c_full, &c_full_1));
            let c_full_2 = c_full_1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(Arc::ptr_eq(&c_full_1, &c_full_2));
        },
    );
}

#[test]
fn many_same_length_id6_records_cold_and_warm_postscript_lookup_agree() {
    use crate::test_font::{sfnt, tables};

    // P2-6: 260 decoy 64-byte ID 6 records before the real matching 261st ID 6 record must
    // resolve identically on both cold and warm lookups instead of hitting a 16 KiB cap and
    // caching a false negative miss.
    let target_ps = "MatchTargetPostScriptNameExact32";
    assert_eq!(target_ps.len(), 32); // 64 bytes in UTF-16BE
    let mut records: Vec<(u16, u16, String)> = vec![
        (0x0409, 1, "ManyId6Font".to_owned()),
        (0x0409, 2, "Regular".to_owned()),
        (0x0409, 4, "ManyId6Font".to_owned()),
    ];
    for i in 0..260u16 {
        records.push((0x0409, 6, format!("DecoyPostScriptNamePadding_{i:05}")));
    }
    records.push((0x0409, 6, target_ps.to_owned()));

    let mut strings = Vec::new();
    let mut entries = Vec::with_capacity(records.len());
    for (lang, id, text) in &records {
        let offset = u16::try_from(strings.len()).unwrap();
        let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let len = u16::try_from(encoded.len()).unwrap();
        strings.extend_from_slice(&encoded);
        entries.push((3_u16, 1_u16, *lang, *id, len, offset));
    }
    let header_len = 6 + entries.len() * 12;
    let mut name_table = Vec::with_capacity(header_len + strings.len());
    name_table.extend_from_slice(&0_u16.to_be_bytes());
    name_table.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
    name_table.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
    for (p, e, l, id, len, off) in entries {
        for v in [p, e, l, id, len, off] {
            name_table.extend_from_slice(&v.to_be_bytes());
        }
    }
    name_table.extend_from_slice(&strings);
    let mut tbls = tables("ManyId6Font", 400, &[('A', 1)]);
    for (tag, data) in &mut tbls {
        if tag == b"name" {
            *data = name_table.clone();
        }
    }
    let font_bytes = sfnt(&tbls);

    with_catalog(
        &format!(
            r#"<match target="scan">
                 <test name="family"><string>ManyId6Font</string></test>
                 <edit name="postscriptname" mode="append"><string>{target_ps}</string></edit>
               </match>"#
        ),
        |root| {
            fs::write(root.join("fonts/many-id6.ttf"), &font_bytes).unwrap();
        },
        |_| {
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let catalog = CatalogBuilder::new()
                .with_platform(platform)
                .build(&NoopCheckpoint)
                .unwrap();
            let reg_cold = FontRegistry::new(catalog.clone());
            let cold = reg_cold
                .resolve_post_script_name(target_ps, &NoopCheckpoint)
                .unwrap()
                .expect("cold PostScript lookup must find the 261st ID 6 record");
            assert_eq!(cold.face.metadata().family(), Some("ManyId6Font"));

            let reg_warm = FontRegistry::new(catalog);
            assert!(
                reg_warm
                    .resolve(&FontQuery::new(["ManyId6Font"]), &NoopCheckpoint)
                    .unwrap()
                    .is_some()
            );
            let warm = reg_warm
                .resolve_post_script_name(target_ps, &NoopCheckpoint)
                .unwrap()
                .expect("warm PostScript lookup must agree with cold lookup");
            assert_eq!(warm.face.face_key(), cold.face.face_key());
        },
    );
}

#[cfg(feature = "system-scan")]
#[test]
fn redirected_scan_root_evicts_stale_natively_admitted_snapshot() {
    use crate::SystemScanner;

    // P2-3: When a scan root redirects to a directory whose font file was previously natively
    // admitted via Fontconfig and then overwritten on disk, `FontRegistry::refresh_path` on a
    // sibling file must evict the stale native snapshot while preserving unchanged warm snapshots.
    with_catalog(
        "",
        |root| {
            for mode in ["eager", "lazy"] {
                let dir_a = root.join(format!("scan_a_{mode}"));
                let dir_b = root.join("fonts").join(format!("scan_b_{mode}"));
                fs::create_dir_all(&dir_a).unwrap();
                fs::create_dir_all(&dir_b).unwrap();
                fs::write(
                    dir_a.join("a.ttf"),
                    font(&format!("ScanA_{mode}"), 400, &[('A', 1)]),
                )
                .unwrap();
                fs::write(
                    dir_b.join("x.ttf"),
                    font(&format!("NativeV1_{mode}"), 400, &[('A', 1)]),
                )
                .unwrap();
                fs::write(
                    dir_b.join("unchanged.ttf"),
                    font(&format!("NativeKeep_{mode}"), 400, &[('K', 1)]),
                )
                .unwrap();
                fs::write(
                    dir_b.join("y.ttf"),
                    font(&format!("ScanBY_{mode}"), 400, &[('B', 1)]),
                )
                .unwrap();
            }
        },
        |root| {
            for (mode, lazy) in [("eager", false), ("lazy", true)] {
                let dir_a = root.join(format!("scan_a_{mode}"));
                let dir_b = root.join("fonts").join(format!("scan_b_{mode}"));
                let scan_link = root.join(format!("scan_link_{mode}"));
                std::os::unix::fs::symlink(&dir_a, &scan_link).unwrap();

                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let catalog = CatalogBuilder::new()
                    .with_platform(platform)
                    .with_system_scanner(
                        SystemScanner::from_roots([&scan_link]).with_lazy_hashing(lazy),
                    )
                    .build(&NoopCheckpoint)
                    .unwrap();
                let registry = FontRegistry::new(catalog);

                // Step 1: Natively admit `dir_b/x.ttf` (V1) and `dir_b/unchanged.ttf` via Fontconfig.
                let v1_family = format!("NativeV1_{mode}");
                let keep_family = format!("NativeKeep_{mode}");
                let v2_family = format!("ScannedV2_{mode}");
                let v1 = registry
                    .resolve(&FontQuery::new([v1_family.as_str()]), &NoopCheckpoint)
                    .unwrap()
                    .expect("NativeV1 must resolve via Fontconfig");
                assert_eq!(v1.face.metadata().family(), Some(v1_family.as_str()));
                let keep = registry
                    .resolve(&FontQuery::new([keep_family.as_str()]), &NoopCheckpoint)
                    .unwrap()
                    .expect("NativeKeep must resolve via Fontconfig");
                assert_eq!(keep.face.metadata().family(), Some(keep_family.as_str()));
                assert_eq!(registry.stats().snapshot_files, 2);

                // Step 2: Overwrite `dir_b/x.ttf` on disk with a different font (V2) while leaving
                // `dir_b/unchanged.ttf` intact, then redirect `scan_link` from `dir_a` to `dir_b`.
                fs::write(
                    dir_b.join("x.ttf"),
                    font(&v2_family, 400, &[('X', 1), ('Y', 2)]),
                )
                .unwrap();
                fs::remove_file(&scan_link).unwrap();
                std::os::unix::fs::symlink(&dir_b, &scan_link).unwrap();

                // Step 3: Refresh a sibling (`dir_b/y.ttf`), NOT `x.ttf`.
                let updated = registry
                    .refresh_path(&dir_b.join("y.ttf"), &NoopCheckpoint)
                    .unwrap();
                assert_eq!(
                    updated.stats().snapshot_files,
                    1,
                    "stale NativeV1 snapshot must be evicted while unchanged NativeKeep survives (mode={mode})"
                );

                // Step 4: Admitting the newly scanned `ScannedV2` face must succeed cleanly without
                // `ErrorKind::SourceChanged`.
                let v2_candidate = updated
                    .catalog()
                    .faces_by_family(&v2_family)
                    .next()
                    .expect("redirected scan root must index ScannedV2");
                assert!(v2_candidate.covers_scalar('X'));
                let v2_admitted = updated
                    .admit(v2_candidate, &NoopCheckpoint)
                    .expect("admitting redirected ScannedV2 must not fail with SourceChanged");
                assert_eq!(v2_admitted.metadata().family(), Some(v2_family.as_str()));
                assert_ne!(v2_admitted.content_digest(), v1.face.content_digest());
            }
        },
    );
}

#[test]
fn concurrent_refresh_no_regression_matching_attr_digest_and_cancel() {
    use crate::test_font::{sfnt, tables};
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn font_with_fixed_ps(
        family: &str,
        fixed_ps: &str,
        weight: u16,
        glyphs: &[(char, u16)],
    ) -> Vec<u8> {
        let records: &[(u16, u16, &str)] = &[
            (0x0409, 1, family),
            (0x0409, 2, "Regular"),
            (0x0409, 4, family),
            (0x0409, 6, fixed_ps),
        ];
        let mut strings = Vec::new();
        let mut entries = Vec::with_capacity(records.len());
        for &(lang, id, text) in records {
            let offset = u16::try_from(strings.len()).unwrap();
            let encoded: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let len = u16::try_from(encoded.len()).unwrap();
            strings.extend_from_slice(&encoded);
            entries.push((3_u16, 1_u16, lang, id, len, offset));
        }
        let header_len = 6 + entries.len() * 12;
        let mut name_table = Vec::with_capacity(header_len + strings.len());
        name_table.extend_from_slice(&0_u16.to_be_bytes());
        name_table.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
        name_table.extend_from_slice(&u16::try_from(header_len).unwrap().to_be_bytes());
        for (p, e, l, id, len, off) in entries {
            for v in [p, e, l, id, len, off] {
                name_table.extend_from_slice(&v.to_be_bytes());
            }
        }
        name_table.extend_from_slice(&strings);
        let mut tbls = tables(family, weight, glyphs);
        for (tag, data) in &mut tbls {
            if tag == b"name" {
                *data = name_table.clone();
            }
        }
        sfnt(&tbls)
    }

    // Round 8 P1-3 + Round 9 P2-4, P2-7, P2-9:
    // 1. Concurrent refreshes on two handles sharing `FontconfigState` using deterministic post-load
    //    hook: Thread A loads GenBeta, pauses AFTER `FcInitLoadConfigAndFonts`, Thread B publishes
    //    GenGamma; Thread A's CAS retry must never regress shared state back to GenBeta.
    // 2. External update during load (with NO second Rust publisher): stability check retries and
    //    catches GenDelta cleanly instead of returning torn GenGamma patterns + GenDelta stamps.
    // 3. Matching-attribute-only change (fixed family + fixed ID 6 PostScript name, changing ONLY
    //    weight & cmap coverage) under truncated cache watches forces `same_inventory` and detects
    //    the change purely through the extended pattern/charset digest.
    // 4. Cooperative cancellation aborts inside `load_with_watch_limits` traversal.
    with_catalog(
        "",
        |root| {
            fs::write(
                root.join("fonts/00-live.ttf"),
                font("GenAlpha", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |root| {
            let mut platform_a = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let mut platform_b = platform_a.for_operation();
            assert!(!platform_a.refresh(&NoopCheckpoint).unwrap());

            // Step 1 (CAS concurrency): transition A -> B on disk.
            let live_path = root.join("fonts/00-live.ttf");
            fs::write(&live_path, font("GenBeta", 400, &[('A', 1), ('B', 2)])).unwrap();
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();

            let t1_loaded_b = Arc::new(Barrier::new(2));
            let t2_published_c = Arc::new(Barrier::new(2));
            let t1_b = Arc::clone(&t1_loaded_b);
            let t2_c = Arc::clone(&t2_published_c);

            let handle_a = std::thread::spawn(move || {
                let hook_ran = Arc::new(AtomicBool::new(false));
                let hook_flag = Arc::clone(&hook_ran);
                // Deterministic hook fires inside `scan_patterns` AFTER `FcInitLoadConfigAndFonts`
                // has loaded GenBeta into `fresh`.
                super::config::set_test_after_fc_load_hook(Some(Box::new(move || {
                    hook_flag.store(true, Ordering::SeqCst);
                    t1_b.wait();
                    t2_c.wait();
                })));
                let changed = platform_a.refresh(&NoopCheckpoint).unwrap();
                super::config::set_test_after_fc_load_hook(None);
                assert!(hook_ran.load(Ordering::SeqCst));
                (platform_a, changed)
            });

            t1_loaded_b.wait();
            fs::write(
                &live_path,
                font("GenGamma", 400, &[('A', 1), ('B', 2), ('C', 3)]),
            )
            .unwrap();
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();
            assert!(platform_b.refresh(&NoopCheckpoint).unwrap());
            t2_published_c.wait();

            let (platform_a, changed_a) = handle_a.join().unwrap();
            assert!(changed_a);
            let probe = platform_a.for_operation();
            assert_eq!(
                probe
                    .family_faces("GenGamma", &NoopCheckpoint)
                    .unwrap()
                    .len(),
                1
            );
            assert!(
                probe
                    .family_faces("GenBeta", &NoopCheckpoint)
                    .unwrap()
                    .is_empty()
            );

            // Step 2 (External update with NO second Rust publisher, Round 9 P2-4):
            // Mutate disk to `GenDelta` inside the post-load hook during a single refresh; the
            // stability check in `load_with_watch_limits` must retry and observe `GenDelta`.
            let mut platform_ext = platform_a.for_operation();
            fs::write(&live_path, font("GenPreExt", 400, &[('P', 1)])).unwrap();
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();
            let live_for_hook = live_path.clone();
            let cache_for_hook = root.join("cache");
            super::config::set_test_after_fc_load_hook(Some(Box::new(move || {
                fs::write(&live_for_hook, font("GenDelta", 400, &[('D', 1), ('E', 2)])).unwrap();
                let _ = fs::remove_dir_all(&cache_for_hook);
                fs::create_dir_all(&cache_for_hook).unwrap();
            })));
            assert!(platform_ext.refresh(&NoopCheckpoint).unwrap());
            super::config::set_test_after_fc_load_hook(None);
            assert_eq!(
                platform_ext
                    .family_faces("GenDelta", &NoopCheckpoint)
                    .unwrap()
                    .len(),
                1,
                "post-load stability retry must catch external font updates without a second Rust publisher"
            );

            // Step 3 (Fixed family + fixed ID 6 PostScript name, weight/charset-only change under
            // truncated cache watches so `same_inventory` MUST evaluate the pattern digest):
            fs::write(
                &live_path,
                font_with_fixed_ps("AttrOnly", "AttrOnly-FixedPS", 400, &[('A', 1)]),
            )
            .unwrap();
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();
            fs::write(root.join("cache/00-decoy.cache-9"), b"d0").unwrap();
            fs::write(root.join("cache/01-decoy.cache-9"), b"d1").unwrap();
            let cat_trunc = Arc::new(Catalog::new_with_watch_limits(4096, 1, 2048).unwrap());
            // Keep dir mtime identical, overwrite with identical family + identical ID 6 PS name
            // and different weight (700) & cmap ('Z').
            let fonts_dir = root.join("fonts");
            let orig_dir_mtime = fonts_dir.metadata().unwrap().modified().unwrap();
            fs::write(
                &live_path,
                font_with_fixed_ps("AttrOnly", "AttrOnly-FixedPS", 700, &[('Z', 1)]),
            )
            .unwrap();
            let _ = fs::remove_dir_all(root.join("cache"));
            fs::create_dir_all(root.join("cache")).unwrap();
            fs::write(root.join("cache/00-decoy.cache-9"), b"d0").unwrap();
            fs::write(root.join("cache/01-decoy.cache-9"), b"d1").unwrap();
            let _ = fs::File::open(&fonts_dir)
                .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_dir_mtime)));

            let cat_after = cat_trunc.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                !Arc::ptr_eq(&cat_trunc, &cat_after),
                "weight/charset-only change with identical family & PostScript name must invalidate inventory digest"
            );
            assert_ne!(
                cat_trunc.pattern_attr_digest_ignoring_stamps(),
                cat_after.pattern_attr_digest_ignoring_stamps(),
                "extended pattern digest must change on weight/charset-only diff even when path/stamp/family/PS are identical"
            );
            let mut preflight = 0;
            let infos = cat_after
                .family_face_infos(
                    "AttrOnly",
                    &crate::FontLimits::default(),
                    &mut preflight,
                    &NoopCheckpoint,
                )
                .unwrap();
            assert_eq!(infos.len(), 1);
            assert_eq!(infos[0].weight, crate::FontWeight(700));

            // Step 4 (P2-7): Verify cancellation inside `load_with_watch_limits` traversal.
            let cancel_checks = AtomicUsize::new(0);
            let cancel_cp = CheckpointFn::new(|stage| {
                if stage == Stage::Admission && cancel_checks.fetch_add(1, Ordering::SeqCst) >= 3 {
                    return Err(crate::control::Abort::Cancelled);
                }
                Ok(())
            });
            let mut platform_c = platform_ext.for_operation();
            let cancel_err = platform_c.refresh(&cancel_cp).unwrap_err();
            assert_eq!(cancel_err.kind(), crate::ErrorKind::Cancelled);
        },
    );
}

#[cfg(feature = "system-scan")]
#[test]
fn explicit_space_distinct_families_shadowed_native_redirect_and_native_to_explicit_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Round 9 P1-4, P2-2, P2-5, P2-6 combined in one isolated Fontconfig subprocess:
    with_catalog(
        "",
        |root| {
            let exp_shadow = root.join("fonts/exp_shadow");
            let exp_empty = root.join("exp_empty");
            let native_dir = root.join("fonts/native_promote");
            fs::create_dir_all(&exp_shadow).unwrap();
            fs::create_dir_all(&exp_empty).unwrap();
            fs::create_dir_all(&native_dir).unwrap();
            // P1-4 fixtures: two fonts with same descriptor (DupShadow, 400) and distinct PS names.
            fs::write(
                exp_shadow.join("00-a.ttf"),
                font("DupShadow", 400, &[('A', 1)]),
            )
            .unwrap();
            // Build `01-b.ttf` with a distinct PostScript name (`DupShadowB-PS`) and same descriptor.
            let mut b_tbls = crate::test_font::tables("DupShadow", 400, &[('A', 1), ('B', 2)]);
            for (tag, data) in &mut b_tbls {
                if tag == b"name" {
                    let records: &[(u16, u16, &str)] = &[
                        (0x0409, 1, "DupShadow"),
                        (0x0409, 2, "Regular"),
                        (0x0409, 4, "DupShadow"),
                        (0x0409, 6, "DupShadowB-PS"),
                    ];
                    let mut strings = Vec::new();
                    let mut entries = Vec::new();
                    for &(lang, id, text) in records {
                        let off = u16::try_from(strings.len()).unwrap();
                        let enc: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
                        let len = u16::try_from(enc.len()).unwrap();
                        strings.extend_from_slice(&enc);
                        entries.push((3_u16, 1_u16, lang, id, len, off));
                    }
                    let hdr = 6 + entries.len() * 12;
                    let mut nt = Vec::with_capacity(hdr + strings.len());
                    nt.extend_from_slice(&0_u16.to_be_bytes());
                    nt.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_be_bytes());
                    nt.extend_from_slice(&u16::try_from(hdr).unwrap().to_be_bytes());
                    for (p, e, l, id, len, off) in entries {
                        for v in [p, e, l, id, len, off] {
                            nt.extend_from_slice(&v.to_be_bytes());
                        }
                    }
                    nt.extend_from_slice(&strings);
                    *data = nt;
                }
            }
            fs::write(exp_shadow.join("01-b.ttf"), crate::test_font::sfnt(&b_tbls)).unwrap();

            // P2-2 fixture: single font natively discoverable, later promoted into explicit dir.
            fs::write(
                native_dir.join("promote.ttf"),
                font("NativePromote", 400, &[('P', 1)]),
            )
            .unwrap();
        },
        |root| {
            // P2-6: Explicit `"Foo Bar"` Regular + `"FooBar"` Bold must not merge on `"Foo Bar"` Bold query.
            {
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let cat = CatalogBuilder::new()
                    .with_source(font("Foo Bar", 400, &[('A', 1)]))
                    .with_source(font("FooBar", 700, &[('A', 1)]))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg = FontRegistry::new(cat);
                let q = FontQuery {
                    families: vec![crate::FamilyName::Named("Foo Bar".into())],
                    weight: crate::FontWeight(700),
                    ..FontQuery::default()
                };
                let matched = reg.resolve(&q, &NoopCheckpoint).unwrap().unwrap();
                assert_eq!(
                    matched.face.metadata().family(),
                    Some("Foo Bar"),
                    "space-distinct FooBar Bold must not override explicit Foo Bar Regular"
                );
            }

            // P1-4: Shadowed explicit file admitted via native PostScript lookup must be cleanly
            // evicted when its explicit directory redirects to empty (no unpaid resident blob).
            {
                let exp_shadow = root.join("fonts/exp_shadow");
                let exp_empty = root.join("exp_empty");
                let link_shadow = root.join("link_shadow");
                std::os::unix::fs::symlink(&exp_shadow, &link_shadow).unwrap();

                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let cat = CatalogBuilder::new()
                    .with_source(crate::FontSource::Directory(link_shadow.clone()))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg = FontRegistry::new(cat);
                let matched_b = reg
                    .resolve_post_script_name("DupShadowB-PS", &NoopCheckpoint)
                    .unwrap()
                    .expect("native Fontconfig lookup should admit shadowed DupShadowB-PS");
                assert_eq!(
                    matched_b.face.metadata().post_script_name.as_deref(),
                    Some("DupShadowB-PS")
                );

                fs::remove_file(&link_shadow).unwrap();
                std::os::unix::fs::symlink(&exp_empty, &link_shadow).unwrap();
                let updated = reg
                    .refresh_path(&root.join("unrelated.ttf"), &NoopCheckpoint)
                    .unwrap();
                assert_eq!(updated.stats().admitted_faces, 0);
                assert_eq!(updated.stats().resident_font_bytes, 0);
                assert_eq!(updated.stats().unique_resident_font_bytes, 0);
            }

            // P2-2: Native snapshot promoted into an explicit Directory under `max_files = 1,
            // max_faces = 1` must evict the superseded dynamic snapshot instead of double-charging.
            {
                let exp_empty = root.join("exp_empty");
                let native_dir = root.join("fonts/native_promote");
                let link_promote = root.join("link_promote");
                std::os::unix::fs::symlink(&exp_empty, &link_promote).unwrap();

                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let limits = crate::FontLimits {
                    max_files: 1,
                    max_faces: 1,
                    ..crate::FontLimits::default()
                };
                let cat = CatalogBuilder::new()
                    .with_limits(limits)
                    .with_source(crate::FontSource::Directory(link_promote.clone()))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg = FontRegistry::new(cat);
                let native_hit = reg
                    .resolve(&FontQuery::new(["NativePromote"]), &NoopCheckpoint)
                    .unwrap()
                    .expect("NativePromote must resolve via Fontconfig");
                assert_eq!(native_hit.face.metadata().family(), Some("NativePromote"));
                assert_eq!(reg.stats().snapshot_files, 1);

                fs::remove_file(&link_promote).unwrap();
                std::os::unix::fs::symlink(&native_dir, &link_promote).unwrap();
                let updated = reg
                    .refresh_path(&root.join("unrelated-promote.ttf"), &NoopCheckpoint)
                    .expect("promoting native snapshot into explicit Directory must not double-charge under max_files=1, max_faces=1");
                assert_eq!(updated.stats().snapshot_files, 0);
                assert_eq!(updated.stats().input_files, 1);
                assert_eq!(updated.stats().admitted_faces, 1);
            }

            // P2-5: `PlatformCatalog::open` honors cooperative cancellation inside
            // `load_with_watch_limits` (not only at the outer entry check).
            {
                let open_checks = AtomicUsize::new(0);
                let cancel_open = CheckpointFn::new(|stage| {
                    if stage == Stage::Admission && open_checks.fetch_add(1, Ordering::SeqCst) >= 2
                    {
                        return Err(crate::control::Abort::Cancelled);
                    }
                    Ok(())
                });
                let err = PlatformCatalog::open(&cancel_open)
                    .err()
                    .expect("PlatformCatalog::open must honor cancellation inside Fontconfig load");
                assert_eq!(err.kind(), crate::ErrorKind::Cancelled);
            }
        },
    );
}

#[test]
fn round10_unreadable_cachedir_does_not_cause_false_refresh() {
    use std::os::unix::fs::PermissionsExt;

    // P2-7: An unreadable `<cachedir>` whose parent lacks search permission (`PermissionDenied`)
    // must NOT poison `catalog.paths` or cause continuous false inventory reloads.
    with_catalog(
        "<cachedir>locked/cache</cachedir>",
        |root| {
            fs::write(
                root.join("fonts/stable.ttf"),
                font("R10StableUnreadableCache", 400, &[('A', 1)]),
            )
            .unwrap();
            let locked_parent = root.join("locked");
            fs::create_dir_all(locked_parent.join("cache")).unwrap();
        },
        |root| {
            struct RestorePerms(PathBuf);
            impl Drop for RestorePerms {
                fn drop(&mut self) {
                    let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
                }
            }

            let locked_parent = root.join("locked");
            let locked_cache = locked_parent.join("cache");
            let _restore = RestorePerms(locked_parent.clone());
            fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o000)).unwrap();

            // Skip only if running as root where `0o000` still permits stat.
            if fs::metadata(&locked_cache).is_ok() {
                return;
            }

            let c0 = Arc::new(Catalog::new().unwrap());
            let c1 = c0.refreshed(false, Some(&NoopCheckpoint)).unwrap();
            assert!(
                Arc::ptr_eq(&c0, &c1),
                "normal operation refresh must not reload due to unreadable cachedir"
            );
            let c2 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                Arc::ptr_eq(&c0, &c2),
                "explicit refresh with unchanged inventory must not false-report change"
            );

            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let registry = FontRegistry::new(
                CatalogBuilder::new()
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            let gen0 = registry.generation();
            assert!(
                !registry.refresh_platform(&NoopCheckpoint).unwrap(),
                "refresh_platform must return Ok(false) when unreadable cachedir is unchanged"
            );
            assert_eq!(registry.generation(), gen0);
        },
    );
}

#[test]
fn round10_fontconfig_cache_race_cancel_and_explicit_cluster_dedup() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    with_catalog(
        "",
        |root| {
            fs::write(
                root.join("fonts/00-other.ttf"),
                font("R10OtherStatic", 400, &[('O', 1)]),
            )
            .unwrap();
            fs::write(
                root.join("fonts/01-race.ttf"),
                font("R10BeforeCacheRace", 400, &[('A', 1)]),
            )
            .unwrap();
            let ext_scan = root.join("ext_scan");
            fs::create_dir_all(&ext_scan).unwrap();
            fs::write(
                ext_scan.join("ext.ttf"),
                font("R10ExtScanFont", 400, &[('E', 1)]),
            )
            .unwrap();
        },
        |root| {
            // P2-3: Deleting a `.cache-*` file inside the checkpoint immediately after
            // `FcInitLoadConfigAndFonts` (during post-load cache-watch scanning, BEFORE
            // `scan_patterns`) must trip the pre-load cache baseline stability check, retry, and
            // surface the updated family instead of pairing old patterns with new watch stamps.
            {
                let c0 = Arc::new(Catalog::new_with_watch_limit(1).unwrap());
                let c0 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();

                let fonts_dir = root.join("fonts");
                let orig_dir_mtime = fonts_dir.metadata().unwrap().modified().unwrap();
                fs::write(
                    fonts_dir.join("01-race.ttf"),
                    font("R10AfterCacheRace", 400, &[('A', 1), ('B', 2)]),
                )
                .unwrap();
                let _ = fs::File::open(&fonts_dir)
                    .and_then(|dir| dir.set_times(FileTimes::new().set_modified(orig_dir_mtime)));
                // First refresh after in-place font rewrite sees stale binary cache.
                let c1 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();

                // Now fire a cache deletion on the post-load cache-watch scan checkpoint
                // (after `pre_cache_snapshot` and `FcInitLoadConfigAndFonts`, before `scan_patterns`).
                let cache_dir = root.join("cache");
                let deleted_in_race = AtomicBool::new(false);
                let checks = AtomicUsize::new(0);
                let race_cp = CheckpointFn::new(|stage| {
                    if stage == Stage::Admission {
                        let n = checks.fetch_add(1, Ordering::SeqCst);
                        // Trigger after initial watch checks + pre-load path/cache scans, right as
                        // post-load `scan_cache_dir_watches` starts on attempt 0.
                        if n == 6 && !deleted_in_race.swap(true, Ordering::SeqCst) {
                            for entry in fs::read_dir(&cache_dir).unwrap().flatten() {
                                if entry
                                    .file_name()
                                    .to_str()
                                    .is_some_and(|name| name.contains(".cache-"))
                                {
                                    let _ = fs::remove_file(entry.path());
                                }
                            }
                        }
                    }
                    Ok(())
                });
                let c2 = c1.refreshed(true, Some(&race_cp)).unwrap();
                assert!(
                    deleted_in_race.load(Ordering::SeqCst),
                    "test must exercise the post-FcInitLoadConfigAndFonts cache deletion window"
                );
                let mut preflight = 0;
                let infos = c2
                    .family_face_infos(
                        "R10AfterCacheRace",
                        &crate::FontLimits::default(),
                        &mut preflight,
                        &NoopCheckpoint,
                    )
                    .unwrap();
                assert_eq!(
                    infos.len(),
                    1,
                    "external cache update between FcInitLoadConfigAndFonts and watch capture must retry and surface the updated family"
                );
            }

            // P2-4: `refresh_platform(control)` when `platform_changed == false` and a warm
            // external scanned file changed on disk must honor cancellation during
            // `invalidate_caches_with_control` without partially mutating registry state.
            #[cfg(feature = "system-scan")]
            {
                let ext_scan = root.join("ext_scan");
                let ext_file = ext_scan.join("ext.ttf");
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let cat = CatalogBuilder::new()
                    .with_system_scanner(crate::SystemScanner::from_roots([&ext_scan]))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg = FontRegistry::new(cat);
                let hit = reg
                    .resolve(&FontQuery::new(["R10ExtScanFont"]), &NoopCheckpoint)
                    .unwrap()
                    .expect("external scanned font should resolve");
                assert_eq!(hit.face.metadata().family(), Some("R10ExtScanFont"));
                let gen_before = reg.generation();
                let admitted_before = reg.stats().admitted_faces;

                // Modify the external scanned file (outside Fontconfig's `<dir>`) so
                // `platform_changed == false` and `has_changed_files == true`.
                fs::write(
                    &ext_file,
                    font("R10ExtScanFont", 400, &[('E', 1), ('F', 2)]),
                )
                .unwrap();

                // First probe how many checkpoints a normal refresh takes up to the reload phase,
                // then abort mid-reload and verify rollback + clean retry.
                let cancel_at = AtomicUsize::new(0);
                let aborted_once = AtomicBool::new(false);
                for limit in 1..=25 {
                    cancel_at.store(0, Ordering::SeqCst);
                    let cp = CheckpointFn::new(|stage| {
                        if stage == Stage::Admission
                            && cancel_at.fetch_add(1, Ordering::SeqCst) >= limit
                        {
                            return Err(crate::control::Abort::Cancelled);
                        }
                        Ok(())
                    });
                    match reg.refresh_platform(&cp) {
                        Err(err) if err.kind() == crate::ErrorKind::Cancelled => {
                            aborted_once.store(true, Ordering::SeqCst);
                            assert_eq!(
                                reg.generation(),
                                gen_before,
                                "cancelled refresh_platform must not bump generation (limit={limit})"
                            );
                            assert_eq!(
                                reg.stats().admitted_faces,
                                admitted_before,
                                "cancelled refresh_platform must not partially evict warm files (limit={limit})"
                            );
                        }
                        Ok(changed) => {
                            assert!(changed);
                            break;
                        }
                        Err(other) => panic!("unexpected error: {other}"),
                    }
                }
                assert!(
                    aborted_once.load(Ordering::SeqCst),
                    "refresh_platform must hit cancellable checkpoints during reload"
                );
            }

            // P2-8: Explicit cluster candidate expansion with many repeated family names and
            // multiple family members must deduplicate, honor cooperative cancellation, and resolve
            // the best matching explicit member.
            {
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let mut builder = CatalogBuilder::new().with_platform(platform);
                for step in 0..20u16 {
                    let weight = 100 + step * 40;
                    builder = builder.with_source(font("R10LargeFam", weight, &[('Q', 1)]));
                }
                let cat = builder.build(&NoopCheckpoint).unwrap();
                let reg = FontRegistry::new(cat);

                let repeated_families: Vec<crate::FamilyName> = (0..150)
                    .map(|_| crate::FamilyName::Named("R10LargeFam".into()))
                    .collect();
                let font_q = FontQuery {
                    families: repeated_families,
                    weight: crate::FontWeight(700),
                    ..FontQuery::default()
                };
                let cluster = crate::ClusterQuery {
                    text: "Q",
                    font: Some(&font_q),
                    ..crate::ClusterQuery::new("Q")
                };
                let resolved = reg
                    .resolve_fallback(&cluster, &NoopCheckpoint)
                    .unwrap()
                    .expect("large repeated explicit cluster query must resolve");
                assert_eq!(resolved.face.metadata().family(), Some("R10LargeFam"));
                assert_eq!(resolved.face.metadata().weight, crate::FontWeight(700));

                // Verify cooperative cancellation triggers inside the explicit expansion loop.
                let fallback_checks = AtomicUsize::new(0);
                let cancel_fallback = CheckpointFn::new(|stage| {
                    if stage == Stage::Fallback
                        && fallback_checks.fetch_add(1, Ordering::SeqCst) >= 2
                    {
                        return Err(crate::control::Abort::Cancelled);
                    }
                    Ok(())
                });
                let err = reg
                    .resolve_fallback(&cluster, &cancel_fallback)
                    .expect_err("explicit cluster expansion must honor cooperative cancellation");
                assert_eq!(err.kind(), crate::ErrorKind::Cancelled);
            }
        },
    );
}

#[test]
fn round11_unreadable_font_file_does_not_cause_false_refresh() {
    use std::os::unix::fs::PermissionsExt;

    // P2-8: A cached Fontconfig pattern referencing a font file in a directory lacking search
    // permission (`PermissionDenied`) must NOT cause continuous false reloads, AND must still
    // detect permission recovery when the directory becomes readable again.
    with_catalog(
        "",
        |root| {
            let locked = root.join("fonts/locked");
            fs::create_dir_all(&locked).unwrap();
            fs::write(
                root.join("fonts/stable.ttf"),
                font("R11StableReadable", 400, &[('A', 1)]),
            )
            .unwrap();
            fs::write(
                locked.join("secret.ttf"),
                font("R11LockedSecret", 400, &[('S', 1)]),
            )
            .unwrap();
        },
        |root| {
            struct RestorePerms(PathBuf);
            impl Drop for RestorePerms {
                fn drop(&mut self) {
                    let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
                }
            }

            // Warm Fontconfig's binary cache while `fonts/locked/secret.ttf` is readable so the
            // cached pattern still references `fonts/locked/secret.ttf` after locking `locked/`.
            let _warm = Catalog::new().unwrap();

            let locked = root.join("fonts/locked");
            let secret = locked.join("secret.ttf");
            let _restore = RestorePerms(locked.clone());
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

            // Skip only if running as root where `0o000` still permits stat.
            if fs::metadata(&secret).is_ok() {
                return;
            }

            let c0 = Arc::new(Catalog::new().unwrap());
            let c1 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                Arc::ptr_eq(&c0, &c1),
                "consistently unreadable font file must not trigger false refresh"
            );

            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let registry = FontRegistry::new(
                CatalogBuilder::new()
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            let gen0 = registry.generation();
            assert!(
                !registry.refresh_platform(&NoopCheckpoint).unwrap(),
                "refresh_platform must return Ok(false) while unreadable font state is stable"
            );
            assert_eq!(registry.generation(), gen0);

            // Restore permissions -> next explicit refresh MUST detect recovery immediately.
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
            let c2 = c1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
            assert!(
                !Arc::ptr_eq(&c1, &c2),
                "restoring permissions on unreadable font file must trigger refresh"
            );
        },
    );
}

#[test]
fn round11_fontconfig_promotion_budget_ps_replace_and_config_race() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    with_catalog(
        "",
        |root| {
            // P2-1 fixture: explicit `00-a.ttf` and `01-b.ttf` share descriptor (`R11PromoFam`
            // 400) with distinct PostScript names (`R11PromoA-PS` vs `R11PromoB-PS`).
            let promo_dir = root.join("fonts/promo");
            fs::create_dir_all(&promo_dir).unwrap();
            let mut a_tbls = crate::test_font::tables("R11PromoFam", 400, &[('A', 1)]);
            for (tag, data) in &mut a_tbls {
                if tag == b"name" {
                    *data = crate::test_font::names(&[
                        (1, "R11PromoFam"),
                        (2, "Regular"),
                        (6, "R11PromoA-PS"),
                    ]);
                }
            }
            fs::write(promo_dir.join("00-a.ttf"), crate::test_font::sfnt(&a_tbls)).unwrap();

            let mut b_tbls = crate::test_font::tables("R11PromoFam", 400, &[('A', 1), ('B', 2)]);
            for (tag, data) in &mut b_tbls {
                if tag == b"name" {
                    *data = crate::test_font::names(&[
                        (1, "R11PromoFam"),
                        (2, "Regular"),
                        (6, "R11PromoB-PS"),
                    ]);
                }
            }
            fs::write(promo_dir.join("01-b.ttf"), crate::test_font::sfnt(&b_tbls)).unwrap();

            // P2-7 fixture: single genuine font with physical PostScript name `R11OrigPS`.
            let mut ps_tbls = crate::test_font::tables("R11PsReplaceFam", 400, &[('P', 1)]);
            for (tag, data) in &mut ps_tbls {
                if tag == b"name" {
                    *data = crate::test_font::names(&[
                        (1, "R11PsReplaceFam"),
                        (2, "Regular"),
                        (6, "R11OrigPS"),
                    ]);
                }
            }
            fs::write(
                root.join("fonts/ps_replace.ttf"),
                crate::test_font::sfnt(&ps_tbls),
            )
            .unwrap();
        },
        |root| {
            // P2-1: Unshadowing an already dynamically-admitted shadowed explicit face (`01-b.ttf`)
            // into `initial_faces` must release its `path_faces` slot before enforcing `max_faces`.
            {
                let promo_dir = root.join("fonts/promo");
                let a_path = promo_dir.join("00-a.ttf");
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let limits = crate::FontLimits {
                    max_faces: 2,
                    ..crate::FontLimits::default()
                };
                let cat = CatalogBuilder::new()
                    .with_limits(limits)
                    .with_source(crate::FontSource::Directory(promo_dir.clone()))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg = FontRegistry::new(cat);
                let hit_b = reg
                    .resolve_post_script_name("R11PromoB-PS", &NoopCheckpoint)
                    .unwrap()
                    .expect("native PostScript lookup should admit shadowed R11PromoB-PS");
                assert_eq!(
                    hit_b.face.metadata().post_script_name.as_deref(),
                    Some("R11PromoB-PS")
                );
                assert_eq!(reg.stats().admitted_faces, 2);

                // Modify `00-a.ttf` to weight 700 so `01-b.ttf` (400) promotes to `initial_faces`.
                fs::write(&a_path, font("R11PromoFam", 700, &[('A', 1)])).unwrap();
                let updated = reg.refresh_path(&a_path, &NoopCheckpoint).expect(
                    "promoting shadowed path_face to initial_faces must not exceed max_faces=2",
                );
                assert_eq!(updated.stats().admitted_faces, 2);
                assert_eq!(updated.stats().snapshot_metadata_bytes, 0);
                assert_eq!(updated.stats().snapshot_cmap_bytes, 0);
            }

            // P2-7: Replacing a genuine font carrying `R11OrigPS` with a different valid font
            // carrying `R11ReplacedPS` at the same path before cold PostScript lookup must return
            // `ErrorKind::SourceChanged` (NOT `Ok(None)` and NOT cache a miss).
            {
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let reg = FontRegistry::new(
                    CatalogBuilder::new()
                        .with_platform(platform)
                        .build(&NoopCheckpoint)
                        .unwrap(),
                );
                let mut replaced_tbls =
                    crate::test_font::tables("R11PsReplaceFam", 400, &[('P', 1), ('Q', 2)]);
                for (tag, data) in &mut replaced_tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[
                            (1, "R11PsReplaceFam"),
                            (2, "Regular"),
                            (6, "R11ReplacedPS"),
                        ]);
                    }
                }
                fs::write(
                    root.join("fonts/ps_replace.ttf"),
                    crate::test_font::sfnt(&replaced_tbls),
                )
                .unwrap();

                let err = reg
                    .resolve_post_script_name("R11OrigPS", &NoopCheckpoint)
                    .expect_err("replaced physical PostScript file must return SourceChanged");
                assert_eq!(err.kind(), crate::ErrorKind::SourceChanged);
                assert_eq!(
                    reg.stats().cached_misses,
                    0,
                    "SourceChanged must not cache a negative miss"
                );
            }

            // P2-6: Mutating `fonts.conf` (preserving its mtime!) right between
            // `FcInitLoadConfigAndFonts` and post-load `Watch::new` must be caught by
            // `pre_path_watches`, triggering retry and exposing the new config rule immediately.
            {
                let c0 = Arc::new(Catalog::new_with_watch_limit(1).unwrap());
                let conf_path = root.join("fonts.conf");
                let orig_conf = fs::read_to_string(&conf_path).unwrap();
                let orig_mtime = conf_path.metadata().unwrap().modified().unwrap();
                let alias_rule = r#"<alias><family>R11RaceAlias</family><prefer><family>R11PsReplaceFam</family></prefer></alias>"#;
                let updated_conf =
                    orig_conf.replace("</fontconfig>", &format!("{alias_rule}\n</fontconfig>"));

                let checks = AtomicUsize::new(0);
                let mutated = AtomicBool::new(false);
                let race_cp = CheckpointFn::new(|stage| {
                    if stage == Stage::Admission {
                        let n = checks.fetch_add(1, Ordering::SeqCst);
                        // Trigger right after `FcInitLoadConfigAndFonts` during post-load watch
                        // capture (before `Watch::new(&conf_path)` runs on attempt 0).
                        if n == 6 && !mutated.swap(true, Ordering::SeqCst) {
                            fs::write(&conf_path, &updated_conf).unwrap();
                            let _ = fs::File::open(&conf_path).and_then(|f| {
                                f.set_times(FileTimes::new().set_modified(orig_mtime))
                            });
                        }
                    }
                    Ok(())
                });
                let c1 = c0.refreshed(true, Some(&race_cp)).unwrap();
                assert!(mutated.load(Ordering::SeqCst));
                assert!(
                    !Arc::ptr_eq(&c0, &c1),
                    "config rule change between FcInitLoadConfigAndFonts and watch capture must reload"
                );
                // Verify `c1` (after retry on attempt 1) actually loaded the new `R11RaceAlias` rule!
                let (alias_path, alias_face) = c1
                    .candidates(
                        query(&["R11RaceAlias"], None),
                        &NoopCheckpoint,
                        Some(&[]),
                        file_descriptor,
                    )
                    .unwrap()
                    .expect("retried catalog must resolve newly added R11RaceAlias rule");
                assert_eq!(alias_path, root.join("fonts/ps_replace.ttf"));
                assert_eq!(alias_face.family, "R11PsReplaceFam");
            }
        },
    );
}

#[test]
fn round12_first_open_config_race_tail_watch_ps_replace_and_truncated_ps_file() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    with_catalog(
        "",
        |root| {
            // Create two fonts so `watch_limit = 1` puts `01-tail.ttf` beyond the fast-refresh
            // watch cap, plus a third font for truncation / non-SFNT header replacement tests.
            for (filename, fam, ps) in [
                ("00-head.ttf", "R12HeadFam", "R12HeadPS"),
                ("01-tail.ttf", "R12TailFam", "R12TailOrigPS"),
                ("02-trunc.ttf", "R12TruncFam", "R12TruncOrigPS"),
            ] {
                let mut tbls = crate::test_font::tables(fam, 400, &[('A', 1)]);
                for (tag, data) in &mut tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[(1, fam), (2, "Regular"), (6, ps)]);
                    }
                }
                fs::write(root.join("fonts").join(filename), sfnt(&tbls)).unwrap();
            }
        },
        |root| {
            // P2-5: Mutating `fonts.conf` (preserving its mtime!) during INITIAL `Catalog` open
            // right between `FcInitLoadConfigAndFonts` and post-load `Watch::new` must be caught
            // by initial pre-watches and retry cleanly so the new alias rule is immediately visible.
            {
                let conf_path = root.join("fonts.conf");
                let orig_conf = fs::read_to_string(&conf_path).unwrap();
                let orig_mtime = conf_path.metadata().unwrap().modified().unwrap();
                let alias_rule = r#"<alias><family>R12FirstOpenAlias</family><prefer><family>R12HeadFam</family></prefer></alias>"#;
                let updated_conf =
                    orig_conf.replace("</fontconfig>", &format!("{alias_rule}\n</fontconfig>"));

                let checks = AtomicUsize::new(0);
                let mutated = AtomicBool::new(false);
                let race_cp = CheckpointFn::new(|stage| {
                    if stage == Stage::Admission {
                        let n = checks.fetch_add(1, Ordering::SeqCst);
                        // n == 0 is the start of attempt 0 (before `FcInitLoadConfigAndFonts`);
                        // n == 1 is the first `watched_paths` loop check right AFTER
                        // `FcInitLoadConfigAndFonts` and BEFORE `Watch::new(&conf_path)`.
                        if n == 1 && !mutated.swap(true, Ordering::SeqCst) {
                            fs::write(&conf_path, &updated_conf).unwrap();
                            let _ = fs::File::open(&conf_path).and_then(|f| {
                                f.set_times(FileTimes::new().set_modified(orig_mtime))
                            });
                        }
                    }
                    Ok(())
                });
                let c0 = Catalog::new_with_control(Some(&race_cp)).unwrap();
                assert!(mutated.load(Ordering::SeqCst));
                let (alias_path, alias_face) = c0
                    .candidates(
                        query(&["R12FirstOpenAlias"], None),
                        &NoopCheckpoint,
                        Some(&[]),
                        file_descriptor,
                    )
                    .unwrap()
                    .expect("initial open config race must retry and load R12FirstOpenAlias");
                assert_eq!(alias_path, root.join("fonts/00-head.ttf"));
                assert_eq!(alias_face.family, "R12HeadFam");
            }

            // P2-6: Even when `watch_limit = 1` truncates fast-refresh watches, a tail font
            // (`01-tail.ttf`) replaced with a valid font carrying a different physical ID 6 must
            // STILL return `ErrorKind::SourceChanged` (and NOT cache a negative miss).
            {
                let fc_cat = Arc::new(Catalog::new_with_watch_limit(1).unwrap());
                assert!(fc_cat.font_file_watches_truncated);
                let platform = PlatformCatalog::from_fontconfig_for_test(fc_cat);
                let reg = FontRegistry::new(
                    CatalogBuilder::new()
                        .with_platform(platform)
                        .build(&NoopCheckpoint)
                        .unwrap(),
                );
                let mut repl_tbls =
                    crate::test_font::tables("R12TailFam", 400, &[('A', 1), ('T', 2)]);
                for (tag, data) in &mut repl_tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[
                            (1, "R12TailFam"),
                            (2, "Regular"),
                            (6, "R12TailReplacedPS"),
                        ]);
                    }
                }
                fs::write(root.join("fonts/01-tail.ttf"), sfnt(&repl_tbls)).unwrap();

                let err = reg
                    .resolve_post_script_name("R12TailOrigPS", &NoopCheckpoint)
                    .expect_err("tail font beyond watch_limit must still return SourceChanged");
                assert_eq!(err.kind(), crate::ErrorKind::SourceChanged);
                assert_eq!(reg.stats().cached_misses, 0);
            }

            // P2-7: Truncating a Fontconfig PostScript font to <12 bytes OR replacing it with
            // non-SFNT bytes before cold lookup must return `ErrorKind::SourceChanged` instead of
            // returning `Ok(None)` and caching a negative miss.
            for corrupt_bytes in [
                b"short".as_slice(),
                b"NOT_AN_SFNT_HEADER_0123456789".as_slice(),
            ] {
                // Restore valid `02-trunc.ttf` before opening a fresh PlatformCatalog.
                let mut orig_tbls = crate::test_font::tables("R12TruncFam", 400, &[('A', 1)]);
                for (tag, data) in &mut orig_tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[
                            (1, "R12TruncFam"),
                            (2, "Regular"),
                            (6, "R12TruncOrigPS"),
                        ]);
                    }
                }
                let trunc_path = root.join("fonts/02-trunc.ttf");
                fs::write(&trunc_path, sfnt(&orig_tbls)).unwrap();

                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let reg = FontRegistry::new(
                    CatalogBuilder::new()
                        .with_platform(platform)
                        .build(&NoopCheckpoint)
                        .unwrap(),
                );
                fs::write(&trunc_path, corrupt_bytes).unwrap();

                let err = reg
                    .resolve_post_script_name("R12TruncOrigPS", &NoopCheckpoint)
                    .expect_err("truncated or non-SFNT replacement must return SourceChanged");
                assert_eq!(err.kind(), crate::ErrorKind::SourceChanged);
                assert_eq!(
                    reg.stats().cached_misses,
                    0,
                    "SourceChanged on truncated/non-SFNT font must not cache a negative miss"
                );
            }
        },
    );
}

#[test]
fn round13_hot_ps_stamp_midprobe_overwrite_and_local_ps_retention() {
    use std::sync::atomic::{AtomicBool, Ordering};

    with_catalog(
        "",
        |root| {
            // Fixture for P2-4 (hot PS stamp check) and P2-5 (mid-probe non-SFNT overwrite).
            for (filename, fam, ps) in [
                ("hot_ps.ttf", "R13HotPsFam", "R13HotPsName"),
                ("midprobe.ttf", "R13MidProbeFam", "R13MidProbePS"),
            ] {
                let mut tbls = crate::test_font::tables(fam, 400, &[('A', 1)]);
                for (tag, data) in &mut tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[(1, fam), (2, "Regular"), (6, ps)]);
                    }
                }
                fs::write(root.join("fonts").join(filename), sfnt(&tbls)).unwrap();
            }
        },
        |root| {
            // P2-4: Replace `hot_ps.ttf` in-place with V2 keeping the SAME family & PostScript
            // name (different glyph/length), admit V2 via a family query first, then query by
            // PostScript name (carrying V1's discovery stamp). The warm path MUST return
            // `ErrorKind::SourceChanged` consistently with cold PostScript admission.
            {
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let reg = FontRegistry::new(
                    CatalogBuilder::new()
                        .with_platform(platform)
                        .build(&NoopCheckpoint)
                        .unwrap(),
                );
                let mut v2_tbls =
                    crate::test_font::tables("R13HotPsFam", 400, &[('A', 1), ('B', 2)]);
                for (tag, data) in &mut v2_tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[
                            (1, "R13HotPsFam"),
                            (2, "Regular"),
                            (6, "R13HotPsName"),
                        ]);
                    }
                }
                fs::write(root.join("fonts/hot_ps.ttf"), sfnt(&v2_tbls)).unwrap();

                // Warm the file snapshot via family query (admits V2).
                let fam_hit = reg
                    .resolve(&FontQuery::new(["R13HotPsFam"]), &NoopCheckpoint)
                    .unwrap()
                    .expect("family query should admit V2");
                assert_eq!(fam_hit.face.metadata().family(), Some("R13HotPsFam"));

                // Now PostScript query carrying V1 discovery stamp must reject V2 with SourceChanged!
                let err = reg
                    .resolve_post_script_name("R13HotPsName", &NoopCheckpoint)
                    .expect_err(
                        "hot PS path must check expected_file_stamp even when ID 6 matches",
                    );
                assert_eq!(err.kind(), crate::ErrorKind::SourceChanged);
                assert_eq!(reg.stats().cached_misses, 0);
            }

            // P2-5: Overwriting `midprobe.ttf` in-place with same-length non-SFNT bytes right on
            // the `Stage::Load` checkpoint inside `probe` (after the entry stamp check) must
            // return `ErrorKind::SourceChanged` and NOT cache a persistent negative miss.
            {
                let mid_path = root.join("fonts/midprobe.ttf");
                let orig_len = fs::metadata(&mid_path).unwrap().len() as usize;
                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let reg = FontRegistry::new(
                    CatalogBuilder::new()
                        .with_platform(platform)
                        .build(&NoopCheckpoint)
                        .unwrap(),
                );
                let overwritten = AtomicBool::new(false);
                let race_cp = CheckpointFn::new(|stage| {
                    if stage == Stage::Load && !overwritten.swap(true, Ordering::SeqCst) {
                        // Overwrite in-place with identical length non-SFNT signature right before
                        // reading the 12-byte SFNT header.
                        let mut junk = vec![b'X'; orig_len];
                        junk[..4].copy_from_slice(b"NOPE");
                        fs::write(&mid_path, &junk).unwrap();
                    }
                    Ok(())
                });
                let err = reg
                    .resolve_post_script_name("R13MidProbePS", &race_cp)
                    .expect_err("mid-probe non-SFNT overwrite must return SourceChanged");
                assert!(overwritten.load(Ordering::SeqCst));
                assert_eq!(err.kind(), crate::ErrorKind::SourceChanged);
                assert_eq!(
                    reg.stats().cached_misses,
                    0,
                    "mid-probe SourceChanged must not cache a negative miss"
                );
            }

            // P2-6: With Fontconfig attached, pinning an explicit Memory font by exact PostScript
            // name and calling `refresh_path` on an unrelated file must retain the pinned selection!
            {
                let mut mem_tbls = crate::test_font::tables("R13MemLocal", 400, &[('M', 1)]);
                for (tag, data) in &mut mem_tbls {
                    if tag == b"name" {
                        *data = crate::test_font::names(&[
                            (1, "R13MemLocal"),
                            (2, "Regular"),
                            (6, "R13MemLocal-PS"),
                        ]);
                    }
                }
                let other_file = root.join("other_explicit.ttf");
                fs::write(&other_file, font("R13OtherExp", 400, &[('O', 1)])).unwrap();

                let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
                let cat = CatalogBuilder::new()
                    .with_source(FontSource::Bytes(sfnt(&mem_tbls)))
                    .with_source(FontSource::File(other_file.clone()))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap();
                let reg = FontRegistry::new(cat);
                let hit = reg
                    .resolve_post_script_name("R13MemLocal-PS", &NoopCheckpoint)
                    .unwrap()
                    .expect("explicit Memory PostScript face should resolve");
                assert_eq!(hit.source, MatchSource::Explicit);
                assert_eq!(reg.stats().pinned_selections, 1);

                let refreshed = reg.refresh_path(&other_file, &NoopCheckpoint).unwrap();
                assert_eq!(
                    refreshed.stats().pinned_selections,
                    1,
                    "unaffected local PostScript selection must survive refresh_path even with Fontconfig attached"
                );
            }
        },
    );
}

#[test]
fn round14_cachedir_unrelated_temp_file_and_local_ps_invalidation() {
    with_catalog(
        "",
        |root| {
            fs::write(
                root.join("fonts/stable.ttf"),
                font("R14FcStable", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |root| {
            // P2-5: Creating and deleting an unrelated non-`.cache-*` temp file inside `<cachedir>`
            // must NOT trigger a false `refresh_platform` change, bump generation, or evict warm
            // selections / cached misses.
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let mut mem_tbls = crate::test_font::tables("R14FcMemPs", 400, &[('M', 1)]);
            for (tag, data) in &mut mem_tbls {
                if tag == b"name" {
                    *data = crate::test_font::names(&[
                        (1, "R14FcMemPs"),
                        (2, "Regular"),
                        (6, "R14FcMemPs-Exact"),
                    ]);
                }
            }
            let reg = FontRegistry::new(
                CatalogBuilder::new()
                    .with_source(FontSource::Bytes(sfnt(&mem_tbls)))
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            // Warm cache-file watches via an initial refresh_platform.
            let _ = reg.refresh_platform(&NoopCheckpoint).unwrap();
            let hit = reg
                .resolve(&FontQuery::new(["R14FcStable"]), &NoopCheckpoint)
                .unwrap()
                .expect("stable font should resolve");
            assert_eq!(hit.face.metadata().family(), Some("R14FcStable"));
            let ps_hit = reg
                .resolve_post_script_name("R14FcMemPs-Exact", &NoopCheckpoint)
                .unwrap()
                .expect("memory PS font should resolve");
            assert_eq!(ps_hit.source, MatchSource::Explicit);
            assert!(
                reg.resolve(&FontQuery::new(["R14NeverInstalled"]), &NoopCheckpoint)
                    .unwrap()
                    .is_none()
            );

            let gen_before = reg.generation();
            let pinned_before = reg.stats().pinned_selections;
            let misses_before = reg.stats().cached_misses;

            // Create and then remove an unrelated temp file inside `<cachedir>`.
            let cache_dir = root.join("cache");
            fs::create_dir_all(&cache_dir).unwrap();
            let tmp_file = cache_dir.join("unrelated.tmp");
            fs::write(&tmp_file, b"temp").unwrap();
            assert!(
                !reg.refresh_platform(&NoopCheckpoint).unwrap(),
                "unrelated temp file created in cachedir must not report a platform change"
            );
            assert_eq!(reg.generation(), gen_before);
            assert_eq!(reg.stats().pinned_selections, pinned_before);
            assert_eq!(reg.stats().cached_misses, misses_before);

            fs::remove_file(&tmp_file).unwrap();
            assert!(
                !reg.refresh_platform(&NoopCheckpoint).unwrap(),
                "unrelated temp file removed from cachedir must not report a platform change"
            );
            assert_eq!(reg.generation(), gen_before);
            assert_eq!(reg.stats().pinned_selections, pinned_before);
            assert_eq!(reg.stats().cached_misses, misses_before);

            // P2-4: `invalidate_path` on an unrelated file with Fontconfig attached must still
            // retain the unaffected local Memory PostScript selection (while evicting platform/primary).
            let _ = reg
                .invalidate_path(&root.join("unrelated_file.ttf"))
                .unwrap();
            assert_eq!(
                reg.stats().pinned_selections,
                1,
                "only the unaffected local exact PostScript selection should survive invalidate_path"
            );
        },
    );
}

#[test]
fn round15_cachedir_for_operation_baseline_and_complete_downgrade() {
    with_catalog(
        "",
        |root| {
            fs::write(
                root.join("fonts/stable.ttf"),
                font("R15FcStable", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |root| {
            // P2-4a & R16 P2-3: Establish complete cache-file watches via `refreshed(true)`.
            // First test unrelated temp-file churn in `<cachedir>`: consecutive `refreshed(false)`
            // calls (`for_operation()`) must only trigger ONE Fontconfig reload to verify
            // `same_inventory`, after which subsequent `refreshed(false)` calls hit the O(1) stat
            // fast path without reloading. Then add a new `.cache-*` file and confirm the next
            // explicit `refreshed(true)` still detects it even after `refreshed(false)` ran.
            {
                let c0 = Arc::new(Catalog::new().unwrap());
                let c1 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();
                assert!(c1.cache_watches_complete_for_test());

                let cache_dir = root.join("cache");
                fs::create_dir_all(&cache_dir).unwrap();
                let scratch = cache_dir.join("r16-unrelated.tmp");
                fs::write(&scratch, b"temp").unwrap();

                super::config::reset_test_fc_load_count();
                let c_op1 = c1.refreshed(false, Some(&NoopCheckpoint)).unwrap();
                assert!(Arc::ptr_eq(&c1, &c_op1));
                let loads_after_first = super::config::test_fc_load_count();
                assert!(
                    loads_after_first >= 1,
                    "first refreshed(false) after <cachedir> mtime change must verify inventory"
                );
                let c_op2 = c1.refreshed(false, Some(&NoopCheckpoint)).unwrap();
                let c_op3 = c1.refreshed(false, Some(&NoopCheckpoint)).unwrap();
                assert!(Arc::ptr_eq(&c1, &c_op2));
                assert!(Arc::ptr_eq(&c1, &c_op3));
                assert_eq!(
                    super::config::test_fc_load_count(),
                    loads_after_first,
                    "subsequent refreshed(false) operations must not repeatedly reload Fontconfig after unrelated <cachedir> churn"
                );
                let _ = fs::remove_file(&scratch);

                let extra_cache = cache_dir.join("r15-extra.cache-9");
                fs::write(&extra_cache, b"dummy-cache").unwrap();

                // Normal query path (`check_font_files = false`): inventory unchanged -> reuses c1,
                // MUST preserve `pending_cache_rescan` so the next explicit `refreshed(true)`
                // still scans `<cachedir>` and detects the new `.cache-*` file!
                let c_op = c1.refreshed(false, Some(&NoopCheckpoint)).unwrap();
                assert!(Arc::ptr_eq(&c1, &c_op));

                // Next explicit refresh (`check_font_files = true`) MUST detect the new `.cache-*` file!
                let c2 = c1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
                assert!(
                    !Arc::ptr_eq(&c1, &c2),
                    "refreshed(false) must not mask a newly added .cache-* file from the next explicit refreshed(true)"
                );
                let _ = fs::remove_file(&extra_cache);
            }

            // P2-4b: When a complete cache watch set (`complete == true`) later grows past
            // `cache_scan_entry_limit`, explicit `refreshed(true)` must downgrade `complete` from
            // `true -> false` even when `same_inventory` reuses `self`.
            {
                let c0 = Arc::new(Catalog::new_with_watch_limits(4096, 16, 16).unwrap());
                let c1 = c0.refreshed(true, Some(&NoopCheckpoint)).unwrap();
                assert!(c1.cache_watches_complete_for_test());

                let cache_dir = root.join("cache");
                fs::create_dir_all(&cache_dir).unwrap();
                for i in 0..20 {
                    fs::write(cache_dir.join(format!("pad_{i}.tmp")), b"pad").unwrap();
                }
                let c2 = c1.refreshed(true, Some(&NoopCheckpoint)).unwrap();
                assert!(
                    !c2.cache_watches_complete_for_test(),
                    "overflowing cache_scan_entry_limit must downgrade cache_watches.complete to false"
                );
            }
        },
    );
}

#[test]
fn named_miss_cache_skips_repeat_fc_config_substitute_and_preserves_explicit_ranking() {
    use crate::catalog::CatalogBuilder;
    use crate::face::{FaceMetadata, FaceProvenance, FontData, ResolvedFace, digest};

    let explicit_face = |family: &str| {
        let bytes = font(family, 400, &[('A', 1)]);
        let parsed = crate::sfnt::ParsedFace::parse(&bytes, 0).unwrap();
        let metadata =
            FaceMetadata::parse(&parsed, 0, usize::MAX, &NoopCheckpoint, Stage::Admission)
                .unwrap()
                .unwrap();
        let d = digest(&bytes, &NoopCheckpoint, Stage::Admission).unwrap();
        ResolvedFace::new(
            FontData::new(bytes, d),
            0,
            Arc::new(metadata),
            FaceProvenance::Memory,
        )
    };

    // Configure an `<alias>` that maps `PingFang SC` strongly ahead of `Songti SC` -> `ExplicitSecond`,
    // while neither system font is installed.
    with_catalog(
        r#"<alias>
             <family>PingFang SC</family>
             <prefer><family>ExplicitTarget</family></prefer>
           </alias>"#,
        |root| {
            fs::write(
                root.join("fonts/unrelated.ttf"),
                font("UnrelatedLinuxFont", 400, &[('A', 1)]),
            )
            .unwrap();
        },
        |_| {
            let catalog = Catalog::new().unwrap();
            let req = FontQuery::new(["PingFang SC", "Songti SC"]);

            // First miss runs `FcConfigSubstitute` once and populates `named_misses`.
            let mut visited = 0usize;
            let res = catalog
                .select(
                    &req,
                    ExplicitFaces::new(&[], None),
                    None,
                    &NoopCheckpoint,
                    &mut |_, _| {
                        visited += 1;
                        Ok(None)
                    },
                )
                .unwrap();
            assert!(res.is_none());
            assert_eq!(visited, 0);
            assert_eq!(catalog.substitute_call_count(), 1);

            // Second identical miss skips `FcConfigSubstitute` completely.
            let res2 = catalog
                .select(
                    &req,
                    ExplicitFaces::new(&[], None),
                    None,
                    &NoopCheckpoint,
                    &mut |_, _| {
                        visited += 1;
                        Ok(None)
                    },
                )
                .unwrap();
            assert!(res2.is_none());
            assert_eq!(catalog.substitute_call_count(), 1);

            // Same missing family stack with caller-provided explicit faces still honors
            // the cached Fontconfig `<alias>` strong ranking without re-running `FcConfigSubstitute`.
            let songti = explicit_face("Songti SC");
            let pingfang = explicit_face("PingFang SC");
            let explicit = [songti.clone(), pingfang.clone()];
            let mut order = Vec::new();
            let _ = catalog
                .select(
                    &req,
                    ExplicitFaces::new(&explicit, None),
                    None,
                    &NoopCheckpoint,
                    &mut |selection, implicit| {
                        assert!(!implicit);
                        if let FontCandidate::Loaded(face) = selection.candidate {
                            order.push(face.metadata().family().unwrap().to_owned());
                        }
                        Ok(None)
                    },
                )
                .unwrap();
            assert_eq!(order, ["PingFang SC", "Songti SC"]);
            assert_eq!(
                catalog.substitute_call_count(),
                1,
                "explicit caller ranking must reuse cached FcConfigSubstitute preferred list"
            );

            // Different language must NOT collide with the language-free cache entry.
            let mut zh_req = FontQuery::new(["PingFang SC", "Songti SC"]);
            zh_req.language = Some("zh-Hans".to_owned());
            let _ = catalog
                .select(
                    &zh_req,
                    ExplicitFaces::new(&[], None),
                    None,
                    &NoopCheckpoint,
                    &mut |_, _| Ok(None),
                )
                .unwrap();
            assert_eq!(catalog.substitute_call_count(), 2);

            // Sanity-check full registry integration AND cross-registry re-entrant queries on
            // `NamedMissCache` hits (both empty explicit faces and non-empty explicit faces) to
            // guarantee `named_misses`'s mutex is released before any host callback runs.
            let shared_fc = Arc::new(catalog);
            let platform = PlatformCatalog::from_fontconfig_for_test(Arc::clone(&shared_fc));
            let reg_empty = FontRegistry::new(
                CatalogBuilder::new()
                    .with_platform(platform.clone())
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            let reg_with_explicit = FontRegistry::new(
                CatalogBuilder::new()
                    .with_source(font("Songti SC", 400, &[('A', 1)]))
                    .with_platform(platform.clone())
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            let reg_peer_empty = FontRegistry::new(
                CatalogBuilder::new()
                    .with_platform(platform.clone())
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            let reg_peer_explicit = FontRegistry::new(
                CatalogBuilder::new()
                    .with_platform(platform)
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );

            // Re-entrant query from Checkpoint STRICTLY inside empty-explicit NamedMissCache hit:
            let hits_before_empty = shared_fc.named_miss_hit_count();
            let triggered_empty = std::cell::Cell::new(false);
            let cp_empty = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && shared_fc.named_miss_hit_count() > hits_before_empty
                    && !triggered_empty.replace(true)
                {
                    assert!(
                        shared_fc.named_misses.try_lock().is_ok(),
                        "named_misses mutex must be released before warm-hit checkpoint"
                    );
                    assert!(
                        reg_peer_empty
                            .resolve(
                                &FontQuery::new(["PingFang SC", "Songti SC"]),
                                &NoopCheckpoint
                            )
                            .unwrap()
                            .is_none()
                    );
                }
                Ok(())
            });
            assert!(reg_empty.resolve(&req, &cp_empty).unwrap().is_none());
            assert!(triggered_empty.get());

            // Re-entrant query from Checkpoint STRICTLY inside non-empty-explicit NamedMissCache hit:
            let hits_before_explicit = shared_fc.named_miss_hit_count();
            let triggered_explicit = std::cell::Cell::new(false);
            let cp_explicit = CheckpointFn::new(|stage| {
                if stage == Stage::Query
                    && shared_fc.named_miss_hit_count() > hits_before_explicit
                    && !triggered_explicit.replace(true)
                {
                    assert!(
                        shared_fc.named_misses.try_lock().is_ok(),
                        "named_misses mutex must be released before explicit warm-hit callbacks"
                    );
                    assert!(
                        reg_peer_explicit
                            .resolve(
                                &FontQuery::new(["PingFang SC", "Songti SC"]),
                                &NoopCheckpoint
                            )
                            .unwrap()
                            .is_none()
                    );
                }
                Ok(())
            });
            let resolved = reg_with_explicit
                .resolve(&req, &cp_explicit)
                .unwrap()
                .expect("explicit Songti SC must resolve through cached NamedMissCache path");
            assert_eq!(resolved.face.metadata().family(), Some("Songti SC"));
            assert!(triggered_explicit.get());
        },
    );
}

#[test]
fn locate_family_faces_populates_variation_axes_monospaced_and_classification() {
    with_catalog(
        "",
        |root| {
            // Install a monospaced variable font (post.isFixedPitch = 1, fvar wght axis).
            let mut tables = crate::test_font::tables("MonoVar", 400, &[('A', 1), ('B', 1)]);
            for (tag, data) in &mut tables {
                if tag == b"post" && data.len() >= 16 {
                    data[12..16].copy_from_slice(&1u32.to_be_bytes());
                }
            }
            // Minimal valid fvar + gvar tables with one `wght` axis (100..900, default 400)
            // so FreeType/Fontconfig marks the face with `FC_VARIABLE = true`.
            let mut fvar = Vec::new();
            fvar.extend_from_slice(&1u16.to_be_bytes()); // majorVersion
            fvar.extend_from_slice(&0u16.to_be_bytes()); // minorVersion
            fvar.extend_from_slice(&16u16.to_be_bytes()); // axesArrayOffset
            fvar.extend_from_slice(&2u16.to_be_bytes()); // reserved
            fvar.extend_from_slice(&1u16.to_be_bytes()); // axisCount
            fvar.extend_from_slice(&20u16.to_be_bytes()); // axisSize
            fvar.extend_from_slice(&0u16.to_be_bytes()); // instanceCount
            fvar.extend_from_slice(&8u16.to_be_bytes()); // instanceSize = 4 + axisCount * 4
            fvar.extend_from_slice(b"wght");
            fvar.extend_from_slice(&(100i32 << 16).to_be_bytes());
            fvar.extend_from_slice(&(400i32 << 16).to_be_bytes());
            fvar.extend_from_slice(&(900i32 << 16).to_be_bytes());
            fvar.extend_from_slice(&0u16.to_be_bytes()); // flags
            fvar.extend_from_slice(&256u16.to_be_bytes()); // axisNameID
            tables.push((*b"fvar", fvar));
            let mut gvar = Vec::new();
            gvar.extend_from_slice(&1u16.to_be_bytes()); // majorVersion
            gvar.extend_from_slice(&0u16.to_be_bytes()); // minorVersion
            gvar.extend_from_slice(&1u16.to_be_bytes()); // axisCount
            gvar.extend_from_slice(&0u16.to_be_bytes()); // sharedTupleCount
            gvar.extend_from_slice(&26u32.to_be_bytes()); // sharedTuplesOffset
            gvar.extend_from_slice(&2u16.to_be_bytes()); // glyphCount (notdef + glyph 1)
            gvar.extend_from_slice(&0u16.to_be_bytes()); // flags (16-bit offsets)
            gvar.extend_from_slice(&26u32.to_be_bytes()); // glyphVariationDataArrayOffset
            gvar.extend_from_slice(&[0u8; 6]); // 3 x u16 offsets (all 0)
            tables.push((*b"gvar", gvar));
            fs::write(root.join("fonts").join("MonoVar.ttf"), sfnt(&tables)).unwrap();
        },
        |_| {
            let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
            let registry = FontRegistry::new(
                CatalogBuilder::new()
                    .with_platform(platform.clone())
                    .build(&NoopCheckpoint)
                    .unwrap(),
            );
            let located = registry
                .locate_family_faces("MonoVar", &NoopCheckpoint)
                .unwrap();
            assert!(!located.is_empty());
            let meta = located[0].metadata();
            assert!(
                meta.variation_axes.iter().any(|axis| axis.tag == *b"wght"),
                "Linux locate_family_faces must populate variation_axes"
            );
            assert!(
                meta.monospaced,
                "Linux locate_family_faces must populate monospaced from FC_SPACING"
            );
            assert_eq!(
                meta.classification,
                crate::FontClassification::Monospace,
                "Linux locate_family_faces must populate Monospace classification"
            );
            assert_eq!(registry.resident_font_bytes(), 0);

            // Availability query wraps Linux faces as Local and trim_caches keeps platform usable.
            let avail = registry
                .platform_family_faces_with_availability("MonoVar", &NoopCheckpoint)
                .unwrap();
            assert!(!avail.is_empty());
            assert!(
                avail
                    .iter()
                    .all(|face| face.availability == crate::FaceAvailability::Local)
            );
            platform.trim_caches(false);
            platform.trim_caches(true);
            assert!(
                !registry
                    .locate_family_faces("MonoVar", &NoopCheckpoint)
                    .unwrap()
                    .is_empty()
            );
        },
    );
}
