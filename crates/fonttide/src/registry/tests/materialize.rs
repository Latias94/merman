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
    assert_eq!(validate(&small).table_records().len(), 6);
    assert!(validate(&small).table(b"loca").is_some());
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
        all(target_os = "linux", not(target_env = "ohos")),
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
    #[cfg(any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    ))]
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
    let mut after = registry.stats();
    // Bounded `fvar` / preflight probes on variable faces legitimately charge `preflight_bytes`
    // while admitting zero resident bytes, snapshots, or pinned selections.
    after.preflight_bytes = before.preflight_bytes;
    assert_eq!(after, before);
    assert_eq!(registry.resident_font_bytes(), 0);
}

#[test]
fn locate_fallback_two_pass_uvs_is_same_face_and_variation_coverage() {
    use crate::{
        LocatedClusterQuery, VariationCoverage,
        registry::{HostSelectionPolicy, SelectionCharge},
    };

    // Font A: nominal 'A' only (degraded base for A + U+FE01).
    let nominal_font = font("Nominal", 400, &[('A', 1)]);
    // Font B: cmap format 14 non-default variant for (A, U+FE01) -> glyph 2.
    let f14 = [
        0, 14, 0, 0, 0, 30, 0, 0, 0, 1, 0, 0xfe, 1, 0, 0, 0, 0, 0, 0, 0, 21, 0, 0, 0, 1, 0, 0, 65,
        0, 2,
    ];
    let exact_font = font_with_uvs("ExactUvs", &[('A', 1), ('B', 1)], Some(&f14));
    let catalog = Catalog::builder()
        .with_source(nominal_font)
        .with_source(exact_font)
        .build(&Control)
        .unwrap();
    let registry = FontRegistry::new(catalog);
    let baseline = registry.stats();

    let nominal = registry
        .locate(&FontQuery::new(["Nominal"]), &Control)
        .unwrap()
        .unwrap();
    let exact = registry
        .locate(&FontQuery::new(["ExactUvs"]), &Control)
        .unwrap()
        .unwrap();

    // Physical face identity helper.
    assert!(nominal.is_same_face(&nominal.clone()));
    assert!(!nominal.is_same_face(&exact));
    let nominal_again = registry
        .locate_post_script_name("Nominal-400", &Control)
        .unwrap()
        .unwrap();
    assert!(nominal.is_same_face(&nominal_again));

    // LocatedFace::variation_coverage distinguishes ExactVariant vs DegradedBase vs Unsupported.
    assert_eq!(
        exact.variation_coverage('A', '\u{fe01}', &Control).unwrap(),
        VariationCoverage::ExactVariant
    );
    assert_eq!(
        nominal
            .variation_coverage('A', '\u{fe01}', &Control)
            .unwrap(),
        VariationCoverage::DegradedBase
    );
    assert_eq!(
        nominal
            .variation_coverage('Z', '\u{fe01}', &Control)
            .unwrap(),
        VariationCoverage::Unsupported
    );

    // Repeated covers_cluster exercises the cached ShapingProbe without panicking or mutating stats.
    for _ in 0..3 {
        assert!(exact.covers_cluster("AB", &Control).unwrap());
    }

    // Single-scalar locate_fallback works even without cluster-fallback.
    let scalar_found = registry
        .locate_fallback(&LocatedClusterQuery::new("B").with_base(&nominal), &Control)
        .unwrap()
        .unwrap();
    assert!(scalar_found.is_same_face(&exact));

    // Two-pass ExactVariation -> Nominal: even though Nominal is first in the authored stack,
    // locate_fallback selects ExactUvs on pass 1 for "A\u{fe01}" (when cluster-fallback is on).
    #[cfg(feature = "cluster-fallback")]
    {
        use crate::{ClusterQuery, VariationMatch};
        let stack = FontQuery::new(["Nominal", "ExactUvs"]);
        let found = registry
            .locate_fallback(
                &LocatedClusterQuery::new("A\u{fe01}").with_font(&stack),
                &Control,
            )
            .unwrap()
            .unwrap();
        assert!(found.is_same_face(&exact));
        assert_eq!(found.variation_match(), Some(VariationMatch::ExactVariant));

        // Excluding ExactUvs falls through to pass 2 (degraded nominal base on Nominal).
        let excluded = [&exact];
        let degraded = registry
            .locate_fallback(
                &LocatedClusterQuery::new("A\u{fe01}")
                    .with_font(&stack)
                    .with_excluded(&excluded),
                &Control,
            )
            .unwrap()
            .unwrap();
        assert!(degraded.is_same_face(&nominal));
        assert_eq!(
            degraded.variation_match(),
            Some(VariationMatch::DegradedBase)
        );

        // Bridging from ClusterQuery via from_cluster excludes the resolved base.
        let resolved_exact = registry
            .resolve(&FontQuery::new(["ExactUvs"]), &Control)
            .unwrap()
            .unwrap()
            .face;
        let cluster = ClusterQuery {
            text: "A",
            font: None,
            base: Some(&resolved_exact),
            excluded: &[],
            language: None,
            direction: crate::TextDirection::LeftToRight,
        };
        let bridged = registry
            .locate_fallback(&LocatedClusterQuery::from_cluster(&cluster), &Control)
            .unwrap()
            .unwrap();
        assert!(bridged.is_same_face(&nominal));
    }

    // locate_with_policy honors HostSelectionPolicy::explicit_face without pinning.
    struct AlwaysSecondPolicy;
    impl HostSelectionPolicy for AlwaysSecondPolicy {
        fn explicit_face(&self, _family: &crate::FamilyName, _query: &FontQuery) -> Option<usize> {
            Some(1)
        }
        fn selection_bytes(
            &self,
            _charge: SelectionCharge<'_>,
            _control: &dyn crate::Checkpoint,
        ) -> Result<usize, Error> {
            Ok(0)
        }
    }
    let fresh_registry = FontRegistry::new(registry.catalog().clone());
    let policy_face = fresh_registry
        .locate_with_policy(&FontQuery::new(["Nominal"]), &Control, &AlwaysSecondPolicy)
        .unwrap()
        .unwrap();
    assert!(policy_face.is_same_face(&exact));
    assert_eq!(fresh_registry.stats(), baseline);
    assert_eq!(fresh_registry.stats().pinned_selections, 0);
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn resolve_fallback_skips_oversized_candidate_and_caches_no_false_miss() {
    use crate::{ClusterQuery, FontLimits, ResourceKind, SystemScanner, test_font::TempDir};

    let dir = TempDir::new();
    // 01_huge.ttf comes first in directory scan order and covers 'Z', but has a 256 KiB sbix table.
    let mut huge_tables = tables("HugeEmoji", 400, &[('Z', 1)]);
    huge_tables.push((*b"sbix", vec![0xAA; 256 * 1024]));
    let huge_bytes = sfnt(&huge_tables);
    // 02_small.ttf comes second and covers 'Z' within a tiny byte footprint.
    let small_bytes = font("SmallFallback", 400, &[('Z', 1)]);
    std::fs::write(dir.path().join("01_huge.ttf"), &huge_bytes).unwrap();
    std::fs::write(dir.path().join("02_small.ttf"), &small_bytes).unwrap();

    let limits = FontLimits {
        max_bytes: small_bytes.len() + 4096,
        ..FontLimits::default()
    };
    let catalog = Catalog::builder()
        .with_limits(limits)
        .with_system_scanner(SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&Control)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Oversized 01_huge.ttf hits ResidentBytes and is skipped so 02_small.ttf succeeds!
    let matched = registry
        .resolve_fallback(&ClusterQuery::new("Z"), &Control)
        .unwrap()
        .expect("smaller covering candidate should succeed");
    assert_eq!(matched.face.metadata().family(), Some("SmallFallback"));

    // locate_fallback finds 01_huge.ttf cleanly with ZERO resident admission!
    let fresh = FontRegistry::new(registry.catalog().clone());
    let located = fresh
        .locate_fallback(&crate::LocatedClusterQuery::new("Z"), &Control)
        .unwrap()
        .expect("locate_fallback should succeed without admitting full bytes");
    assert_eq!(located.metadata().family(), Some("HugeEmoji"));
    assert_eq!(fresh.resident_font_bytes(), 0);

    // When ALL covering candidates exceed max_bytes, resolve_fallback returns Err(ResidentBytes)
    // and MUST NOT cache a false miss.
    fresh.set_resident_byte_limit(small_bytes.len() - 1);
    let err = fresh
        .resolve_fallback(&ClusterQuery::new("Z"), &Control)
        .unwrap_err();
    assert_eq!(
        err.resource_limit().unwrap().resource,
        ResourceKind::ResidentBytes
    );
    assert_eq!(fresh.stats().cached_misses, 0);

    // After raising the limit, the same query immediately succeeds.
    fresh.set_resident_byte_limit(small_bytes.len() + 4096);
    let recovered = fresh
        .resolve_fallback(&ClusterQuery::new("Z"), &Control)
        .unwrap()
        .expect("no false miss should block retry after raising budget");
    assert_eq!(recovered.face.metadata().family(), Some("SmallFallback"));
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn strip_before_budget_materializes_oversized_disk_face_under_external_outlines() {
    use crate::{
        FontLimits, MaterializeOptions as Options, ResourceKind, SystemScanner,
        TableSnapshotFilter as Filter, test_font::TempDir,
    };

    let dir = TempDir::new();
    let mut big_tables = tables("HugeCjkBook", 400, &[('A', 1)]);
    // Replace glyf with an oversized 256 KiB payload and add oversized bitmap/SVG tables,
    // plus compact index/vector/shaping tables that ExternalOutlines must retain.
    big_tables.retain(|(tag, _)| tag != b"glyf" && tag != b"loca");
    let mut big_glyf = vec![0u8; 256 * 1024];
    // Simple 1-contour glyph at offset 0..32 for GID 1 (loca[0]=0, loca[1]=0, loca[2]=32)
    big_glyf[0..2].copy_from_slice(&1i16.to_be_bytes());
    big_glyf[2..10].copy_from_slice(&[0, 0, 0, 0, 0, 100, 0, 100]);
    big_tables.push((*b"glyf", big_glyf));
    let mut loca = Vec::new();
    for off in [0u32, 0u32, 32u32] {
        loca.extend_from_slice(&off.to_be_bytes());
    }
    // Set head.indexToLocFormat = 1 (long offsets)
    for (tag, data) in &mut big_tables {
        if tag == b"head" {
            data[50..52].copy_from_slice(&1i16.to_be_bytes());
        }
    }
    big_tables.push((*b"loca", loca));
    big_tables.push((*b"sbix", vec![0xBB; 256 * 1024]));
    big_tables.push((*b"CBDT", vec![0xCC; 128 * 1024]));
    big_tables.push((*b"SVG ", vec![0xDD; 64 * 1024]));
    big_tables.push((*b"CBLC", vec![0x11; 64]));
    big_tables.push((*b"COLR", vec![0x22; 64]));
    big_tables.push((*b"CPAL", vec![0x33; 64]));
    big_tables.push((*b"GSUB", vec![0x44; 64]));
    big_tables.push((*b"GPOS", vec![0x55; 64]));
    let raw_bytes = sfnt(&big_tables);
    assert!(raw_bytes.len() > 512 * 1024);
    std::fs::write(dir.path().join("huge_cjk.ttf"), &raw_bytes).unwrap();

    // Mobile budget: 32 KiB resident limit, while max_single_source_bytes stays 256 MiB.
    let limits = FontLimits::mobile_extension(32 * 1024);
    assert_eq!(limits.max_bytes, 32 * 1024);
    assert_eq!(limits.max_open_files, 16);
    assert!(limits.max_single_source_bytes >= 256 * 1024 * 1024);

    let reader_limits = FontLimits::mobile_reader(64 * 1024);
    assert_eq!(reader_limits.max_bytes, 64 * 1024);
    assert_eq!(reader_limits.max_open_files, 32);

    let catalog = Catalog::builder()
        .with_limits(limits)
        .with_system_scanner(SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&Control)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    let located = registry
        .locate(&FontQuery::new(["HugeCjkBook"]), &Control)
        .unwrap()
        .expect("oversized disk face should locate cleanly");
    assert_eq!(registry.resident_font_bytes(), 0);

    // Full materialization exceeds the 32 KiB resident budget.
    let full_err = registry
        .materialize(&located, &Options::full_cached(), &Control)
        .unwrap_err();
    assert_eq!(
        full_err.resource_limit().unwrap().resource,
        ResourceKind::ResidentBytes
    );

    // ExternalOutlines strips huge outline/bitmap tables BEFORE charging max_bytes and succeeds!
    let stripped = registry
        .materialize(&located, &Options::external_outlines_cached(), &Control)
        .unwrap();
    assert!(stripped.as_bytes().len() < 16 * 1024);
    assert_eq!(registry.resident_font_bytes(), stripped.as_bytes().len());
    let parsed = crate::sfnt::RawFace::parse(stripped.as_bytes(), 0).unwrap();
    for retained in [
        b"head", b"hhea", b"maxp", b"hmtx", b"cmap", b"loca", b"CBLC", b"COLR", b"CPAL", b"GSUB",
        b"GPOS",
    ] {
        assert!(
            parsed.table(retained).is_some(),
            "ExternalOutlines must retain {:?}",
            std::str::from_utf8(retained)
        );
    }
    for dropped in [b"glyf", b"sbix", b"CBDT", b"SVG "] {
        assert!(
            parsed.table(dropped).is_none(),
            "ExternalOutlines must strip {:?}",
            std::str::from_utf8(dropped)
        );
    }

    // MetricsAndShaping also strips before charging max_bytes.
    let metrics = registry
        .materialize(&located, &Options::metrics_and_shaping_uncached(), &Control)
        .unwrap();
    assert!(metrics.as_bytes().len() < 16 * 1024);

    // Custom filter excluding glyf/CBDT while explicitly retaining loca/CBLC works too.
    let custom = registry
        .materialize(
            &located,
            &Options::full_uncached().with_filter(Filter::Custom {
                include: Some(vec![*b"loca", *b"CBLC"]),
                exclude: vec![*b"glyf", *b"CBDT", *b"sbix", *b"SVG "],
            }),
            &Control,
        )
        .unwrap();
    let custom_raw = crate::sfnt::RawFace::parse(custom.as_bytes(), 0).unwrap();
    assert!(custom_raw.table(b"loca").is_some());
    assert!(custom_raw.table(b"CBLC").is_some());
    assert!(custom_raw.table(b"glyf").is_none());

    // Pairing with ExternalGlyphReader reads the glyph slice directly from disk via OpenFilePool.
    let reader = registry.open_glyph_reader(&located, &Control).unwrap();
    assert!(reader.has_glyf());
    let glyph = reader.read_glyf_bytes(1, &Control).unwrap().unwrap();
    assert_eq!(glyph.len(), 32);
    assert_eq!(i16::from_be_bytes([glyph[0], glyph[1]]), 1);
}

#[cfg(feature = "cluster-fallback")]
#[test]
fn vs15_prefers_monochrome_and_vs16_zwj_prefer_color_emoji_faces() {
    use crate::{
        ClusterQuery, ColorTableFlags, FontSource, FontStyle, FontWeight, LocatedClusterQuery,
        SyntheticStyle,
    };

    // Place the color emoji bitmap font FIRST in catalog order and the monochrome outline font
    // SECOND so VS15 (U+FE0E) MUST actively override catalog order to pick the monochrome face,
    // and place the monochrome font FIRST in a second catalog so VS16 (U+FE0F) / ZWJ / skin-tone
    // MUST actively override catalog order to pick the color face!
    let mut color_tables_vec = tables("ColorEmoji", 400, &[('\u{2764}', 1), ('\u{1F44B}', 1)]);
    color_tables_vec.push((*b"sbix", vec![0u8; 32]));
    let color_bytes = sfnt(&color_tables_vec);

    let mono_bytes = font("MonoSymbols", 400, &[('\u{2764}', 1), ('\u{1F44B}', 1)]);

    let catalog_color_first = Catalog::builder()
        .with_source(FontSource::Bytes(color_bytes.clone()))
        .with_source(FontSource::Bytes(mono_bytes.clone()))
        .build(&Control)
        .unwrap();
    assert_eq!(
        catalog_color_first.initial_faces()[0]
            .metadata()
            .color_tables,
        ColorTableFlags::SBIX
    );
    assert!(
        catalog_color_first.initial_faces()[1]
            .metadata()
            .color_tables
            .is_empty()
    );
    let reg_color_first = FontRegistry::new(catalog_color_first);

    // VS15 text presentation: picks MonoSymbols over ColorEmoji in BOTH resolve & locate!
    let vs15_resolved = reg_color_first
        .resolve_fallback(&ClusterQuery::new("\u{2764}\u{FE0E}"), &Control)
        .unwrap()
        .expect("VS15 heart should resolve");
    assert_eq!(vs15_resolved.face.metadata().family(), Some("MonoSymbols"));
    let vs15_located = reg_color_first
        .locate_fallback(&LocatedClusterQuery::new("\u{2764}\u{FE0E}"), &Control)
        .unwrap()
        .expect("VS15 heart should locate");
    assert_eq!(vs15_located.metadata().family(), Some("MonoSymbols"));

    // VS16 emoji presentation: picks ColorEmoji!
    let vs16_resolved = reg_color_first
        .resolve_fallback(&ClusterQuery::new("\u{2764}\u{FE0F}"), &Control)
        .unwrap()
        .expect("VS16 heart should resolve");
    assert_eq!(vs16_resolved.face.metadata().family(), Some("ColorEmoji"));

    // Reverse order (MonoSymbols FIRST, ColorEmoji SECOND): VS16 & skin-tone MUST pick ColorEmoji!
    let catalog_mono_first = Catalog::builder()
        .with_source(FontSource::Bytes(mono_bytes))
        .with_source(FontSource::Bytes(color_bytes))
        .build(&Control)
        .unwrap();
    let reg_mono_first = FontRegistry::new(catalog_mono_first);

    let vs16_reversed = reg_mono_first
        .resolve_fallback(&ClusterQuery::new("\u{2764}\u{FE0F}"), &Control)
        .unwrap()
        .expect("VS16 heart should pick color face even when monochrome is earlier");
    assert_eq!(vs16_reversed.face.metadata().family(), Some("ColorEmoji"));
    let vs16_located_reversed = reg_mono_first
        .locate_fallback(&LocatedClusterQuery::new("\u{2764}\u{FE0F}"), &Control)
        .unwrap()
        .expect("VS16 heart should locate color face even when monochrome is earlier");
    assert_eq!(
        vs16_located_reversed.metadata().family(),
        Some("ColorEmoji")
    );

    // SyntheticStyle helpers on FontMatch and LocatedFace work cleanly.
    let mut bold_italic_query = FontQuery::new(["MonoSymbols"]);
    bold_italic_query.weight = FontWeight::BOLD;
    bold_italic_query.style = FontStyle::Italic;
    let matched = reg_mono_first
        .resolve(&bold_italic_query, &Control)
        .unwrap()
        .unwrap();
    assert_eq!(
        matched.synthetic_style(&bold_italic_query),
        SyntheticStyle {
            bold: true,
            oblique: true,
        }
    );
    let located = reg_mono_first
        .locate(&bold_italic_query, &Control)
        .unwrap()
        .unwrap();
    assert_eq!(
        located.synthetic_style(&bold_italic_query),
        SyntheticStyle {
            bold: true,
            oblique: true,
        }
    );
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn persistent_scan_cache_roundtrip_zero_rereads_invalidation_and_corrupt_fallback() {
    use crate::{ColorTableFlags, SystemScanner, test_font::TempDir};

    let dir = TempDir::new();
    let alpha_path = dir.path().join("alpha.ttf");
    let mut beta_tables = tables("BetaColor", 700, &[('B', 1)]);
    beta_tables.push((*b"COLR", vec![0u8; 16]));
    beta_tables.push((*b"CPAL", vec![0u8; 16]));
    let beta_path = dir.path().join("beta.ttf");
    std::fs::write(&alpha_path, font("AlphaBook", 400, &[('A', 1)])).unwrap();
    std::fs::write(&beta_path, sfnt(&beta_tables)).unwrap();

    // 1. Cold scan + export binary scan cache (lazy hashing mode).
    let cold = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&Control)
        .unwrap();
    assert!(cold.stats().system_scan_bytes > 0);
    assert_eq!(cold.stats().scanned_faces, 2);
    let cache_bytes = cold.export_scan_cache(&Control).unwrap();
    assert!(cache_bytes.starts_with(b"FTIC"));

    // 2. Warm cold-start with cache: ZERO font bytes read, identical fingerprint & metadata!
    let warm = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .with_scan_cache(cache_bytes.clone())
        .build(&Control)
        .unwrap();
    assert_eq!(
        warm.stats().system_scan_bytes,
        0,
        "warm FileStamp hits must not open or read font files"
    );
    assert_eq!(warm.stats().scanned_faces, 2);
    assert_eq!(warm.fingerprint(), cold.fingerprint());
    assert_eq!(warm.scan_fingerprint(), cold.scan_fingerprint());
    let beta_face = warm.faces_by_family("BetaColor").next().unwrap();
    assert_eq!(
        beta_face.metadata().color_tables,
        ColorTableFlags::COLR | ColorTableFlags::CPAL
    );
    // Materializing a cache-restored face still verifies cleanly!
    let warm_reg = FontRegistry::new(warm);
    let located = warm_reg
        .locate(&FontQuery::new(["AlphaBook"]), &Control)
        .unwrap()
        .unwrap();
    let snap = warm_reg
        .materialize(
            &located,
            &crate::MaterializeOptions::full_cached(),
            &Control,
        )
        .unwrap();
    assert!(!snap.as_bytes().is_empty());

    // 3. Modify alpha.ttf (different length -> FileStamp changes) & delete beta.ttf:
    //    alpha is re-probed incrementally, beta is pruned automatically!
    let mut updated_alpha = tables("AlphaRevised", 400, &[('A', 1), ('C', 2)]);
    updated_alpha.push((*b"TIDE", vec![7u8; 128]));
    std::fs::write(&alpha_path, sfnt(&updated_alpha)).unwrap();
    std::fs::remove_file(&beta_path).unwrap();

    let updated = Catalog::builder()
        .with_system_scanner(
            SystemScanner::from_roots([dir.path()])
                .with_lazy_hashing(true)
                .with_index_cache(cache_bytes.clone()),
        )
        .build(&Control)
        .unwrap();
    assert_eq!(updated.stats().scanned_faces, 1);
    assert!(updated.stats().system_scan_bytes > 0);
    assert!(updated.faces_by_family("AlphaRevised").next().is_some());
    assert!(updated.faces_by_family("BetaColor").next().is_none());

    // 4. Corrupted checksum, bad magic, truncated buffer, and mismatched flags all gracefully
    //    degrade to a normal scan instead of failing startup.
    let mut flipped = cache_bytes.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0xFF;
    let mut bad_magic = cache_bytes.clone();
    bad_magic[0] = b'X';
    let truncated = cache_bytes[..16].to_vec();
    for bad in [flipped, bad_magic, truncated, Vec::new()] {
        let fallback = Catalog::builder()
            .with_system_scanner(SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
            .with_scan_cache(bad)
            .build(&Control)
            .unwrap();
        assert_eq!(fallback.stats().scanned_faces, 1);
        assert!(fallback.faces_by_family("AlphaRevised").next().is_some());
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
#[test]
fn catalog_with_additional_sources_reuses_scan_and_layers_overlay_in_o1() {
    use crate::{FontSource, SystemScanner, test_font::TempDir};

    let dir = TempDir::new();
    std::fs::write(
        dir.path().join("sys.ttf"),
        font("SharedFamily", 400, &[('S', 1)]),
    )
    .unwrap();
    let base = Catalog::builder()
        .with_system_scanner(SystemScanner::from_roots([dir.path()]).with_lazy_hashing(true))
        .build(&Control)
        .unwrap();
    let base_scan_fp = base.scan_fingerprint();
    let base_scan_bytes = base.stats().system_scan_bytes;

    // Overlay an EPUB embedded memory font with the same family name + a brand new family.
    let epub_override = font("SharedFamily", 400, &[('E', 1)]);
    let epub_extra = font("EpubDisplay", 700, &[('D', 1)]);
    let overlaid = base
        .with_additional_sources(
            [
                FontSource::Bytes(epub_override),
                FontSource::Bytes(epub_extra),
            ],
            &Control,
        )
        .unwrap();

    // Original catalog stays immutable; scan fingerprint & bytes are preserved without rescanning.
    assert_eq!(base.stats().initial_faces, 0);
    assert_eq!(overlaid.stats().initial_faces, 2);
    assert_eq!(overlaid.stats().scanned_faces, 1);
    assert_eq!(overlaid.scan_fingerprint(), base_scan_fp);
    assert_eq!(overlaid.stats().system_scan_bytes, base_scan_bytes);

    let reg = FontRegistry::new(overlaid);
    let resolved_override = reg
        .resolve(&FontQuery::new(["SharedFamily"]), &Control)
        .unwrap()
        .unwrap();
    assert_eq!(resolved_override.source, crate::MatchSource::Explicit);
    assert!(crate::coverage::covers_scalar(&resolved_override.face, 'E'));

    let resolved_extra = reg
        .resolve(&FontQuery::new(["EpubDisplay"]), &Control)
        .unwrap()
        .unwrap();
    assert_eq!(resolved_extra.face.metadata().family(), Some("EpubDisplay"));
}

#[test]
fn registry_refresh_family_evicts_only_target_family_preserving_unrelated_cache() {
    use crate::FontSource;

    let catalog = Catalog::builder()
        .with_source(FontSource::Bytes(font("TargetFam", 400, &[('T', 1)])))
        .with_source(FontSource::Bytes(font("UnrelatedFam", 400, &[('U', 1)])))
        .build(&Control)
        .unwrap();
    let registry = FontRegistry::new(catalog);

    // Populate pinned selections for TargetFam and UnrelatedFam plus misses for MissingTarget and MissingOther.
    assert!(
        registry
            .resolve(&FontQuery::new(["TargetFam"]), &Control)
            .unwrap()
            .is_some()
    );
    assert!(
        registry
            .resolve(&FontQuery::new(["UnrelatedFam"]), &Control)
            .unwrap()
            .is_some()
    );
    assert!(
        registry
            .resolve(&FontQuery::new(["MissingTarget"]), &Control)
            .unwrap()
            .is_none()
    );
    assert!(
        registry
            .resolve(&FontQuery::new(["MissingOther"]), &Control)
            .unwrap()
            .is_none()
    );
    assert_eq!(registry.stats().pinned_selections, 2);
    assert_eq!(registry.stats().cached_misses, 2);
    let resident_before = registry.resident_font_bytes();

    // Refresh only TargetFam (case-insensitively) -> UnrelatedFam & both misses stay intact!
    registry.refresh_family("targetfam", &Control).unwrap();
    assert_eq!(registry.stats().pinned_selections, 1);
    assert_eq!(registry.stats().cached_misses, 2);
    assert_eq!(registry.resident_font_bytes(), resident_before);

    // Refresh only MissingTarget -> MissingOther stays cached, UnrelatedFam stays pinned!
    registry.refresh_family("missingtarget", &Control).unwrap();
    assert_eq!(registry.stats().pinned_selections, 1);
    assert_eq!(registry.stats().cached_misses, 1);
}
