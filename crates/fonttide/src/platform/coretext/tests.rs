use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ptr;
use std::sync::Arc;

use crate::sfnt::{ParsedFace as Face, RawFace};
use objc2_core_foundation::CFString;
use objc2_core_text::CTFont;

use crate::budget::{FontByteBudget, ResourceKind};
use crate::control::{Abort, CheckpointFn, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{
    FaceMetadata, FaceProvenance, FontData, FontStretch as Stretch, FontStyle as Style,
    FontWeight as Weight, ResolvedFace, digest,
};

use super::variations::MatchingAxes;
use super::{
    CascadeAttempt, DSIG, HEAD, LOCAL_FONT_OPTIONS, NativeFace, fallback_candidates, named,
    named_candidates, registered_base, registered_base_font, table_matches_snapshot,
};

pub(super) fn fvar_table(axes: &[([u8; 4], [i16; 3])]) -> Vec<u8> {
    let count = u16::try_from(axes.len()).unwrap();
    let mut table = Vec::new();
    for field in [1u16, 0, 16, 2, count, 20, 0, 4 + count * 4] {
        table.extend_from_slice(&field.to_be_bytes());
    }
    for (tag, values) in axes {
        table.extend_from_slice(tag);
        for &value in values {
            table.extend_from_slice(&(i32::from(value) << 16).to_be_bytes());
        }
        table.extend_from_slice(&0u16.to_be_bytes());
        table.extend_from_slice(&256u16.to_be_bytes());
    }
    table
}

fn arial() -> NativeFace {
    named("Arial", Weight::NORMAL, Stretch::Normal, Style::Normal).expect("registered Arial face")
}

fn snapshot(face: &NativeFace) -> Vec<u8> {
    face.snapshot(
        FontByteBudget::new(ResourceKind::ResidentBytes, 0, 64 * 1024 * 1024),
        &NoopCheckpoint,
    )
    .unwrap()
}

fn resolved(bytes: Vec<u8>) -> ResolvedFace {
    let stage = Stage::Admission;
    let face = Face::parse(&bytes, 0).unwrap();
    let metadata = FaceMetadata::parse(&face, 0, usize::MAX, &NoopCheckpoint, stage)
        .unwrap()
        .unwrap();
    let digest = digest(&bytes, &NoopCheckpoint, stage).unwrap();
    ResolvedFace::new(
        FontData::new(bytes, digest),
        0,
        Arc::new(metadata),
        FaceProvenance::Memory,
    )
}

#[test]
fn native_sfnt_comparison_only_ignores_head_checksum_adjustment() {
    let mut source = [0; 16];
    source[..8].copy_from_slice(b"headtest");
    source[12..].copy_from_slice(b"tail");
    let mut rebuilt = source;
    rebuilt[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(table_matches_snapshot(HEAD, &rebuilt, &source));
    assert!(!table_matches_snapshot(
        u32::from_be_bytes(*b"hhea"),
        &rebuilt,
        &source,
    ));
    rebuilt[12] ^= 1;
    assert!(!table_matches_snapshot(HEAD, &rebuilt, &source));
}

#[test]
fn native_queries_and_fallback_can_abort_before_entering_core_text() {
    let base = resolved(crate::test_font::font("Fonttide Test", 400, &[('A', 1)]));
    let query = CheckpointFn::new(|stage| {
        assert_eq!(stage, Stage::Query);
        Err(Abort::Cancelled)
    });
    assert!(matches!(
        named_candidates(
            "Arial",
            Weight::NORMAL,
            Stretch::Normal,
            Style::Normal,
            &[],
            &query
        ),
        Err(Error::Aborted(Abort::Cancelled))
    ));
    let fallback = CheckpointFn::new(|stage| {
        assert_eq!(stage, Stage::Fallback);
        Err(Abort::DeadlineExceeded)
    });
    assert!(matches!(
        fallback_candidates::<()>(
            "✓".into(),
            Some(base.metadata()),
            None,
            None,
            crate::DisplayDensity::Standard,
            &fallback,
            &mut |_| { panic!("an aborted cascade must not offer a candidate") }
        ),
        Err(Error::Aborted(Abort::DeadlineExceeded))
    ));
}

#[test]
#[ignore = "requires macOS Helvetica and Apple Color Emoji"]
fn cluster_preflight_preserves_canonical_forms_and_emoji_substitutions() {
    let helvetica = named("Helvetica", Weight::NORMAL, Stretch::Normal, Style::Normal).unwrap();
    for text in ["Å", "A\u{30a}"] {
        assert!(helvetica.covers_cluster(text.into()), "{text:?}");
    }
    let emoji = named(
        "Apple Color Emoji",
        Weight::NORMAL,
        Stretch::Normal,
        Style::Normal,
    )
    .unwrap();
    for text in ["♥\u{fe0f}", "👩\u{200d}💻"] {
        assert!(emoji.covers_cluster(text.into()), "{text:?}");
    }
    assert!(!emoji.covers_cluster("f\u{301}".into()));
    assert!(!helvetica.covers_cluster("ℝ\u{20d7}".into()));
}

#[test]
#[ignore = "requires a registered macOS Arial face"]
fn native_coverage_agrees_with_snapshot_cmap() {
    let native = arial();
    let bytes = snapshot(&native);
    let face = Face::parse(&bytes, 0).unwrap();
    for character in ['A', '\u{0378}', '\u{a789}'] {
        let mut utf8 = [0; 4];
        let text: &str = character.encode_utf8(&mut utf8);
        let mapped = crate::coverage::covers_character(&face, character);
        assert_eq!(native.covers_cluster(text.into()), mapped);
    }
}

#[test]
#[ignore = "requires a registered macOS Arial face"]
fn native_snapshot_round_trips_and_reuses_coretext_identity() {
    let first = arial();
    let second = named("aRiAl", Weight::NORMAL, Stretch::Normal, Style::Normal).unwrap();
    assert_eq!(first, second);

    let hash = |face: &NativeFace| {
        let mut hasher = DefaultHasher::new();
        face.hash(&mut hasher);
        hasher.finish()
    };
    assert_eq!(hash(&first), hash(&second));

    let bytes = snapshot(&first);
    assert!(
        RawFace::parse(&bytes, 0)
            .unwrap()
            .table(&DSIG.to_be_bytes())
            .is_none()
    );
    assert!(first.matches_data(&bytes, 0, &NoopCheckpoint).unwrap());
    assert!(!first.matches_data(&bytes, 1, &NoopCheckpoint).unwrap());
    first.validate(&resolved(bytes)).unwrap();
}

#[test]
#[ignore = "requires a registered macOS Arial face"]
fn table_only_face_snapshots_without_a_file_url() {
    let mut native = arial();
    native.path = None;
    let face = resolved(snapshot(&native));
    assert_eq!(native.diagnostic_path().to_str(), Some("ArialMT"));
    assert!(
        native
            .matches_data(face.bytes(), face.face_index(), &NoopCheckpoint)
            .unwrap()
    );
    native.validate(&face).unwrap();
}

#[test]
#[ignore = "requires a registered macOS Arial face"]
fn registered_base_requires_equal_tables_even_with_equal_postscript_names() {
    let native = arial();
    let mut bytes = snapshot(&native);
    let base = resolved(bytes.clone());
    assert!(registered_base(&base, &NoopCheckpoint).unwrap().is_some());

    let raw = RawFace::parse(&bytes, 0).unwrap();
    let hmtx = raw.table(b"hmtx").unwrap();
    let advance = hmtx.as_ptr() as usize - bytes.as_ptr() as usize;
    bytes[advance] ^= 1;
    let replacement = resolved(bytes);
    assert_eq!(
        base.metadata().post_script_name,
        replacement.metadata().post_script_name
    );
    assert!(
        registered_base(&replacement, &NoopCheckpoint)
            .unwrap()
            .is_none()
    );
}

#[test]
#[ignore = "requires macOS Arial and its system fallback fonts"]
fn fallback_offers_a_covering_check_mark_face_and_rejects_last_resort() {
    let native = arial();
    let base = resolved(snapshot(&native));
    let select = |text: &str| {
        let request = text.into();
        fallback_candidates(
            request,
            Some(base.metadata()),
            Some(&native),
            None,
            crate::DisplayDensity::Standard,
            &NoopCheckpoint,
            &mut |face| {
                Ok(face
                    .covers_cluster(request)
                    .then_some((face.family, face.post_script_name)))
            },
        )
        .unwrap()
    };
    let (family, post_script_name) = select("✓").expect("Arial check mark fallback");
    assert!(!family.to_ascii_lowercase().contains("emoji"));
    assert!(!post_script_name.to_ascii_lowercase().contains("emoji"));
    assert_eq!(select("\u{0378}"), None);
}

#[test]
fn unknown_base_name_rejects_a_substituted_font() {
    assert!(registered_base_font("FonttideMissingFont-46da48fb3f884be4").is_none());
}

#[test]
#[ignore = "requires a registered macOS Arial face"]
fn distinct_coretext_handles_can_refer_to_one_physical_face() {
    let name = CFString::from_str("ArialMT");
    // SAFETY: The name and font stay live. Null matrices preserve the transform.
    let small =
        unsafe { CTFont::with_name_and_options(&name, 12.0, ptr::null(), LOCAL_FONT_OPTIONS) };
    let large = unsafe { small.copy_with_attributes(24.0, ptr::null(), None) };
    let small = NativeFace::from_font(small, None, MatchingAxes::default(), None, Stage::Query)
        .unwrap()
        .unwrap();
    let large = NativeFace::from_font(large, None, MatchingAxes::default(), None, Stage::Query)
        .unwrap()
        .unwrap();
    assert_eq!(small.post_script_name, "ArialMT");
    assert_ne!(small, large);
    assert!(CascadeAttempt::from(&small) == CascadeAttempt::from(&large));
    assert!(
        large
            .matches_data(&snapshot(&small), 0, &NoopCheckpoint)
            .unwrap()
    );
}
