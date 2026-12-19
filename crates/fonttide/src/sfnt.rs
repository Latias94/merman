//! Internal OpenType / SFNT table parsing backed by `read-fonts`.

use std::num::NonZeroU16;

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(test, target_vendor = "apple")
))]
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

/// Returns the declared number of faces in a TrueType/OpenType font collection (`ttcf`),
/// or `None` when `data` does not start with a collection header.
pub(crate) fn fonts_in_collection(data: &[u8]) -> Option<u32> {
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

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(test, target_vendor = "apple")
    ))]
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
        self.axes.iter().map(|axis| VariationAxis {
            tag: axis.axis_tag().to_be_bytes(),
            min_value: axis.min_value().to_f32(),
            default_value: axis.default_value().to_f32(),
            max_value: axis.max_value().to_f32(),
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
            if let Some(glyph) = subtable.map_codepoint(cp)
                && let Ok(id) = u16::try_from(glyph.to_u32())
            {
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
