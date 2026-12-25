use std::cell::Cell;

use crate::sfnt::{RawFace, name_id};

use crate::budget::{LimitExceeded, ResourceKind};
use crate::control::{Abort, CheckpointFn, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{FaceMetadata, FamilyNameKind, LocalizedFamilyName};
use crate::test_font::{names, put_u16, sfnt};

use super::Records;

fn format_one_names() -> Vec<u8> {
    let mut table = names(&[
        (name_id::TYPOGRAPHIC_FAMILY, "潮汐"),
        (name_id::FAMILY, "Tide Legacy"),
        (name_id::FULL_NAME, "Tide Regular"),
        (name_id::POST_SCRIPT_NAME, "Tide-Regular"),
        (name_id::TYPOGRAPHIC_FAMILY, "Tide"),
        (name_id::WWS_FAMILY, "Tide WWS"),
    ]);
    let storage = usize::from(u16::from_be_bytes(table[4..6].try_into().unwrap()));
    let mut tags = vec![2];
    for tag in ["zh-Hant", "en-US"] {
        let encoded: Vec<_> = tag.encode_utf16().flat_map(u16::to_be_bytes).collect();
        tags.extend([encoded.len() as u16, (table.len() - storage) as u16]);
        table.extend(encoded);
    }
    for (index, record) in table[6..storage]
        .as_chunks_mut::<12>()
        .0
        .iter_mut()
        .enumerate()
    {
        put_u16(record, 0, 0);
        put_u16(record, 2, 4);
        put_u16(record, 4, if index == 0 { 0x8000 } else { 0x8001 });
    }
    let storage_offset = (storage + tags.len() * 2) as u16;
    table.splice(
        storage..storage,
        tags.into_iter().flat_map(u16::to_be_bytes),
    );
    put_u16(&mut table, 0, 1);
    put_u16(&mut table, 4, storage_offset);
    table
}

#[test]
fn native_names_read_format_one_in_table_order_or_with_english_preferred() {
    let table = format_one_names();
    let records = Records::parse(&table).unwrap();
    let name = |id, english| records.find_name(id, english, |_| true);
    assert_eq!(
        name(name_id::TYPOGRAPHIC_FAMILY, false).as_deref(),
        Some("潮汐")
    );
    assert_eq!(
        name(name_id::TYPOGRAPHIC_FAMILY, true).as_deref(),
        Some("Tide")
    );
    for prefer_english in [false, true] {
        assert_eq!(
            name(name_id::POST_SCRIPT_NAME, prefer_english).as_deref(),
            Some("Tide-Regular")
        );
    }
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
#[test]
fn native_aliases_and_postscript_names_are_read_from_the_selected_member() {
    use super::{has_family_name, has_post_script_name};
    use crate::test_font::{collection, font};

    let bytes = collection(&[
        font("Other", 400, &[]),
        sfnt(&[(*b"name", format_one_names())]),
    ]);
    let name = |index| {
        RawFace::parse(&bytes, index)
            .unwrap()
            .table(b"name")
            .unwrap()
    };
    assert!(has_family_name(name(0), "OTHER"));
    assert!(has_post_script_name(name(0), "Other-400"));
    for family in ["tide", "潮汐", "TIDE LEGACY", "Tide WWS"] {
        assert!(has_family_name(name(1), family), "{family}");
        assert!(!has_family_name(name(0), family), "{family}");
    }
    assert!(!has_family_name(name(1), "Tide Regular"));
    assert!(!has_family_name(name(1), "Tide-Regular"));
    assert!(!has_family_name(name(1), "Other"));
    assert!(has_post_script_name(name(1), "Tide-Regular"));
    assert!(!has_post_script_name(name(1), "tide-regular"));
    assert!(!has_post_script_name(name(0), "Tide-Regular"));
}

#[test]
fn primary_names_keep_the_typographic_group_and_format_one_languages() {
    let bytes = sfnt(&[(*b"name", format_one_names())]);
    let raw = RawFace::parse(&bytes, 0).unwrap();
    let used = 19;
    let total = used
        + size_of::<FaceMetadata>()
        + 2 * size_of::<LocalizedFamilyName>()
        + "Tideen-US潮汐zh-HantTide-Regular".len();
    let parse = |limit| {
        FaceMetadata::parse_primary(&raw, None, used, limit, &NoopCheckpoint, Stage::Admission)
    };
    let metadata = parse(total).unwrap().unwrap();
    let families: Vec<_> = metadata
        .families
        .iter()
        .map(|family| {
            (
                family.name.as_str(),
                family.language.as_deref(),
                family.kind,
            )
        })
        .collect();
    assert_eq!(
        families,
        [
            ("Tide", Some("en-US"), FamilyNameKind::Typographic),
            ("潮汐", Some("zh-Hant"), FamilyNameKind::Typographic),
        ]
    );
    assert_eq!(metadata.post_script_name.as_deref(), Some("Tide-Regular"));
    assert!(matches!(
        parse(total - 1),
        Err(Error::Limit(LimitExceeded {
            resource: ResourceKind::MetadataBytes,
            actual,
            limit,
        })) if actual == total && limit == total - 1
    ));
    let first_name = used + size_of::<FaceMetadata>() + size_of::<LocalizedFamilyName>();
    let first_family = first_name + "潮汐zh-Hant".len();
    assert!(matches!(
        parse(first_name + "潮汐".len() - 1),
        Err(Error::Limit(LimitExceeded { actual, .. })) if actual == first_name + "潮汐".len()
    ));
    assert!(matches!(
        parse(first_family - 1),
        Err(Error::Limit(LimitExceeded { actual, .. })) if actual == first_family
    ));
}

#[test]
fn primary_names_check_repeated_strings_before_reading_later_records() {
    let mut table = names(&[
        (name_id::POST_SCRIPT_NAME, "Repeat-Regular"),
        (name_id::TYPOGRAPHIC_FAMILY, "Repeat"),
    ]);
    let alias = table[18..30].repeat(128);
    table.splice(30..30, alias);
    put_u16(&mut table, 2, 130);
    put_u16(&mut table, 4, 6 + 130 * 12);
    let bytes = sfnt(&[(*b"name", table)]);
    let raw = RawFace::parse(&bytes, 0).unwrap();

    let checks = Cell::new(0);
    let control = CheckpointFn::new(|stage| {
        assert_eq!(stage, Stage::Admission);
        checks.set(checks.get() + 1);
        if checks.get() > 1 {
            return Err(Abort::Cancelled);
        }
        Ok(())
    });
    let used = 19;
    let alias_bytes = size_of::<LocalizedFamilyName>() + "Repeat".len();
    let actual = used + size_of::<FaceMetadata>() + 2 * alias_bytes + "en-US".len();
    assert!(matches!(
        FaceMetadata::parse_primary(&raw, None, used, actual - 1, &control, Stage::Admission),
        Err(Error::Limit(LimitExceeded {
            resource: ResourceKind::MetadataBytes,
            actual: charged,
            limit,
        })) if charged == actual && limit == actual - 1
    ));
    assert_eq!(checks.get(), 1);
}

#[test]
fn primary_names_retain_localized_legacy_aliases_absent_from_typographic_group() {
    // Common CJK layout: ID 16 has en-US only, while localized zh-CN lives in ID 1.
    let mut table = names(&[
        (name_id::TYPOGRAPHIC_FAMILY, "SimSun"),
        (name_id::FAMILY, "SimSun"),
        (name_id::FAMILY, "宋体"),
        (name_id::POST_SCRIPT_NAME, "SimSun"),
    ]);
    // Set language ID on record 2 ("宋体") to Windows zh-CN (0x0804).
    put_u16(&mut table, 6 + 2 * 12 + 4, 0x0804);
    let bytes = sfnt(&[(*b"name", table)]);
    let raw = RawFace::parse(&bytes, 0).unwrap();
    let metadata =
        FaceMetadata::parse_primary(&raw, None, 0, usize::MAX, &NoopCheckpoint, Stage::Admission)
            .unwrap()
            .unwrap();
    let families: Vec<_> = metadata
        .families
        .iter()
        .map(|f| (f.name.as_str(), f.language.as_deref(), f.kind))
        .collect();
    assert_eq!(
        families,
        [
            ("SimSun", Some("en-US"), FamilyNameKind::Typographic),
            ("宋体", Some("zh-Hans-CN"), FamilyNameKind::Legacy),
        ]
    );
    assert!(metadata.matches_family("SimSun"));
    assert!(metadata.matches_family("宋体"));
}
