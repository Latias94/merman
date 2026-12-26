//! Internal OpenType / SFNT table parsing backed by `read-fonts`.

use std::num::NonZeroU16;

mod assemble;
pub(crate) use assemble::MAX_TABLES;
pub(crate) use assemble::from_ranges;
#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
pub(crate) use assemble::{HEADER_LEN, TABLE_RECORD_LEN, from_tables};

use read_fonts::TableRecord;
use read_fonts::tables::cmap::{Cmap, CmapSubtable, EncodingRecord, PlatformId};
use read_fonts::tables::fvar::{Fvar, VariationAxisRecord};
use read_fonts::tables::head::Head;
use read_fonts::tables::hhea::Hhea;
use read_fonts::tables::hmtx::Hmtx;
use read_fonts::tables::maxp::Maxp;
use read_fonts::tables::os2::{Os2, SelectionFlags};
use read_fonts::types::{GlyphId, MajorMinor, Version16Dot16};
use read_fonts::{FontData, FontRead, FontRef};

pub(crate) use read_fonts::types::Tag;

use crate::face::{FontStretch, FontStyle, FontWeight, VariationAxis};

pub(crate) mod name_id {
    pub(crate) const FAMILY: u16 = 1;
    #[cfg(test)]
    pub(crate) const FULL_NAME: u16 = 4;
    pub(crate) const POST_SCRIPT_NAME: u16 = 6;
    pub(crate) const TYPOGRAPHIC_FAMILY: u16 = 16;
    pub(crate) const WWS_FAMILY: u16 = 21;
}

#[cfg(any(
    all(
        any(feature = "fs", feature = "system-scan", feature = "platform-query"),
        not(target_family = "wasm")
    ),
    test
))]
pub(crate) fn is_sfnt_version(tag: &[u8]) -> bool {
    matches!(tag, b"\0\x01\0\0" | b"true" | b"OTTO" | b"typ1")
}

#[cfg(any(
    all(
        any(feature = "fs", feature = "system-scan", feature = "platform-query"),
        not(target_family = "wasm")
    ),
    test
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TtcHeaderInfo {
    pub(crate) count: u32,
    pub(crate) offsets_start: u64,
}

#[cfg(any(
    all(
        any(feature = "fs", feature = "system-scan", feature = "platform-query"),
        not(target_family = "wasm")
    ),
    test
))]
impl TtcHeaderInfo {
    pub(crate) fn offsets_end(self) -> Option<u64> {
        self.offsets_start
            .checked_add(u64::from(self.count).checked_mul(4)?)
    }
}

#[cfg(any(
    all(
        any(feature = "fs", feature = "system-scan", feature = "platform-query"),
        not(target_family = "wasm")
    ),
    test
))]
#[derive(Debug)]
pub(crate) enum TtcError<E> {
    Invalid(&'static str),
    Reader(E),
}

/// Parses a TrueType/OpenType collection (`ttcf`) header, supporting both legacy v1.0/v2.0
/// headers and extended TTC v1.1/v2.1 face offset directories.
#[cfg(any(
    all(
        any(feature = "fs", feature = "system-scan", feature = "platform-query"),
        not(target_family = "wasm")
    ),
    test
))]
pub(crate) fn read_ttc_directory_header<E>(
    header: &[u8; 12],
    file_len: u64,
    mut read_u32: impl FnMut(u64) -> Result<u32, E>,
) -> Result<TtcHeaderInfo, TtcError<E>> {
    if &header[..4] != b"ttcf" {
        return Err(TtcError::Invalid("invalid collection header"));
    }
    let major = u16::from_be_bytes([header[4], header[5]]);
    let minor = u16::from_be_bytes([header[6], header[7]]);
    if !matches!(major, 1 | 2) {
        return Err(TtcError::Invalid("invalid collection version"));
    }
    let legacy_count = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
    let (count, offsets_start) = if minor != 0 {
        // TTC 1.1 and 2.1 append a second index after the legacy offsets (and v2.x DSIG fields).
        let legacy_end = u64::from(legacy_count)
            .checked_mul(4)
            .and_then(|size| size.checked_add(12))
            .ok_or(TtcError::Invalid("collection directory offset overflow"))?;
        let count_pos = legacy_end
            .checked_add(if major == 2 { 12 } else { 0 })
            .ok_or(TtcError::Invalid("collection directory offset overflow"))?;
        if count_pos.checked_add(4).is_none_or(|end| end > file_len) {
            return Err(TtcError::Invalid("truncated collection extended header"));
        }
        let ext_count = read_u32(count_pos).map_err(TtcError::Reader)?;
        (ext_count, count_pos + 4)
    } else {
        (legacy_count, 12u64)
    };
    Ok(TtcHeaderInfo {
        count,
        offsets_start,
    })
}

/// Resolves the byte offset of face `index` inside a TrueType/OpenType collection (`ttcf`),
/// handling TTC v1.0, v1.1, v2.0, and v2.1 extended directories.
#[cfg(any(
    all(
        any(feature = "fs", feature = "system-scan", feature = "platform-query"),
        not(target_family = "wasm")
    ),
    test
))]
pub(crate) fn read_ttc_face_offset<E>(
    header: &[u8; 12],
    file_len: u64,
    index: u32,
    mut read_u32: impl FnMut(u64) -> Result<u32, E>,
) -> Result<u64, TtcError<E>> {
    let info = read_ttc_directory_header(header, file_len, &mut read_u32)?;
    let offsets_end = info
        .offsets_end()
        .ok_or(TtcError::Invalid("collection directory length overflow"))?;
    if index >= info.count || offsets_end > file_len {
        return Err(TtcError::Invalid("invalid collection index"));
    }
    let pos = info.offsets_start + u64::from(index) * 4;
    let face_offset = u64::from(read_u32(pos).map_err(TtcError::Reader)?);
    if face_offset < offsets_end {
        return Err(TtcError::Invalid(
            "collection member overlaps the offset directory",
        ));
    }
    if face_offset.checked_add(12).is_none_or(|end| end > file_len) {
        return Err(TtcError::Invalid("truncated collection member header"));
    }
    Ok(face_offset)
}

/// Estimates the minimum TrueType `glyf` table byte length from compact `head`, `maxp`, and
/// `loca` tables without touching or copying the `glyf` payload itself.
///
/// Returns `Some(last_offset)` when `head.indexToLocFormat`, `maxp.numGlyphs`, and `loca` are
/// structurally valid, or `None` conservatively if any table is missing or truncated.
#[cfg(any(test, all(feature = "platform-query", target_vendor = "apple")))]
pub(crate) fn estimate_glyf_min_bytes(head: &[u8], maxp: &[u8], loca: &[u8]) -> Option<usize> {
    if head.len() < 52 || maxp.len() < 6 {
        return None;
    }
    let index_to_loc_format = i16::from_be_bytes([head[50], head[51]]);
    let num_glyphs = usize::from(u16::from_be_bytes([maxp[4], maxp[5]]));
    match index_to_loc_format {
        0 => {
            let last_pos = num_glyphs.checked_mul(2)?;
            let slice = loca.get(last_pos..last_pos.checked_add(2)?)?;
            let units = usize::from(u16::from_be_bytes([slice[0], slice[1]]));
            units.checked_mul(2)
        }
        1 => {
            let last_pos = num_glyphs.checked_mul(4)?;
            let slice = loca.get(last_pos..last_pos.checked_add(4)?)?;
            usize::try_from(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])).ok()
        }
        _ => None,
    }
}

/// Computes the minimum projected standalone SFNT byte length for a disk SFNT/TTC face matching
/// `expected_head` (ignoring `head.checkSumAdjustment` bytes `8..12`) and retaining `retained_tags`.
///
/// Returns `Ok(Some(projected_bytes))` only when at least one face in the disk file matches
/// `expected_head` and contains every tag in `retained_tags`, allowing callers (such as Core Text
/// snapshotting) to reject over-budget faces BEFORE copying huge artwork tables like `sbix`.
/// Returns `Ok(None)` conservatively whenever the disk file does not match or cannot be verified.
#[cfg(any(test, all(feature = "platform-query", target_vendor = "apple")))]
pub(crate) fn projected_disk_face_bytes(
    file: &mut (impl std::io::Read + std::io::Seek),
    file_len: u64,
    expected_head: &[u8],
    retained_tags: &[u32],
    control: &dyn crate::control::Checkpoint,
    stage: crate::control::Stage,
) -> Result<Option<usize>, crate::error::Error> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_TTC_FACES: u32 = 512;

    fn read_exact_at<F: Read + Seek>(
        file: &mut F,
        file_len: u64,
        offset: u64,
        buf: &mut [u8],
    ) -> bool {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > file_len)
        {
            return false;
        }
        file.seek(SeekFrom::Start(offset)).is_ok() && file.read_exact(buf).is_ok()
    }

    control.check(stage)?;
    if expected_head.len() < 12 || file_len < 12 {
        return Ok(None);
    }

    let mut header = [0u8; 12];
    if !read_exact_at(file, file_len, 0, &mut header) {
        return Ok(None);
    }
    let face_offsets: Vec<u64> = if &header[..4] == b"ttcf" {
        let Ok(info) = read_ttc_directory_header(&header, file_len, |pos| {
            let mut word = [0u8; 4];
            if read_exact_at(file, file_len, pos, &mut word) {
                Ok(u32::from_be_bytes(word))
            } else {
                Err(())
            }
        }) else {
            return Ok(None);
        };
        if info.count == 0
            || info.count > MAX_TTC_FACES
            || info.offsets_end().is_none_or(|end| end > file_len)
        {
            return Ok(None);
        }
        let offsets_len = (info.count as usize).saturating_mul(4);
        let mut raw = Vec::new();
        if raw.try_reserve_exact(offsets_len).is_err() {
            return Ok(None);
        }
        raw.resize(offsets_len, 0);
        if !read_exact_at(file, file_len, info.offsets_start, &mut raw) {
            return Ok(None);
        }
        raw.as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u64::from(u32::from_be_bytes(*chunk)))
            .collect()
    } else if is_sfnt_version(&header[..4]) {
        vec![0]
    } else {
        return Ok(None);
    };

    let mut min_projected: Option<usize> = None;
    let mut head_buf = Vec::new();
    if head_buf.try_reserve_exact(expected_head.len()).is_err() {
        return Ok(None);
    }
    head_buf.resize(expected_head.len(), 0);

    for face_offset in face_offsets {
        control.check(stage)?;
        let mut sfnt_header = [0u8; 12];
        if !read_exact_at(file, file_len, face_offset, &mut sfnt_header)
            || !is_sfnt_version(&sfnt_header[..4])
        {
            continue;
        }
        let num_tables = usize::from(u16::from_be_bytes([sfnt_header[4], sfnt_header[5]]));
        if num_tables == 0 || num_tables > MAX_TABLES {
            continue;
        }
        let dir_len = num_tables * 16;
        let mut dir = Vec::new();
        if dir.try_reserve_exact(dir_len).is_err() {
            return Ok(None);
        }
        dir.resize(dir_len, 0);
        let Some(dir_offset) = face_offset.checked_add(12) else {
            continue;
        };
        if !read_exact_at(file, file_len, dir_offset, &mut dir) {
            continue;
        }
        let mut head_entry: Option<(u64, usize)> = None;
        let mut table_lens: Vec<(u32, usize)> = Vec::new();
        if table_lens.try_reserve_exact(num_tables).is_err() {
            return Ok(None);
        }
        for rec in dir.as_chunks::<16>().0 {
            let tag = u32::from_be_bytes([rec[0], rec[1], rec[2], rec[3]]);
            let off = u64::from(u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]));
            let len = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as usize;
            if tag == u32::from_be_bytes(*b"head") {
                head_entry = Some((off, len));
            }
            table_lens.push((tag, len));
        }
        let Some((head_off, head_len)) = head_entry else {
            continue;
        };
        if head_len != expected_head.len()
            || !read_exact_at(file, file_len, head_off, &mut head_buf)
        {
            continue;
        }
        if head_buf[..8] != expected_head[..8] || head_buf[12..] != expected_head[12..] {
            continue;
        }
        table_lens.sort_unstable_by_key(|&(tag, _)| tag);
        let mut projected = assemble::HEADER_LEN.checked_add(
            retained_tags
                .len()
                .saturating_mul(assemble::TABLE_RECORD_LEN),
        );
        let mut all_present = true;
        for &tag in retained_tags {
            let Ok(pos) = table_lens.binary_search_by_key(&tag, |&(t, _)| t) else {
                all_present = false;
                break;
            };
            let len = table_lens[pos].1;
            let padded = len.checked_add(3).map(|n| n & !3);
            projected = projected
                .zip(padded)
                .and_then(|(acc, p)| acc.checked_add(p));
        }
        if all_present {
            let size = projected.unwrap_or(usize::MAX);
            min_projected = Some(min_projected.map_or(size, |prev| prev.min(size)));
        }
    }
    Ok(min_projected)
}

/// Returns the declared number of faces in a TrueType/OpenType font collection (`ttcf`),
/// matching `read-fonts` collection indexing (including TTC 1.1/2.1 extended directories) when
/// complete and falling back to the raw header count for truncated over-limit rejection,
/// or `None` when `data` does not start with a collection header.
pub(crate) fn fonts_in_collection(data: &[u8]) -> Option<u32> {
    if let Ok(collection) = read_fonts::CollectionRef::new(data) {
        return Some(collection.len());
    }
    if data.len() < 12 || &data[..4] != b"ttcf" {
        return None;
    }
    Some(u32::from_be_bytes(*data[8..12].first_chunk()?))
}

/// Low-level SFNT table directory view pointing directly into the backing slice.
#[derive(Clone)]
pub(crate) struct RawFace<'a> {
    font: FontRef<'a>,
}

impl<'a> RawFace<'a> {
    pub(crate) fn parse(data: &'a [u8], index: u32) -> Result<Self, read_fonts::ReadError> {
        FontRef::from_index(data, index).map(|font| Self { font })
    }

    pub(crate) fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        self.table_by_tag(Tag::new(tag))
    }

    pub(crate) fn table_by_tag(&self, tag: Tag) -> Option<&'a [u8]> {
        self.font.table_data(tag).map(|table| table.as_bytes())
    }

    pub(crate) fn table_records(&self) -> &'a [TableRecord] {
        self.font.table_directory.table_records()
    }
}

/// Parsed OS/2 weight, width, and style attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Os2Metrics {
    pub(crate) weight: FontWeight,
    pub(crate) width: FontStretch,
    pub(crate) style: FontStyle,
}

/// Parses OS/2 attributes with OpenType per-version length validation.
pub(crate) fn parse_os2(data: &[u8]) -> Option<Os2Metrics> {
    let os2 = Os2::read(FontData::new(data)).ok()?;
    let min_len = match os2.version() {
        0 => 78,
        1 => 86,
        2..=4 => 96,
        5 => 100,
        _ => return None,
    };
    if data.len() < min_len {
        return None;
    }
    let width = match os2.us_width_class() {
        1 => FontStretch::UltraCondensed,
        2 => FontStretch::ExtraCondensed,
        3 => FontStretch::Condensed,
        4 => FontStretch::SemiCondensed,
        5 => FontStretch::Normal,
        6 => FontStretch::SemiExpanded,
        7 => FontStretch::Expanded,
        8 => FontStretch::ExtraExpanded,
        9 => FontStretch::UltraExpanded,
        _ => FontStretch::Normal,
    };
    let flags = os2.fs_selection();
    let style = if flags.contains(SelectionFlags::ITALIC) {
        FontStyle::Italic
    } else if os2.version() >= 4 && flags.contains(SelectionFlags::OBLIQUE) {
        FontStyle::Oblique
    } else {
        FontStyle::Normal
    };
    Some(Os2Metrics {
        weight: FontWeight(os2.us_weight_class()),
        width,
        style,
    })
}

/// Validates an OpenType `head` table slice.
pub(crate) fn parse_head_valid(data: &[u8]) -> bool {
    let Ok(head) = Head::read(FontData::new(data)) else {
        return false;
    };
    (16..=16384).contains(&head.units_per_em()) && matches!(head.index_to_loc_format(), 0 | 1)
}

/// Validates an OpenType `hhea` table slice and returns `numberOfHMetrics`.
pub(crate) fn parse_hhea_metrics_count(data: &[u8]) -> Option<u16> {
    Hhea::read(FontData::new(data))
        .ok()
        .map(|hhea| hhea.number_of_h_metrics())
}

/// Validates an OpenType `maxp` table slice and returns its nonzero glyph count.
pub(crate) fn parse_maxp_glyph_count(data: &[u8]) -> Option<NonZeroU16> {
    let maxp = Maxp::read(FontData::new(data)).ok()?;
    if !matches!(
        maxp.version(),
        Version16Dot16::VERSION_0_5 | Version16Dot16::VERSION_1_0
    ) {
        return None;
    }
    NonZeroU16::new(maxp.num_glyphs())
}

/// Extracts `(italic_angle, is_monospaced)` from the 32-byte OpenType `post` fixed header.
///
/// Reading the fixed header directly handles `post` version 2.0/2.5 fonts where full table
/// parsing requires trailing glyph-name indices beyond a probed 32-byte prefix.
pub(crate) fn parse_post_header(post: &[u8]) -> Option<(f32, bool)> {
    let header = post.get(..32)?;
    let version = u32::from_be_bytes(*header[0..4].first_chunk()?);
    if !matches!(
        version,
        0x0001_0000 | 0x0002_0000 | 0x0002_5000 | 0x0003_0000 | 0x0004_0000
    ) {
        return None;
    }
    let italic_angle_fixed = i32::from_be_bytes(*header[4..8].first_chunk()?);
    let italic_angle = italic_angle_fixed as f32 / 65536.0;
    let is_fixed_pitch = u32::from_be_bytes(*header[12..16].first_chunk()?) != 0;
    Some((italic_angle, is_fixed_pitch))
}

/// Zero-allocation view over validated `fvar` variation axis records.
#[derive(Clone, Copy)]
pub(crate) struct FvarTable<'a> {
    axes: &'a [VariationAxisRecord],
}

impl<'a> FvarTable<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        let table = Fvar::read(FontData::new(data)).ok()?;
        if table.version() != MajorMinor::VERSION_1_0 {
            return None;
        }
        let axes = table.axes().ok()?;
        if axes.is_empty() {
            return None;
        }
        Some(Self { axes })
    }

    pub(crate) fn len(self) -> u16 {
        self.axes.len() as u16
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = VariationAxis> + 'a {
        self.axes.iter().map(|axis| {
            let default_value = axis.default_value().to_f32();
            VariationAxis {
                tag: axis.axis_tag().to_be_bytes(),
                min_value: axis.min_value().to_f32().min(default_value),
                default_value,
                max_value: axis.max_value().to_f32().max(default_value),
            }
        })
    }
}

/// Returns `true` when `record`/`subtable` is a Unicode-compatible `cmap` encoding.
pub(crate) fn cmap_subtable_is_unicode(
    record: &EncodingRecord,
    subtable: &CmapSubtable<'_>,
) -> bool {
    const WINDOWS_UNICODE_BMP: u16 = 1;
    const WINDOWS_UNICODE_FULL: u16 = 10;

    match record.platform_id() {
        PlatformId::Unicode => true,
        PlatformId::Windows if record.encoding_id() == WINDOWS_UNICODE_BMP => true,
        PlatformId::Windows if record.encoding_id() == WINDOWS_UNICODE_FULL => {
            matches!(
                subtable,
                CmapSubtable::Format12(_) | CmapSubtable::Format13(_)
            )
        }
        _ => false,
    }
}

pub(crate) fn cmap_subtable_is_windows_symbol(record: &EncodingRecord) -> bool {
    record.platform_id() == PlatformId::Windows && record.encoding_id() == 0
}

pub(crate) fn parse_cmap(data: &[u8]) -> Option<Cmap<'_>> {
    Cmap::read(FontData::new(data)).ok()
}

pub(crate) fn cmap_subtables<'a>(
    cmap: &Cmap<'a>,
) -> impl Iterator<Item = (EncodingRecord, CmapSubtable<'a>)> + 'a {
    let offset_data = cmap.offset_data();
    cmap.encoding_records()
        .iter()
        .filter_map(move |record| Some((*record, record.subtable(offset_data).ok()?)))
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    target_vendor = "apple"
))]
pub(crate) fn cmap_has_any_subtable(data: &[u8]) -> bool {
    parse_cmap(data).is_some_and(|cmap| cmap_subtables(&cmap).next().is_some())
}

pub(crate) fn cmap_subtable_count(data: &[u8]) -> Option<usize> {
    parse_cmap(data).map(|cmap| cmap.encoding_records().len())
}

/// Maps `codepoint` through a `cmap` format 2 high-byte subtable, returning a nonzero glyph ID.
fn map_cmap_format2(data: &[u8], codepoint: u32) -> Option<u16> {
    let code_point = u16::try_from(codepoint).ok()?;
    let high_byte = usize::from(code_point >> 8);
    let low_byte = code_point & 0x00ff;
    // Header: format (2) + length (2) + language (2) + subHeaderKeys[256] (512) = 518 bytes.
    const SUB_HEADER_KEYS_OFFSET: usize = 6;
    const SUB_HEADERS_OFFSET: usize = SUB_HEADER_KEYS_OFFSET + 256 * 2;
    const SUB_HEADER_SIZE: usize = 8;

    let keys_bytes = data.get(SUB_HEADER_KEYS_OFFSET..SUB_HEADERS_OFFSET)?;
    let mut max_sub_header_index = 0usize;
    for chunk in keys_bytes.as_chunks::<2>().0 {
        let idx = usize::from(u16::from_be_bytes(*chunk) / 8);
        if idx > max_sub_header_index {
            max_sub_header_index = idx;
        }
    }
    let sub_headers_count = max_sub_header_index.checked_add(1)?;
    let sub_headers_end =
        SUB_HEADERS_OFFSET.checked_add(sub_headers_count.checked_mul(SUB_HEADER_SIZE)?)?;
    if data.len() < sub_headers_end {
        return None;
    }

    let sub_header_index = if code_point <= 0xff {
        0
    } else {
        let key_off = SUB_HEADER_KEYS_OFFSET + high_byte * 2;
        usize::from(u16::from_be_bytes(*data.get(key_off..key_off + 2)?.first_chunk()?) / 8)
    };
    let sh_off = SUB_HEADERS_OFFSET.checked_add(sub_header_index.checked_mul(SUB_HEADER_SIZE)?)?;
    let sh = data.get(sh_off..sh_off + SUB_HEADER_SIZE)?;
    let first_code = u16::from_be_bytes([sh[0], sh[1]]);
    let entry_count = u16::from_be_bytes([sh[2], sh[3]]);
    let id_delta = i16::from_be_bytes([sh[4], sh[5]]);
    let id_range_offset = u16::from_be_bytes([sh[6], sh[7]]);

    let range_end = first_code.checked_add(entry_count)?;
    if low_byte < first_code || low_byte >= range_end {
        return None;
    }
    let index_offset = usize::from(low_byte - first_code).checked_mul(2)?;
    let glyph_off = sh_off
        .checked_add(6)?
        .checked_add(usize::from(id_range_offset))?
        .checked_add(index_offset)?;
    let glyph_bytes = data.get(glyph_off..glyph_off + 2)?;
    let raw_glyph = u16::from_be_bytes([glyph_bytes[0], glyph_bytes[1]]);
    if raw_glyph == 0 {
        return None;
    }
    let mapped =
        u16::try_from((i32::from(raw_glyph) + i32::from(id_delta)).rem_euclid(65536)).ok()?;
    (mapped != 0).then_some(mapped)
}

/// Maps `codepoint` through a `CmapSubtable`, supporting format 2 and skipping format 0 `.notdef`.
pub(crate) fn map_cmap_subtable_codepoint(
    subtable: &CmapSubtable<'_>,
    codepoint: u32,
) -> Option<u16> {
    match subtable {
        CmapSubtable::Format0(item) => item
            .map_codepoint(codepoint)
            .map(|glyph| glyph.to_u32())
            .filter(|&id| id != 0)
            .and_then(|id| u16::try_from(id).ok()),
        CmapSubtable::Format2(item) => map_cmap_format2(item.offset_data().as_bytes(), codepoint),
        other => other
            .map_codepoint(codepoint)
            .and_then(|glyph| u16::try_from(glyph.to_u32()).ok()),
    }
}

/// Validated view of an OpenType face backed either by complete SFNT bytes or probed tables.
#[derive(Clone)]
pub(crate) struct ParsedFace<'a> {
    raw: Option<RawFace<'a>>,
    glyph_count: NonZeroU16,
    number_of_h_metrics: u16,
    hmtx: Option<&'a [u8]>,
    cmap: Option<&'a [u8]>,
    os2: Option<Os2Metrics>,
    post_italic: bool,
    post_monospaced: bool,
}

impl<'a> ParsedFace<'a> {
    pub(crate) fn parse(data: &'a [u8], index: u32) -> Result<Self, &'static str> {
        let raw = RawFace::parse(data, index).map_err(|_| "invalid OpenType table directory")?;
        let head = raw.table(b"head").ok_or("missing head table")?;
        let hhea = raw.table(b"hhea").ok_or("missing hhea table")?;
        let maxp = raw.table(b"maxp").ok_or("missing maxp table")?;
        let mut face = Self::from_raw_tables(
            head,
            hhea,
            maxp,
            raw.table(b"hmtx"),
            raw.table(b"cmap"),
            raw.table(b"OS/2"),
            raw.table(b"post"),
        )?;
        face.raw = Some(raw);
        Ok(face)
    }

    pub(crate) fn from_raw_tables(
        head: &'a [u8],
        hhea: &'a [u8],
        maxp: &'a [u8],
        hmtx: Option<&'a [u8]>,
        cmap: Option<&'a [u8]>,
        os2: Option<&'a [u8]>,
        post: Option<&'a [u8]>,
    ) -> Result<Self, &'static str> {
        if !parse_head_valid(head) {
            return Err("invalid head table");
        }
        let number_of_h_metrics = parse_hhea_metrics_count(hhea).ok_or("invalid hhea table")?;
        let glyph_count = parse_maxp_glyph_count(maxp).ok_or("invalid maxp table")?;
        let os2_metrics = os2.and_then(parse_os2);
        let post_header = post.and_then(parse_post_header);
        Ok(Self {
            raw: None,
            glyph_count,
            number_of_h_metrics,
            hmtx,
            cmap,
            os2: os2_metrics,
            post_italic: post_header.is_some_and(|(angle, _)| angle != 0.0),
            post_monospaced: post_header.is_some_and(|(_, monospaced)| monospaced),
        })
    }

    pub(crate) fn raw_face(&self) -> Option<&RawFace<'a>> {
        self.raw.as_ref()
    }

    pub(crate) fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        self.raw.as_ref().and_then(|raw| raw.table(tag))
    }

    pub(crate) fn number_of_glyphs(&self) -> u16 {
        self.glyph_count.get()
    }

    pub(crate) fn weight(&self) -> FontWeight {
        self.os2.map_or(FontWeight::NORMAL, |os2| os2.weight)
    }

    pub(crate) fn width(&self) -> FontStretch {
        self.os2.map_or(FontStretch::Normal, |os2| os2.width)
    }

    pub(crate) fn style(&self) -> FontStyle {
        self.os2.map_or(FontStyle::Normal, |os2| os2.style)
    }

    pub(crate) fn is_italic(&self) -> bool {
        self.style() == FontStyle::Italic || self.post_italic
    }

    pub(crate) fn is_monospaced(&self) -> bool {
        self.post_monospaced
    }

    pub(crate) fn cmap_bytes(&self) -> Option<&'a [u8]> {
        self.cmap
    }

    pub(crate) fn cmap(&self) -> Option<Cmap<'a>> {
        self.cmap.and_then(parse_cmap)
    }

    pub(crate) fn glyph_index(&self, character: char) -> Option<u16> {
        let cmap = self.cmap()?;
        let cp = u32::from(character);
        for (record, subtable) in cmap_subtables(&cmap) {
            if !cmap_subtable_is_unicode(&record, &subtable) {
                continue;
            }
            if let Some(id) = map_cmap_subtable_codepoint(&subtable, cp) {
                return Some(id);
            }
        }
        None
    }

    pub(crate) fn glyph_hor_advance(&self, glyph_id: u16) -> Option<u16> {
        let hmtx_bytes = self.hmtx?;
        if glyph_id >= self.glyph_count.get() {
            return None;
        }
        let hmtx = Hmtx::read(FontData::new(hmtx_bytes), self.number_of_h_metrics).ok()?;
        hmtx.advance(GlyphId::from(glyph_id))
    }
}

#[cfg(test)]
mod tests {
    use super::{FvarTable, ParsedFace, RawFace, fonts_in_collection};
    use crate::coverage::cmap_covers_character;
    use crate::test_font::{sfnt, tables};

    fn raw_cmap(subtables: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(0u16.to_be_bytes()); // version
        out.extend((subtables.len() as u16).to_be_bytes());
        let mut offset = 4u32 + (subtables.len() as u32) * 8;
        for (platform, encoding, data) in subtables {
            out.extend(platform.to_be_bytes());
            out.extend(encoding.to_be_bytes());
            out.extend(offset.to_be_bytes());
            offset += data.len() as u32;
        }
        for (_, _, data) in subtables {
            out.extend(data);
        }
        out
    }

    fn format4_single(ch: char, glyph: u16) -> Vec<u8> {
        let code = ch as u16;
        let delta = glyph.wrapping_sub(code);
        let mut out = Vec::new();
        out.extend(4u16.to_be_bytes()); // format
        out.extend(32u16.to_be_bytes()); // length
        out.extend(0u16.to_be_bytes()); // language
        out.extend(4u16.to_be_bytes()); // segCountX2 = 2 * 2
        out.extend(2u16.to_be_bytes()); // searchRange
        out.extend(0u16.to_be_bytes()); // entrySelector
        out.extend(2u16.to_be_bytes()); // rangeShift
        out.extend(code.to_be_bytes());
        out.extend(0xFFFFu16.to_be_bytes());
        out.extend(0u16.to_be_bytes()); // reservedPad
        out.extend(code.to_be_bytes());
        out.extend(0xFFFFu16.to_be_bytes());
        out.extend(delta.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend(0u16.to_be_bytes());
        out.extend(0u16.to_be_bytes());
        out
    }

    fn fixed16(value: f32) -> [u8; 4] {
        ((value * 65536.0) as i32).to_be_bytes()
    }

    fn build_fvar(axes: &[([u8; 4], f32, f32, f32)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(1u16.to_be_bytes()); // major
        out.extend(0u16.to_be_bytes()); // minor
        out.extend(16u16.to_be_bytes()); // axesArrayOffset
        out.extend(2u16.to_be_bytes()); // reserved
        out.extend((axes.len() as u16).to_be_bytes());
        out.extend(20u16.to_be_bytes()); // axisSize
        out.extend(0u16.to_be_bytes()); // instanceCount
        out.extend(4u16.to_be_bytes()); // instanceSize
        for &(tag, min, default, max) in axes {
            out.extend(tag);
            out.extend(fixed16(min));
            out.extend(fixed16(default));
            out.extend(fixed16(max));
            out.extend(0u16.to_be_bytes()); // flags
            out.extend(256u16.to_be_bytes()); // axisNameID
        }
        out
    }

    #[test]
    fn fvar_normalizes_inverted_and_out_of_range_axis_bounds() {
        let fvar_bytes = build_fvar(&[
            (*b"wght", 400.0, 200.0, 700.0), // default below min
            (*b"wdth", 75.0, 150.0, 100.0),  // default above max
            (*b"opsz", 72.0, 14.0, 8.0),     // inverted min > max
            (*b"ital", 0.0, 0.0, 0.0),       // fixed axis
            (*b"slnt", -12.0, 0.0, 12.0),    // normal axis
        ]);
        let axes: Vec<_> = FvarTable::parse(&fvar_bytes).unwrap().iter().collect();
        assert_eq!(axes.len(), 5);
        assert_eq!(
            (axes[0].min_value, axes[0].default_value, axes[0].max_value),
            (200.0, 200.0, 700.0)
        );
        assert_eq!(
            (axes[1].min_value, axes[1].default_value, axes[1].max_value),
            (75.0, 150.0, 150.0)
        );
        assert_eq!(
            (axes[2].min_value, axes[2].default_value, axes[2].max_value),
            (14.0, 14.0, 14.0)
        );
        assert_eq!(
            (axes[3].min_value, axes[3].default_value, axes[3].max_value),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(
            (axes[4].min_value, axes[4].default_value, axes[4].max_value),
            (-12.0, 0.0, 12.0)
        );
        for axis in &axes {
            assert!(axis.min_value <= axis.default_value);
            assert!(axis.default_value <= axis.max_value);
            let _ = axis.default_value.clamp(axis.min_value, axis.max_value);
        }
    }

    #[test]
    fn extended_ttc_v1_1_count_matches_raw_face_indexing() {
        fn relocate_sfnt(mut sfnt_bytes: Vec<u8>, base: u32) -> Vec<u8> {
            let num_tables = usize::from(u16::from_be_bytes([sfnt_bytes[4], sfnt_bytes[5]]));
            for i in 0..num_tables {
                let off_pos = 12 + i * 16 + 8;
                let rel = u32::from_be_bytes(sfnt_bytes[off_pos..off_pos + 4].try_into().unwrap());
                sfnt_bytes[off_pos..off_pos + 4].copy_from_slice(&(rel + base).to_be_bytes());
            }
            sfnt_bytes
        }

        let face_a_raw = sfnt(&tables("FaceA", 400, &[('A', 1)]));
        let face_b_raw = sfnt(&tables("FaceB", 700, &[('B', 1)]));
        // TTC v1.1 header: legacy list has 1 face [A], extended list has 2 faces [B, A].
        let legacy_offsets_end = 12 + 4;
        let ext_list_end = legacy_offsets_end + 4 + 8;
        let off_a = ext_list_end as u32;
        let off_b = (ext_list_end + face_a_raw.len()) as u32;
        let face_a = relocate_sfnt(face_a_raw, off_a);
        let face_b = relocate_sfnt(face_b_raw, off_b);

        let mut ttc = Vec::new();
        ttc.extend(b"ttcf");
        ttc.extend(1u16.to_be_bytes()); // major 1
        ttc.extend(1u16.to_be_bytes()); // minor 1 (extended)
        ttc.extend(1u32.to_be_bytes()); // legacy numFonts = 1
        ttc.extend(off_a.to_be_bytes()); // legacy[0] = A
        ttc.extend(2u32.to_be_bytes()); // extended numFonts = 2
        ttc.extend(off_b.to_be_bytes()); // extended[0] = B
        ttc.extend(off_a.to_be_bytes()); // extended[1] = A
        ttc.extend(&face_a);
        ttc.extend(&face_b);

        assert_eq!(fonts_in_collection(&ttc), Some(2));
        assert!(RawFace::parse(&ttc, 0).is_ok());
        assert!(RawFace::parse(&ttc, 1).is_ok());
        assert!(RawFace::parse(&ttc, 2).is_err());
        let first = ParsedFace::parse(&ttc, 0).unwrap();
        let second = ParsedFace::parse(&ttc, 1).unwrap();
        assert_eq!(first.weight().0, 700);
        assert_eq!(second.weight().0, 400);

        let header: [u8; 12] = ttc[..12].try_into().unwrap();
        let read_word = |pos: u64| -> Result<u32, ()> {
            let p = pos as usize;
            Ok(u32::from_be_bytes(ttc[p..p + 4].try_into().unwrap()))
        };
        let info = super::read_ttc_directory_header(&header, ttc.len() as u64, read_word).unwrap();
        assert_eq!(info.count, 2);
        assert_eq!(
            super::read_ttc_face_offset(&header, ttc.len() as u64, 0, read_word).unwrap(),
            u64::from(off_b)
        );
        assert_eq!(
            super::read_ttc_face_offset(&header, ttc.len() as u64, 1, read_word).unwrap(),
            u64::from(off_a)
        );
        assert!(matches!(
            super::read_ttc_face_offset(&header, ttc.len() as u64, 2, read_word),
            Err(super::TtcError::Invalid(msg)) if !msg.is_empty()
        ));

        // Verify `projected_disk_face_bytes` matches face 0 (FaceB) ignoring head checksum
        // adjustment and computes the exact standalone SFNT length without copying payloads.
        let face_b_raw_ref = RawFace::parse(&ttc, 0).unwrap();
        let mut head = face_b_raw_ref.table(b"head").unwrap().to_vec();
        head[8..12].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        let retained: Vec<u32> = face_b_raw_ref
            .table_records()
            .iter()
            .map(|r| u32::from_be_bytes(r.tag().to_be_bytes()))
            .collect();
        let mut cursor = std::io::Cursor::new(&ttc);
        let projected = super::projected_disk_face_bytes(
            &mut cursor,
            ttc.len() as u64,
            &head,
            &retained,
            &crate::NoopCheckpoint,
            crate::Stage::Repackage,
        )
        .unwrap()
        .unwrap();
        let expected_size = super::assemble::HEADER_LEN
            + retained.len() * super::assemble::TABLE_RECORD_LEN
            + face_b_raw_ref
                .table_records()
                .iter()
                .map(|r| ((r.length() as usize) + 3) & !3)
                .sum::<usize>();
        assert_eq!(projected, expected_size);
        assert!(super::is_sfnt_version(b"\0\x01\0\0"));
        assert!(super::is_sfnt_version(b"OTTO"));
        assert!(!super::is_sfnt_version(b"ttcf"));
    }

    #[test]
    fn cmap_format2_and_format0_notdef_fallthrough_match_opentype() {
        // Format 0 mapping 'A' (0x41) to 0 (.notdef)
        let mut fmt0 = Vec::with_capacity(262);
        fmt0.extend(0u16.to_be_bytes());
        fmt0.extend(262u16.to_be_bytes());
        fmt0.extend(0u16.to_be_bytes());
        fmt0.extend([0u8; 256]);

        // Format 2 mapping single-byte 'B' (0x42) -> glyph 1, 'ÿ' (0xFF) -> glyph 3,
        // and two-byte 0x4E2D ('中') -> glyph 2. Set keys[0] = 8 so a broken `< 0xff` check
        // for U+00FF would wrongly jump into SubHeader 1 instead of SubHeader 0.
        let mut fmt2 = Vec::new();
        fmt2.extend(2u16.to_be_bytes()); // format
        let len_pos = fmt2.len();
        fmt2.extend(0u16.to_be_bytes()); // length placeholder
        fmt2.extend(0u16.to_be_bytes()); // language
        let mut keys = [0u16; 256];
        keys[0] = 8; // must be bypassed for single-byte code points 0x00..=0xFF
        keys[0x4E] = 8; // subheader index 1 -> 1 * 8
        for k in keys {
            fmt2.extend(k.to_be_bytes());
        }
        let sh0_entries: u16 = 0x00FF - 0x0042 + 1;
        // SubHeader 0 (at offset 518): first_code = 0x42 ('B'), covers through 0xFF ('ÿ'),
        // id_delta = 0, id_range_offset = 10 (glyph array starts at 534; field is at 524).
        fmt2.extend(0x0042u16.to_be_bytes());
        fmt2.extend(sh0_entries.to_be_bytes());
        fmt2.extend(0i16.to_be_bytes());
        fmt2.extend(10u16.to_be_bytes());
        // SubHeader 1 (at offset 526): first_code = 0x2D, entry_count = 1, id_delta = 1.
        // Glyph entry for SH1 sits after SH0's entries at 534 + sh0_entries * 2; field is at 532.
        let sh1_range_off = 2u16 + sh0_entries * 2;
        fmt2.extend(0x002Du16.to_be_bytes());
        fmt2.extend(1u16.to_be_bytes());
        fmt2.extend(1i16.to_be_bytes());
        fmt2.extend(sh1_range_off.to_be_bytes());
        // glyphIdArray for SH0: index 0 ('B') -> 1, last index ('ÿ') -> 3, others -> 0.
        let mut sh0_glyphs = vec![0u16; usize::from(sh0_entries)];
        sh0_glyphs[0] = 1;
        sh0_glyphs[usize::from(sh0_entries - 1)] = 3;
        for gid in sh0_glyphs {
            fmt2.extend(gid.to_be_bytes());
        }
        // glyphIdArray for SH1: 1 (for '中', + delta 1 = 2)
        fmt2.extend(1u16.to_be_bytes());
        let total_len = fmt2.len() as u16;
        fmt2[len_pos..len_pos + 2].copy_from_slice(&total_len.to_be_bytes());

        let combined_cmap = raw_cmap(&[(0, 3, fmt0), (0, 3, fmt2), (3, 1, format4_single('A', 1))]);
        let parsed_cmap = super::parse_cmap(&combined_cmap).unwrap();
        assert!(cmap_covers_character(&parsed_cmap, 4, 'A'));
        assert!(cmap_covers_character(&parsed_cmap, 4, 'B'));
        assert!(cmap_covers_character(&parsed_cmap, 4, 'ÿ'));
        assert!(cmap_covers_character(&parsed_cmap, 4, '中'));
        assert!(!cmap_covers_character(&parsed_cmap, 4, 'Z'));

        let mut raw_tables = tables("Fmt2Test", 400, &[('A', 1)]);
        for (tag, data) in &mut raw_tables {
            if tag == b"cmap" {
                *data = combined_cmap.clone();
            } else if tag == b"maxp" {
                data[4..6].copy_from_slice(&4u16.to_be_bytes());
            }
        }
        let font = sfnt(&raw_tables);
        let face = ParsedFace::parse(&font, 0).unwrap();
        assert_eq!(face.glyph_index('A'), Some(1));
        assert_eq!(face.glyph_index('B'), Some(1));
        assert_eq!(face.glyph_index('ÿ'), Some(3));
        assert_eq!(face.glyph_index('中'), Some(2));
        assert_eq!(face.glyph_index('Z'), None);
    }

    #[test]
    fn estimate_glyf_min_bytes_handles_short_and_long_loca_formats() {
        let mut head = vec![0u8; 54];
        let mut maxp = vec![0u8; 6];
        maxp[4..6].copy_from_slice(&3u16.to_be_bytes());

        // Short format (indexToLocFormat = 0): offsets are stored divided by 2.
        head[50..52].copy_from_slice(&0i16.to_be_bytes());
        let short_loca: Vec<u8> = [0u16, 12, 40, 128]
            .into_iter()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(
            super::estimate_glyf_min_bytes(&head, &maxp, &short_loca),
            Some(256)
        );

        // Long format (indexToLocFormat = 1): 32-bit byte offsets (e.g. 48 MiB CJK glyf).
        head[50..52].copy_from_slice(&1i16.to_be_bytes());
        let long_loca: Vec<u8> = [0u32, 64, 1024, 48 * 1024 * 1024]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect();
        assert_eq!(
            super::estimate_glyf_min_bytes(&head, &maxp, &long_loca),
            Some(48 * 1024 * 1024)
        );

        // Truncated loca returns None conservatively.
        assert_eq!(
            super::estimate_glyf_min_bytes(&head, &maxp, &long_loca[..12]),
            None
        );
    }
}
