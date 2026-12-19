use super::{font_with_uvs, variable_font};
use crate::{
    Catalog, CheckpointFn, Error, FontQuery, FontRegistry, FontSnapshot, LocatedFace, MatchSource,
    MaterializeOptions as Options, NoopCheckpoint as Control, ResidentEvictionPolicy, Stage,
    TableSnapshotFilter as Filter,
    sfnt::{ParsedFace, RawFace},
    test_font::{collection, font, sfnt, tables},
};
use std::sync::Arc;

fn registry(bytes: Vec<u8>) -> FontRegistry {
    FontRegistry::new(
        Catalog::builder()
            .with_source(bytes)
            .build(&Control)
            .unwrap(),
    )
}

fn locate(registry: &FontRegistry) -> LocatedFace {
    registry
        .locate(&FontQuery::new(["Tide"]), &Control)
        .unwrap()
        .unwrap()
}

fn validate(snapshot: &FontSnapshot) -> RawFace<'_> {
    assert_eq!(snapshot.face_index(), 0);
    assert!(read_fonts::FontRef::from_index(snapshot.as_ref(), 0).is_ok());
    assert!(ParsedFace::parse(snapshot.as_ref(), 0).is_ok());
    assert_eq!(
        snapshot.content_digest(),
        crate::face::digest(snapshot.as_ref(), &Control, Stage::Query).unwrap()
    );
    RawFace::parse(snapshot.as_ref(), 0).unwrap()
}

#[test]
fn lazy_handles_are_thread_safe_and_preserve_selected_collection_member() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<LocatedFace>();
    assert_send_sync::<FontSnapshot>();
    let registry = registry(collection(&[
        font("Tide", 700, &[('B', 1)]),
        font("Tide", 400, &[('A', 1)]),
    ]));
    let before = registry.stats();
    let face = locate(&registry);
    assert_eq!(face.face_index(), 1);
    assert_eq!(
        face.face_key(),
        Some(registry.catalog().initial_faces()[1].face_key())
    );
    assert_eq!(face.source(), MatchSource::Explicit);
    assert!(!face.family_fallback_used());
    assert_eq!(face.variation_match(), None);
    assert_eq!(
        registry
            .locate_family_faces("tide", &Control)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        registry
            .locate_post_script_name("Tide-400", &Control)
            .unwrap()
            .unwrap()
            .face_key(),
        face.face_key()
    );
    assert!(
        registry
            .locate_post_script_name("missing", &Control)
            .unwrap()
            .is_none()
    );
    assert!(face.covers_scalar('A', &Control).unwrap());
    assert!(!face.covers_scalar('B', &Control).unwrap());
    assert!(face.covers_cluster("AA", &Control).unwrap());
    assert!(!face.covers_cluster("B", &Control).unwrap());
    let snapshot = registry
        .materialize(&face, &Options::metrics_and_shaping_uncached(), &Control)
        .unwrap();
    let raw = validate(&snapshot);
    assert!(raw.table(b"glyf").is_none());
    assert_eq!(snapshot.metadata(), face.metadata());
    assert_eq!(snapshot.variations(), face.variations());
    assert_eq!(snapshot.scale(), face.scale());
    assert_eq!(snapshot.provenance(), face.provenance());
    assert_eq!(registry.stats(), before);
    #[cfg(feature = "cluster-fallback")]
    {
        let font = harfrust::Font::new(snapshot.as_bytes().to_vec(), 0).unwrap();
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str("AA");
        buffer.guess_segment_properties();
        harfrust::shape(
            &harfrust::ShaperFont::new(&font),
            &mut buffer,
            harfrust::ShapeOptions::new(),
        )
        .unwrap();
        assert_eq!(
            buffer
                .glyph_infos()
                .iter()
                .map(|g| g.glyph_id)
                .collect::<Vec<_>>(),
            [1, 1]
        );
    }
}

#[test]
fn variation_sequence_can_map_without_a_nominal_base() {
    let f14 = [
        0, 14, 0, 0, 0, 30, 0, 0, 0, 1, 0, 0xfe, 1, 0, 0, 0, 0, 0, 0, 0, 21, 0, 0, 0, 1, 0, 0, 65,
        0, 2,
    ];
    let registry = registry(font_with_uvs("Tide", &[('B', 1)], Some(&f14)));
    let face = locate(&registry);
    assert!(!face.covers_scalar('A', &Control).unwrap());
    assert!(face.covers_cluster("A\u{fe01}", &Control).unwrap());
    assert!(!face.covers_cluster("A\u{fe00}", &Control).unwrap());
}

#[test]
fn variable_metrics_and_custom_outline_pairing() {
    let registry = registry(variable_font("Tide", 400, "Tide-Regular", &[*b"wght"]));
    let face = locate(&registry);
    let make = |filter| {
        registry
            .materialize(
                &face,
                &Options::full_uncached().with_filter(filter),
                &Control,
            )
            .unwrap()
    };
    let metrics = make(Filter::MetricsAndShaping);
    assert!(validate(&metrics).table(b"fvar").is_some());
    for include in [None, Some(vec![*b"glyf"])] {
        let full = make(Filter::Custom {
            include,
            exclude: vec![*b"loca", *b"hmtx", *b"cmap"],
        });
        let raw = validate(&full);
        for tag in [b"glyf", b"loca", b"hmtx", b"cmap"] {
            assert!(raw.table(tag).is_some());
        }
    }
    let small = make(Filter::Custom {
        include: Some(vec![*b"loca"]),
        exclude: vec![*b"head"],
    });
    assert_eq!(validate(&small).table_records().len(), 5);
    assert!(validate(&small).table(b"loca").is_none());
    let small = make(Filter::Custom {
        include: None,
        exclude: vec![*b"glyf"],
    });
    assert!(validate(&small).table(b"loca").is_none());
}

#[test]
fn filtered_flavor_and_artwork_policy() {
    for cff in [*b"CFF ", *b"CFF2"] {
        let mut source = tables("Tide", 400, &[('A', 1)]);
        source.retain(|(tag, _)| !matches!(tag, b"glyf" | b"loca"));
        let omitted = [
            cff, *b"gvar", *b"sbix", *b"CBDT", *b"CBLC", *b"EBDT", *b"EBLC", *b"SVG ", *b"COLR",
            *b"CPAL", *b"VARC",
        ];
        for tag in omitted
            .into_iter()
            .chain([*b"DSIG", *b"TIDE", *b"HVAR", *b"VVAR", *b"GPOS", *b"GSUB"])
        {
            source.push((tag, vec![1; 19]));
        }
        let registry = registry(sfnt(&source));
        let face = locate(&registry);
        for filter in [Filter::All, Filter::SkipOutlines, Filter::MetricsAndShaping] {
            let snapshot = registry
                .materialize(
                    &face,
                    &Options::full_uncached().with_filter(filter.clone()),
                    &Control,
                )
                .unwrap();
            let raw = validate(&snapshot);
            assert_eq!(
                &snapshot.as_ref()[..4],
                if filter == Filter::All {
                    b"OTTO"
                } else {
                    b"\0\x01\0\0"
                }
            );
            assert!(raw.table(b"DSIG").is_none());
            for tag in omitted {
                assert_eq!(raw.table(&tag).is_some(), filter == Filter::All);
            }
            for tag in [b"GSUB", b"GPOS", b"HVAR", b"VVAR"] {
                assert!(raw.table(tag).is_some());
            }
            assert_eq!(
                raw.table(b"TIDE").is_some(),
                filter != Filter::MetricsAndShaping
            );
        }
    }
}

#[test]
fn equivalent_custom_keys_and_forked_lru_are_independent() {
    let registry = registry(font("Tide", 400, &[('A', 1)]));
    let baseline = registry.stats();
    let face = locate(&registry);
    let materialize = |options: &Options| registry.materialize(&face, options, &Control).unwrap();
    let options = Options::default().with_filter(Filter::Custom {
        include: Some(vec![*b"name", *b"post", *b"name"]),
        exclude: vec![*b"glyf", *b"DSIG"],
    });
    let first = materialize(&options);
    let equivalent = materialize(&Options::default().with_filter(Filter::Custom {
        include: Some(vec![*b"post", *b"name"]),
        exclude: vec![*b"DSIG", *b"glyf", *b"glyf"],
    }));
    assert!(Arc::ptr_eq(
        &first.shared_bytes(),
        &equivalent.shared_bytes()
    ));
    assert_eq!(
        registry.resident_font_bytes(),
        baseline.resident_font_bytes + first.as_ref().len()
    );
    let fork = registry.fork_snapshot().unwrap();
    assert!(Arc::ptr_eq(
        &fork
            .materialize(&face, &options, &Control)
            .unwrap()
            .shared_bytes(),
        &first.shared_bytes()
    ));
    let full = materialize(&Options::full_cached());
    let metrics = materialize(&Options::metrics_and_shaping_cached());
    assert_eq!(
        registry.resident_font_bytes(),
        baseline.resident_font_bytes
            + first.as_ref().len()
            + metrics.as_ref().len()
            + full.as_ref().len()
    );
    registry.set_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    registry.set_resident_byte_limit(baseline.resident_font_bytes + full.as_ref().len());
    assert_eq!(
        registry.resident_font_bytes(),
        baseline.resident_font_bytes + metrics.as_ref().len()
    );
    let replacement = materialize(&Options::full_cached());
    assert!(!Arc::ptr_eq(
        &replacement.shared_bytes(),
        &full.shared_bytes()
    ));
    assert_eq!(full.as_ref(), replacement.as_ref());
    validate(&metrics);
    registry.trim_caches(false);
    assert_eq!(registry.stats(), baseline);
    fork.clear_caches();
    assert_eq!(fork.stats(), baseline);
    validate(&first);
}

#[test]
fn cancellation_never_evicts_a_warm_entry() {
    let registry = registry(font("Tide", 400, &[('A', 1)]));
    let face = locate(&registry);
    let metrics = Options::metrics_and_shaping_cached();
    let full = Options::full_uncached();
    let size = registry
        .materialize(&face, &full, &Control)
        .unwrap()
        .as_ref()
        .len();
    registry.set_resident_byte_limit(registry.resident_font_bytes() + size);
    registry.set_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);
    let warm = registry.materialize(&face, &metrics, &Control).unwrap();
    let before = registry.stats();
    for stage in [Stage::Load, Stage::Repackage, Stage::Admission] {
        let cancel = CheckpointFn::new(|at| {
            if at == stage {
                Err(crate::Abort::Cancelled)
            } else {
                Ok(())
            }
        });
        assert!(matches!(
            registry.materialize(&face, &Options::full_cached(), &cancel),
            Err(Error::Aborted(_))
        ));
        assert_eq!(registry.stats(), before);
    }
    assert!(Arc::ptr_eq(
        &warm.shared_bytes(),
        &registry
            .materialize(&face, &metrics, &Control)
            .unwrap()
            .shared_bytes()
    ));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn concurrent_location_and_materialization_share_one_entry() {
    let registry = registry(font("Tide", 400, &[('A', 1)]));
    let baseline = registry.resident_font_bytes();
    let bytes = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let face = locate(&registry);
                    registry
                        .materialize(&face, &Options::metrics_and_shaping_cached(), &Control)
                        .unwrap()
                        .shared_bytes()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(bytes.iter().all(|item| Arc::ptr_eq(item, &bytes[0])));
    assert_eq!(registry.resident_font_bytes(), baseline + bytes[0].len());
}

#[cfg(all(
    feature = "platform-query",
    any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd"
    )
))]
#[test]
fn native_family_and_postscript_produce_small_uncached_snapshots() {
    let platform = crate::PlatformCatalog::open(&Control).unwrap();
    #[cfg(windows)]
    let family = "Segoe UI".to_owned();
    #[cfg(target_vendor = "apple")]
    let family = "Helvetica".to_owned();
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let family = platform.default_family(&Control).unwrap().unwrap();
    let registry = FontRegistry::new(
        Catalog::builder()
            .with_platform(platform)
            .build(&Control)
            .unwrap(),
    );
    let before = registry.stats();
    let faces = registry.locate_family_faces(&family, &Control).unwrap();
    assert!(!faces.is_empty());
    let face = registry
        .locate(&FontQuery::new([family]), &Control)
        .unwrap()
        .unwrap();
    assert!(face.face_key().is_none());
    assert!(face.covers_scalar('A', &Control).unwrap());
    assert!(face.covers_cluster("AB", &Control).unwrap());
    let metrics = registry
        .materialize(&face, &Options::metrics_and_shaping_uncached(), &Control)
        .unwrap();
    let raw = validate(&metrics);
    assert!(metrics.as_ref().len() < 4 * 1024 * 1024);
    for tag in [b"glyf", b"loca", b"CFF ", b"CFF2", b"gvar"] {
        assert!(raw.table(tag).is_none());
    }
    if let Some(ps) = face.metadata().post_script_name.as_deref() {
        let exact = registry
            .locate_post_script_name(ps, &Control)
            .unwrap()
            .unwrap();
        assert_eq!(exact.metadata().post_script_name.as_deref(), Some(ps));
    }
    #[cfg(target_vendor = "apple")]
    if let Some(cjk) = registry
        .locate(&FontQuery::new(["PingFang SC", "Hiragino Sans"]), &Control)
        .unwrap()
    {
        assert!(cjk.covers_scalar('中', &Control).unwrap());
        let cjk_metrics = registry
            .materialize(&cjk, &Options::metrics_and_shaping_uncached(), &Control)
            .unwrap();
        let cjk_raw = validate(&cjk_metrics);
        assert!(
            cjk_metrics.as_ref().len() < 2 * 1024 * 1024,
            "expected outline-free CJK snapshot < 2 MiB, got {} bytes",
            cjk_metrics.as_ref().len()
        );
        for tag in [b"glyf", b"loca", b"CFF ", b"CFF2", b"gvar"] {
            assert!(cjk_raw.table(tag).is_none());
        }
    }
    assert_eq!(registry.stats(), before);
    assert_eq!(registry.resident_font_bytes(), 0);
}
