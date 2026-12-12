use std::ffi::{CString, OsStr};
use std::fs::{self, FileTimes};
use std::io;
use std::os::unix::{ffi::OsStrExt, fs::symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ttf_parser::{RawFace, Tag};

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
    Catalog, FC_FAMILY, FC_FILE, FC_FONT_VARIATIONS, FC_INDEX, FC_POSTSCRIPT_NAME, InstanceBases,
    Pattern, Query, VariationPass, defer_missing_source,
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

#[cfg(target_os = "linux")]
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
            assert!(Arc::ptr_eq(&pinned, &pinned.refreshed().unwrap()));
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
            let current = pinned.refreshed().unwrap();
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

            let _lock = catalog.api.lock();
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
                .file_face(instance.as_ref(), &mut InstanceBases::new())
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
                let mut os2 = face.table(Tag::from_bytes(b"OS/2")).unwrap()[..78].to_vec();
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
        .table_records
        .into_iter()
        .filter(|record| record.tag.to_bytes() != tag)
        .map(|record| {
            (
                record.tag.to_bytes(),
                raw.table(record.tag).unwrap().to_vec(),
            )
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
