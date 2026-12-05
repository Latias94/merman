//! Localized names from the OpenType name table, including its format 1 language tags.

use crate::budget::{ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{FamilyNameKind, LocalizedFamilyName};
use ttf_parser::name_id;
use ttf_parser::{Language, PlatformId, name::Name};

mod language_tags;

fn mac_roman_name(name: &Name<'_>) -> bool {
    name.platform_id == PlatformId::Macintosh && name.encoding_id == 0
}

/// Reads the primary family group and the first supported PostScript record.
pub(crate) type PrimaryNames<'a> = (Vec<(Name<'a>, String)>, String);

pub(crate) fn primary<'a>(
    raw: &ttf_parser::RawFace<'a>,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Option<PrimaryNames<'a>>, Error> {
    let Some(table) = raw
        .table(ttf_parser::Tag::from_bytes(b"name"))
        .and_then(ttf_parser::name::Table::parse)
    else {
        return Ok(None);
    };
    let mut families = Vec::new();
    for id in [name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY] {
        let mut roman = None;
        for (index, name) in table.names.into_iter().enumerate() {
            if index % 64 == 0 {
                control.check(stage)?;
            }
            if name.name_id != id {
                continue;
            }
            if let Some(value) = name.to_string() {
                families.push((name, value));
            } else if roman.is_none() && mac_roman_name(&name) {
                roman = Some(name);
            }
        }
        let english = families
            .iter()
            .position(|(name, _)| name.language() == Language::English_UnitedStates);
        if let Some(index) = english {
            families.swap(0, index);
        } else if let Some(name) = roman {
            families.push((name, primary_mac_roman(name.name)));
            if name.language() == Language::English_UnitedStates {
                let last = families.len() - 1;
                families.swap(0, last);
            }
        }
        if !families.is_empty() {
            break;
        }
    }
    if families.is_empty() {
        return Ok(None);
    }
    for (index, name) in table.names.into_iter().enumerate() {
        if index % 64 == 0 {
            control.check(stage)?;
        }
        if name.name_id == name_id::POST_SCRIPT_NAME {
            if name.is_unicode() {
                return Ok(name.to_string().map(|value| (families, value)));
            }
            if mac_roman_name(&name) {
                return Ok(Some((families, primary_mac_roman(name.name))));
            }
        }
    }
    Ok(None)
}

pub(crate) fn primary_family(record: Name<'_>, name: String) -> LocalizedFamilyName {
    let platform = match record.platform_id {
        PlatformId::Macintosh => 1,
        PlatformId::Windows => 3,
        _ => 0,
    };
    LocalizedFamilyName {
        name,
        language: language_tags::legacy_tag(platform, record.language_id).map(str::to_owned),
        kind: if record.name_id == name_id::TYPOGRAPHIC_FAMILY {
            FamilyNameKind::Typographic
        } else {
            FamilyNameKind::Legacy
        },
    }
}

fn primary_mac_roman(data: &[u8]) -> String {
    data.iter()
        .map(|&byte| match byte {
            0x11..=0x14 => ['⌘', '⇧', '⌥', '⌃'][usize::from(byte) - 0x11],
            byte if byte.is_ascii() => char::from(byte),
            byte => MAC_ROMAN[usize::from(byte) - 128],
        })
        .collect()
}

pub(crate) fn read(
    table: &[u8],
    mut used: usize,
    limit: usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<(Vec<LocalizedFamilyName>, Option<String>), Error> {
    let Some(records) = Records::parse(table) else {
        return Ok((Vec::new(), None));
    };
    let mut families = Vec::new();
    let mut post_script_name = None;
    for (index, record) in records.names.as_chunks::<12>().0.iter().enumerate() {
        if index % 64 == 0 {
            control.check(stage)?;
        }
        let id = be_u16(&record[6..]);
        let kind = match id {
            name_id::TYPOGRAPHIC_FAMILY => Some(FamilyNameKind::Typographic),
            name_id::FAMILY => Some(FamilyNameKind::Legacy),
            name_id::WWS_FAMILY => Some(FamilyNameKind::WeightStretchStyle),
            name_id::POST_SCRIPT_NAME if post_script_name.is_none() => None,
            _ => continue,
        };
        let platform = be_u16(record);
        let encoding = be_u16(&record[2..]);
        let Some(data) = records.string(&record[8..]) else {
            continue;
        };
        let name = match (platform, encoding) {
            (0, _) | (3, 0 | 1 | 10) => utf16(data),
            (1, 0) => Some(mac_roman(data)),
            _ => None,
        };
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            continue;
        };
        used = used.saturating_add(name.len());
        if let Some(kind) = kind {
            let language = records.language(platform, be_u16(&record[4..]));
            used = used
                .saturating_add(size_of::<LocalizedFamilyName>())
                .saturating_add(language.as_ref().map_or(0, String::len));
            check_limit(ResourceKind::MetadataBytes, used, limit)?;
            families.push(LocalizedFamilyName {
                name,
                language,
                kind,
            });
        } else {
            check_limit(ResourceKind::MetadataBytes, used, limit)?;
            post_script_name = Some(name);
        }
    }
    families.sort_by_key(|family| {
        let rank = match family.kind {
            FamilyNameKind::Typographic => 0,
            FamilyNameKind::Legacy => 1,
            FamilyNameKind::WeightStretchStyle => 2,
        };
        (rank, family.language.as_deref() != Some("en-US"))
    });
    Ok((families, post_script_name))
}

struct Records<'a> {
    names: &'a [u8],
    tags: &'a [[u8; 4]],
    storage: &'a [u8],
}

impl<'a> Records<'a> {
    fn parse(table: &'a [u8]) -> Option<Self> {
        let (header, tail) = table.split_at_checked(6)?;
        let format = be_u16(header);
        let names_len = usize::from(be_u16(&header[2..])) * 12;
        let storage_offset = usize::from(be_u16(&header[4..]));
        let (names, rest) = tail.split_at_checked(names_len)?;
        let (tags, tag_bytes) = match format {
            0 => (&[][..], 0),
            1 => {
                let (count, tail) = rest.split_at_checked(2)?;
                let size = usize::from(be_u16(count)) * 4;
                (tail.get(..size)?.as_chunks::<4>().0, 2 + size)
            }
            _ => return None,
        };
        if storage_offset < 6 + names_len + tag_bytes {
            return None;
        }
        Some(Self {
            names,
            tags,
            storage: table.get(storage_offset..)?,
        })
    }

    fn string(&self, range: &[u8]) -> Option<&[u8]> {
        let length = usize::from(be_u16(range));
        let offset = usize::from(be_u16(&range[2..]));
        self.storage.get(offset..offset + length)
    }

    fn language(&self, platform: u16, id: u16) -> Option<String> {
        if id >= 0x8000 {
            let bytes = self.string(self.tags.get(usize::from(id - 0x8000))?)?;
            return utf16(bytes).filter(|tag| !tag.is_empty());
        }
        language_tags::legacy_tag(platform, id).map(str::to_owned)
    }
}

fn be_u16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn utf16(bytes: &[u8]) -> Option<String> {
    let (units, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    char::decode_utf16(units.iter().copied().map(u16::from_be_bytes))
        .collect::<Result<String, _>>()
        .ok()
}

fn mac_roman(data: &[u8]) -> String {
    data.iter()
        .map(|&byte| {
            if byte.is_ascii() {
                char::from(byte)
            } else {
                MAC_ROMAN[usize::from(byte) - 128]
            }
        })
        .collect()
}

#[cfg(all(
    feature = "platform-query",
    any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd"
    )
))]
pub(crate) fn has_post_script_name(table: &[u8], expected: &str) -> bool {
    Records::parse(table).is_some_and(|records| {
        records.names.as_chunks::<12>().0.iter().any(|record| {
            if be_u16(&record[6..]) != name_id::POST_SCRIPT_NAME {
                return false;
            }
            let Some(data) = records.string(&record[8..]) else {
                return false;
            };
            match (be_u16(record), be_u16(&record[2..])) {
                (0, _) | (3, 0 | 1 | 10) => {
                    let (units, remainder) = data.as_chunks::<2>();
                    remainder.is_empty()
                        && units
                            .iter()
                            .copied()
                            .map(u16::from_be_bytes)
                            .eq(expected.encode_utf16())
                }
                (1, 0) => data == expected.as_bytes(),
                _ => false,
            }
        })
    })
}

// Macintosh Roman code points for bytes 0x80 through 0xff.
const MAC_ROMAN: [char; 128] = [
    '\u{c4}', '\u{c5}', '\u{c7}', '\u{c9}', '\u{d1}', '\u{d6}', '\u{dc}', '\u{e1}', '\u{e0}',
    '\u{e2}', '\u{e4}', '\u{e3}', '\u{e5}', '\u{e7}', '\u{e9}', '\u{e8}', '\u{ea}', '\u{eb}',
    '\u{ed}', '\u{ec}', '\u{ee}', '\u{ef}', '\u{f1}', '\u{f3}', '\u{f2}', '\u{f4}', '\u{f6}',
    '\u{f5}', '\u{fa}', '\u{f9}', '\u{fb}', '\u{fc}', '\u{2020}', '\u{b0}', '\u{a2}', '\u{a3}',
    '\u{a7}', '\u{2022}', '\u{b6}', '\u{df}', '\u{ae}', '\u{a9}', '\u{2122}', '\u{b4}', '\u{a8}',
    '\u{2260}', '\u{c6}', '\u{d8}', '\u{221e}', '\u{b1}', '\u{2264}', '\u{2265}', '\u{a5}',
    '\u{b5}', '\u{2202}', '\u{2211}', '\u{220f}', '\u{3c0}', '\u{222b}', '\u{aa}', '\u{ba}',
    '\u{3a9}', '\u{e6}', '\u{f8}', '\u{bf}', '\u{a1}', '\u{ac}', '\u{221a}', '\u{192}', '\u{2248}',
    '\u{2206}', '\u{ab}', '\u{bb}', '\u{2026}', '\u{a0}', '\u{c0}', '\u{c3}', '\u{d5}', '\u{152}',
    '\u{153}', '\u{2013}', '\u{2014}', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}', '\u{f7}',
    '\u{25ca}', '\u{ff}', '\u{178}', '\u{2044}', '\u{20ac}', '\u{2039}', '\u{203a}', '\u{fb01}',
    '\u{fb02}', '\u{2021}', '\u{b7}', '\u{201a}', '\u{201e}', '\u{2030}', '\u{c2}', '\u{ca}',
    '\u{c1}', '\u{cb}', '\u{c8}', '\u{cd}', '\u{ce}', '\u{cf}', '\u{cc}', '\u{d3}', '\u{d4}',
    '\u{f8ff}', '\u{d2}', '\u{da}', '\u{db}', '\u{d9}', '\u{131}', '\u{2c6}', '\u{2dc}', '\u{af}',
    '\u{2d8}', '\u{2d9}', '\u{2da}', '\u{b8}', '\u{2dd}', '\u{2db}', '\u{2c7}',
];
