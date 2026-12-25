//! Localized names from the OpenType name table, including its format 1 language tags.

use std::char::DecodeUtf16Error;

use crate::budget::{ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{FamilyNameKind, LocalizedFamilyName};
use crate::sfnt::name_id;

mod language_tags;
#[cfg(test)]
mod tests;

const ENGLISH_US: &str = "en-US";

/// Reads the primary family group and the first supported PostScript record.
pub(crate) type PrimaryNames = (Vec<LocalizedFamilyName>, String);

pub(crate) fn primary(
    table: &[u8],
    mut used: usize,
    limit: usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Option<PrimaryNames>, Error> {
    let Some(records) = Records::parse(table) else {
        return Ok(None);
    };
    let mut families: Vec<LocalizedFamilyName> = Vec::new();
    for (id, kind) in [
        (name_id::TYPOGRAPHIC_FAMILY, FamilyNameKind::Typographic),
        (name_id::FAMILY, FamilyNameKind::Legacy),
    ] {
        let had_typographic = !families.is_empty();
        let mut roman = None;
        for (index, record) in records.names.iter().enumerate() {
            if index % 64 == 0 {
                control.check(stage)?;
            }
            if be_u16(&record[6..]) != id {
                continue;
            }
            let Some(text) = records.text(record) else {
                continue;
            };
            if had_typographic {
                // Keep localized legacy aliases whose language is absent from the typographic
                // group (common in CJK fonts where ID 16 is en-US only and localized names live
                // in ID 1).
                if matches!(text, Text::MacRoman(_)) {
                    continue;
                }
                let Some(language) = records
                    .language(record)
                    .and_then(|tag| tag.decode(tag.min_len()))
                else {
                    continue;
                };
                if families.iter().any(|existing| {
                    existing
                        .language
                        .as_deref()
                        .is_some_and(|tag| tag.eq_ignore_ascii_case(&language))
                }) {
                    continue;
                }
                let Some(family) = records.family(record, kind, text, &mut used, limit)? else {
                    continue;
                };
                if !families
                    .iter()
                    .any(|existing| unicase::eq(existing.name.as_str(), family.name.as_str()))
                {
                    families.push(family);
                }
            } else if matches!(text, Text::MacRoman(_)) {
                roman.get_or_insert((record, text));
            } else if let Some(family) = records.family(record, kind, text, &mut used, limit)? {
                families.push(family);
            }
        }
        if !had_typographic {
            if let Some(index) = families.iter().position(is_english_us) {
                families.swap(0, index);
            } else if let Some((record, text)) = roman
                && let Some(family) = records.family(record, kind, text, &mut used, limit)?
            {
                let english = is_english_us(&family);
                let index = families.len();
                families.push(family);
                if english {
                    families.swap(0, index);
                }
            }
        }
    }
    if families.is_empty() {
        return Ok(None);
    }
    for (index, record) in records.names.iter().enumerate() {
        if index % 64 == 0 {
            control.check(stage)?;
        }
        if be_u16(&record[6..]) == name_id::POST_SCRIPT_NAME
            && let Some(text) = records.text(record)
        {
            return Ok(text
                .decode_bounded(&mut used, limit)?
                .map(|name| (families, name)));
        }
    }
    Ok(None)
}

fn family_kind(id: u16) -> Option<FamilyNameKind> {
    match id {
        name_id::TYPOGRAPHIC_FAMILY => Some(FamilyNameKind::Typographic),
        name_id::FAMILY => Some(FamilyNameKind::Legacy),
        name_id::WWS_FAMILY => Some(FamilyNameKind::WeightStretchStyle),
        _ => None,
    }
}

fn is_english_us(family: &LocalizedFamilyName) -> bool {
    family
        .language
        .as_deref()
        .is_some_and(|tag| tag.eq_ignore_ascii_case(ENGLISH_US))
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
    for (index, record) in records.names.iter().enumerate() {
        if index % 64 == 0 {
            control.check(stage)?;
        }
        let id = be_u16(&record[6..]);
        let kind = family_kind(id);
        if kind.is_none() && (id != name_id::POST_SCRIPT_NAME || post_script_name.is_some()) {
            continue;
        }
        let Some(text) = records.text(record) else {
            continue;
        };
        if let Some(kind) = kind {
            if let Some(family) = records.family(record, kind, text, &mut used, limit)? {
                families.push(family);
            }
        } else {
            post_script_name = text.decode_bounded(&mut used, limit)?;
        }
    }
    families.sort_by_key(|family| {
        let rank = match family.kind {
            FamilyNameKind::Typographic => 0,
            FamilyNameKind::Legacy => 1,
            FamilyNameKind::WeightStretchStyle => 2,
        };
        (rank, !is_english_us(family))
    });
    Ok((families, post_script_name))
}

pub(crate) struct Records<'a> {
    names: &'a [[u8; 12]],
    tags: &'a [[u8; 4]],
    storage: &'a [u8],
}

impl<'a> Records<'a> {
    pub(crate) fn parse(table: &'a [u8]) -> Option<Self> {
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
            names: names.as_chunks::<12>().0,
            tags,
            storage: table.get(storage_offset..)?,
        })
    }

    fn string(&self, range: &[u8]) -> Option<&'a [u8]> {
        let length = usize::from(be_u16(range));
        let offset = usize::from(be_u16(&range[2..]));
        self.storage.get(offset..offset + length)
    }

    fn text(&self, record: &[u8; 12]) -> Option<Text<'a>> {
        let data = self.string(&record[8..])?;
        match (be_u16(record), be_u16(&record[2..])) {
            (0, _) | (3, 0 | 1 | 10) => Text::utf16(data),
            (1, 0) if !data.is_empty() => Some(Text::MacRoman(data)),
            _ => None,
        }
    }

    fn language(&self, record: &[u8; 12]) -> Option<Text<'a>> {
        let id = be_u16(&record[4..]);
        if id >= 0x8000 {
            let bytes = self.string(self.tags.get(usize::from(id - 0x8000))?)?;
            return Text::utf16(bytes);
        }
        language_tags::legacy_tag(be_u16(record), id).map(Text::Utf8)
    }

    fn family(
        &self,
        record: &[u8; 12],
        kind: FamilyNameKind,
        text: Text<'_>,
        used: &mut usize,
        limit: usize,
    ) -> Result<Option<LocalizedFamilyName>, Error> {
        let mut family_bytes = used.saturating_add(size_of::<LocalizedFamilyName>());
        let Some(name) = text.decode_bounded(&mut family_bytes, limit)? else {
            return Ok(None);
        };
        let language = self
            .language(record)
            .map(|tag| tag.decode_bounded(&mut family_bytes, limit))
            .transpose()?
            .flatten();
        *used = family_bytes;
        Ok(Some(LocalizedFamilyName {
            name,
            language,
            kind,
        }))
    }

    #[cfg_attr(
        not(all(feature = "platform-query", target_os = "android")),
        allow(dead_code)
    )]
    pub(crate) fn all_post_script_names(
        &self,
        used: &mut usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        for (index, record) in self.names.iter().enumerate() {
            if index % 64 == 0 {
                control.check(stage)?;
            }
            if be_u16(&record[6..]) != name_id::POST_SCRIPT_NAME {
                continue;
            }
            let Some(text) = self.text(record) else {
                continue;
            };
            let mut candidate_used = used.saturating_add(size_of::<String>());
            let Some(decoded) = text.decode_bounded(&mut candidate_used, limit)? else {
                continue;
            };
            if !decoded.is_empty() && !names.iter().any(|existing: &String| existing == &decoded) {
                *used = candidate_used;
                names.push(decoded);
            }
        }
        Ok(names)
    }

    pub(crate) fn extra_post_script_names(
        &self,
        primary: Option<&str>,
        used: &mut usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Box<[String]>, Error> {
        let mut names = Vec::new();
        for (index, record) in self.names.iter().enumerate() {
            if index % 64 == 0 {
                control.check(stage)?;
            }
            if be_u16(&record[6..]) != name_id::POST_SCRIPT_NAME {
                continue;
            }
            let Some(text) = self.text(record) else {
                continue;
            };
            // Compare without allocating before decoding so exact-fit `max_metadata_bytes`
            // budgets never fail when re-checking the already-recorded primary name or duplicates.
            if primary.is_some_and(|existing| text_matches_str(&text, existing))
                || names
                    .iter()
                    .any(|existing: &String| text_matches_str(&text, existing))
            {
                continue;
            }
            let mut scratch_used = 0usize;
            let Some(decoded) = text.decode_bounded(&mut scratch_used, limit)? else {
                continue;
            };
            if decoded.is_empty()
                || primary.is_some_and(|existing| existing == decoded)
                || names.iter().any(|existing: &String| existing == &decoded)
            {
                continue;
            }
            let next_used = used
                .saturating_add(size_of::<String>())
                .saturating_add(decoded.len());
            check_limit(ResourceKind::MetadataBytes, next_used, limit)?;
            *used = next_used;
            names.push(decoded);
        }
        Ok(names.into_boxed_slice())
    }

    #[cfg(all(feature = "platform-query", target_os = "android"))]
    pub(crate) fn all_family_names(
        &self,
        used: &mut usize,
        limit: usize,
    ) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        for id in [
            name_id::TYPOGRAPHIC_FAMILY,
            name_id::FAMILY,
            name_id::WWS_FAMILY,
        ] {
            for record in self.names {
                if be_u16(&record[6..]) != id {
                    continue;
                }
                let Some(text) = self.text(record) else {
                    continue;
                };
                let mut candidate_used = used.saturating_add(size_of::<String>());
                let Some(decoded) = text.decode_bounded(&mut candidate_used, limit)? else {
                    continue;
                };
                if !names
                    .iter()
                    .any(|existing: &String| unicase::eq(existing, &decoded))
                {
                    *used = candidate_used;
                    names.push(decoded);
                }
            }
        }
        Ok(names)
    }

    #[cfg(any(
        test,
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(windows, target_vendor = "apple", target_os = "android")
        )
    ))]
    pub(crate) fn find_name(
        &self,
        id: u16,
        prefer_english: bool,
        accept: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let find = |english_only: bool| {
            self.names
                .iter()
                .filter(|record| {
                    be_u16(&record[6..]) == id
                        && (!english_only || self.language(record).is_some_and(Text::is_english_us))
                })
                .filter_map(|record| {
                    let text = self.text(record)?;
                    text.decode(text.min_len())
                })
                .find(|name| accept(name))
        };
        if prefer_english && let Some(name) = find(true) {
            return Some(name);
        }
        find(false)
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(windows, target_vendor = "apple")
    ))]
    pub(crate) fn localized_families_bounded(
        &self,
        mut used: usize,
        limit: usize,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<(Vec<LocalizedFamilyName>, usize), Error> {
        let mut families = Vec::new();
        let mut seen: std::collections::HashSet<(
            FamilyNameKind,
            Option<String>,
            unicase::UniCase<String>,
        )> = std::collections::HashSet::new();
        for (index, record) in self.names.iter().enumerate() {
            if index.is_multiple_of(32)
                && let Some(control) = control
            {
                control.check(stage)?;
            }
            let Some(kind) = family_kind(be_u16(&record[6..])) else {
                continue;
            };
            let Some(text) = self.text(record) else {
                continue;
            };
            let Some(name) = text.decode(text.min_len()) else {
                continue;
            };
            let language = self
                .language(record)
                .and_then(|tag| tag.decode(tag.min_len()));
            let key = (kind, language.clone(), unicase::UniCase::new(name.clone()));
            if !seen.insert(key) {
                continue;
            }
            let cost = size_of::<LocalizedFamilyName>()
                .saturating_add(name.len())
                .saturating_add(language.as_deref().map_or(0, str::len));
            used = used.saturating_add(cost);
            check_limit(ResourceKind::MetadataBytes, used, limit)?;
            families.push(LocalizedFamilyName {
                name,
                language,
                kind,
            });
        }
        families.sort_by_key(|family| {
            let rank = match family.kind {
                FamilyNameKind::Typographic => 0,
                FamilyNameKind::Legacy => 1,
                FamilyNameKind::WeightStretchStyle => 2,
            };
            (rank, !is_english_us(family))
        });
        Ok((families, used))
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
    pub(crate) fn has_family_name(&self, expected: &str) -> bool {
        self.names.iter().any(|record| {
            family_kind(be_u16(&record[6..])).is_some()
                && self.text(record).is_some_and(|text| {
                    text.decode(text.min_len())
                        .is_some_and(|name| unicase::eq(name.as_str(), expected))
                })
        })
    }
}

#[derive(Clone, Copy)]
enum Text<'a> {
    Utf16(&'a [[u8; 2]]),
    MacRoman(&'a [u8]),
    Utf8(&'a str),
}

impl<'a> Text<'a> {
    fn utf16(bytes: &'a [u8]) -> Option<Self> {
        let (units, remainder) = bytes.as_chunks::<2>();
        (!units.is_empty() && remainder.is_empty()).then_some(Self::Utf16(units))
    }

    fn min_len(self) -> usize {
        match self {
            Self::Utf16(units) => units.len(),
            Self::MacRoman(bytes) => bytes.len(),
            Self::Utf8(text) => text.len(),
        }
    }

    fn decode(self, capacity: usize) -> Option<String> {
        let mut value = String::with_capacity(capacity);
        match self {
            Self::Utf16(units) => {
                for ch in utf16_chars(units) {
                    value.push(ch.ok()?);
                }
            }
            Self::MacRoman(bytes) => value.extend(bytes.iter().copied().map(mac_roman_char)),
            Self::Utf8(text) => value.push_str(text),
        }
        Some(value)
    }

    fn decode_bounded(self, used: &mut usize, limit: usize) -> Result<Option<String>, Error> {
        check_limit(
            ResourceKind::MetadataBytes,
            used.saturating_add(self.min_len()),
            limit,
        )?;
        let len = match self {
            Self::Utf16(units) => {
                let Ok(len) =
                    utf16_chars(units).try_fold(0, |len, ch| ch.map(|ch| len + ch.len_utf8()))
                else {
                    return Ok(None);
                };
                len
            }
            Self::MacRoman(bytes) => bytes
                .iter()
                .copied()
                .map(|byte| mac_roman_char(byte).len_utf8())
                .sum(),
            Self::Utf8(text) => text.len(),
        };
        let actual = used.saturating_add(len);
        check_limit(ResourceKind::MetadataBytes, actual, limit)?;
        *used = actual;
        Ok(self.decode(len))
    }

    #[cfg(any(
        test,
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(windows, target_vendor = "apple", target_os = "android")
        )
    ))]
    fn is_english_us(self) -> bool {
        match self {
            Self::Utf16(units) => {
                units.len() == ENGLISH_US.len()
                    && units
                        .iter()
                        .zip(ENGLISH_US.as_bytes())
                        .all(|(&[hi, lo], letter)| hi == 0 && lo.eq_ignore_ascii_case(letter))
            }
            Self::MacRoman(_) => false,
            Self::Utf8(text) => text.eq_ignore_ascii_case(ENGLISH_US),
        }
    }
}

fn be_u16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn utf16_chars(units: &[[u8; 2]]) -> impl Iterator<Item = Result<char, DecodeUtf16Error>> {
    char::decode_utf16(units.iter().copied().map(u16::from_be_bytes))
}

fn mac_roman_char(byte: u8) -> char {
    match byte {
        0x11..=0x14 => ['⌘', '⇧', '⌥', '⌃'][usize::from(byte) - 0x11],
        byte if byte.is_ascii() => char::from(byte),
        byte => MAC_ROMAN[usize::from(byte) - 128],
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
pub(crate) fn has_family_name(table: &[u8], expected: &str) -> bool {
    Records::parse(table).is_some_and(|records| records.has_family_name(expected))
}

fn text_matches_str(text: &Text<'_>, expected: &str) -> bool {
    match text {
        Text::Utf16(units) => units
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .eq(expected.encode_utf16()),
        Text::MacRoman(bytes) => bytes
            .iter()
            .copied()
            .map(mac_roman_char)
            .eq(expected.chars()),
        Text::Utf8(text) => *text == expected,
    }
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd"
    )
))]
pub(crate) fn post_script_record_matches(
    platform_id: u16,
    encoding_id: u16,
    bytes: &[u8],
    expected: &str,
) -> bool {
    let text = match (platform_id, encoding_id) {
        (0, _) | (3, 0 | 1 | 10) => Text::utf16(bytes),
        (1, 0) if !bytes.is_empty() => Some(Text::MacRoman(bytes)),
        _ => None,
    };
    text.is_some_and(|text| text_matches_str(&text, expected))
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
pub(crate) fn has_post_script_name(table: &[u8], expected: &str) -> bool {
    Records::parse(table).is_some_and(|records| {
        records.names.iter().any(|record| {
            if be_u16(&record[6..]) != name_id::POST_SCRIPT_NAME {
                return false;
            }
            match records.text(record) {
                Some(Text::Utf8(_)) | None => false,
                Some(text) => text_matches_str(&text, expected),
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
