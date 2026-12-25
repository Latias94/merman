//! Character mappings used for shaping preflight.

use crate::coverage::VariationCoverage;
use crate::query::VariationMatch;

/// The same SFNT cmap subtable selection used by HarfRust.
pub(crate) struct PlatformCmap<'a> {
    cmap: read_fonts::tables::cmap::Cmap<'a>,
    nominal: Option<(
        read_fonts::tables::cmap::EncodingRecord,
        read_fonts::tables::cmap::CmapSubtable<'a>,
    )>,
    glyph_count: u32,
    legacy_symbol: Option<harfrust::Font>,
}

impl<'a> PlatformCmap<'a> {
    pub(crate) fn parse(data: &'a [u8], glyph_count: u16) -> Option<Self> {
        Self::parse_with_os2(data, None, glyph_count)
    }

    pub(crate) fn parse_with_os2(
        data: &'a [u8],
        os2: Option<&[u8]>,
        glyph_count: u16,
    ) -> Option<Self> {
        use read_fonts::{FontData, FontRead, tables::cmap::Cmap};

        let cmap = Cmap::read(FontData::new(data)).ok()?;
        let nominal = cmap
            .best_subtable()
            .map(|(_, record, table)| (record, table));
        let legacy_symbol = os2
            .filter(|os2| Self::is_legacy_arabic_os2(os2))
            .filter(|_| {
                nominal
                    .as_ref()
                    .is_some_and(|(record, _)| record.is_symbol())
            })
            .and_then(|os2| Self::legacy_symbol_font(data, os2));
        Some(Self {
            cmap,
            nominal,
            glyph_count: u32::from(glyph_count),
            legacy_symbol,
        })
    }

    pub(super) fn is_legacy_arabic_os2(os2: &[u8]) -> bool {
        Self::legacy_arabic_page(os2).is_some()
    }

    fn legacy_symbol_font(cmap: &[u8], os2: &[u8]) -> Option<harfrust::Font> {
        use harfrust::font::{Blob, TableFunction};

        // The shaper reads the legacy symbol page from OS/2.
        let cmap = Blob::from(cmap.to_vec());
        let os2 = Blob::from(os2.to_vec());
        let tables = TableFunction::new(std::sync::Arc::new(move |tag| match &tag.to_be_bytes() {
            b"cmap" => Some(cmap.clone()),
            b"OS/2" => Some(os2.clone()),
            _ => None,
        }));
        harfrust::Font::new(tables, 0)
    }

    pub(crate) fn legacy_arabic_page(os2: &[u8]) -> Option<usize> {
        // OS/2 version 0 stores the legacy symbol encoding in fsSelection.
        if !os2.starts_with(&[0, 0]) {
            return None;
        }
        match os2.get(62) {
            Some(0xb2) => Some(0),
            Some(0xb3) => Some(1),
            _ => None,
        }
    }

    pub(crate) fn maps(&self, ch: char) -> bool {
        self.nominal_glyph(ch)
            .is_some_and(|glyph| self.valid_glyph(glyph))
    }

    fn nominal_glyph(&self, ch: char) -> Option<read_fonts::types::GlyphId> {
        let (record, table) = self.nominal.as_ref()?;
        let codepoint = if record.is_mac_roman() && !ch.is_ascii() {
            u32::from(read_fonts::tables::name::MacRomanMapping.encode(ch)?)
        } else {
            u32::from(ch)
        };
        let map = |codepoint| {
            table
                .map_codepoint(codepoint)
                .filter(|glyph| glyph.to_u32() != 0)
        };
        map(codepoint)
            .or_else(|| {
                if record.is_symbol() && codepoint <= 0xff {
                    map(0xf000 + codepoint)
                } else {
                    None
                }
            })
            .or_else(|| {
                self.legacy_symbol.as_ref().and_then(|font| {
                    harfrust::ShaperFont::new(font).default_nominal_glyph(codepoint)
                })
            })
    }

    fn directional_base(&self, ch: char, rtl: bool) -> char {
        // HarfRust mirrors before looking up variations, provided the mirror
        // has a nominal glyph in the preferred subtable.
        if rtl
            && let Some(mirror) = unicode_bidi_mirroring::get_mirrored(ch)
            && self.nominal_glyph(mirror).is_some()
        {
            return mirror;
        }
        ch
    }

    pub(crate) fn maps_directional(&self, ch: char, rtl: bool) -> bool {
        self.maps(self.directional_base(ch, rtl))
    }

    pub(crate) fn variation_coverage(
        &self,
        base: char,
        selector: char,
        rtl: bool,
    ) -> VariationCoverage {
        use read_fonts::tables::cmap::MapVariant;

        let base = self.directional_base(base, rtl);
        if let Some((_, table)) = self.cmap.uvs_subtable() {
            match table.map_variant(base, selector) {
                Some(MapVariant::Variant(glyph)) if self.valid_glyph(glyph) => {
                    return VariationCoverage::ExactVariant;
                }
                Some(MapVariant::UseDefault) if self.maps(base) => {
                    return VariationCoverage::DefaultSequence;
                }
                Some(MapVariant::UseDefault) => return VariationCoverage::Unsupported,
                Some(MapVariant::Variant(_)) | None => {}
            }
        }
        if self.maps(base) {
            VariationCoverage::DegradedBase
        } else {
            VariationCoverage::Unsupported
        }
    }

    pub(crate) fn cluster_variation_match(&self, text: &str, rtl: bool) -> Option<VariationMatch> {
        let mut saw_sequence = false;
        let mut saw_exact_variant = false;
        let mut saw_degraded = false;
        for (base, selector) in super::cluster::variation_sequences(text) {
            saw_sequence = true;
            match self.variation_coverage(base, selector, rtl) {
                VariationCoverage::ExactVariant => saw_exact_variant = true,
                VariationCoverage::DefaultSequence => {}
                VariationCoverage::DegradedBase => saw_degraded = true,
                VariationCoverage::Unsupported => return None,
            }
        }
        if !saw_sequence {
            return None;
        }
        Some(if saw_degraded {
            VariationMatch::DegradedBase
        } else if saw_exact_variant {
            VariationMatch::ExactVariant
        } else {
            VariationMatch::DefaultSequence
        })
    }

    pub(crate) fn maps_variation(
        &self,
        rtl: bool,
        allow_default: bool,
    ) -> impl Fn((char, char)) -> bool + '_ {
        move |(base, selector)| match self.variation_coverage(base, selector, rtl) {
            VariationCoverage::ExactVariant => true,
            VariationCoverage::DefaultSequence => allow_default,
            VariationCoverage::DegradedBase | VariationCoverage::Unsupported => false,
        }
    }

    fn valid_glyph(&self, glyph: read_fonts::types::GlyphId) -> bool {
        (1..self.glyph_count).contains(&glyph.to_u32())
    }
    pub(crate) fn is_symbol(&self) -> bool {
        self.nominal
            .as_ref()
            .is_some_and(|(record, _)| record.is_symbol())
    }

    pub(crate) fn may_use_arabic_symbol_page(ch: char) -> bool {
        matches!(ch, '\u{600}'..='\u{8ff}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
    }

    #[cfg(any(
        test,
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            )
        )
    ))]
    pub(crate) fn legacy_arabic_alias(ch: char, page: usize) -> Option<char> {
        use std::sync::OnceLock;

        static FONTS: [OnceLock<Option<harfrust::Font>>; 2] = [const { OnceLock::new() }; 2];
        if !Self::may_use_arabic_symbol_page(ch) {
            return None;
        }
        let font = FONTS
            .get(page)?
            .get_or_init(|| {
                // Fontconfig advertises the legacy PUA character. An identity
                // symbol cmap lets HarfRust return that character as a glyph ID,
                // using the same OS/2-dependent mapping as the production shaper.
                const CMAP: [u8; 40] = [
                    0, 0, 0, 1, 0, 3, 0, 0, 0, 0, 0, 12, // Microsoft Symbol
                    0, 12, 0, 0, 0, 0, 0, 28, 0, 0, 0, 0, 0, 0, 0, 1, // format 12
                    0, 0, 0xe0, 0, 0, 0, 0xf8, 0xff, 0, 0, 0xe0, 0, // PUA identity
                ];
                let mut os2 = [0; 78];
                os2[62] = 0xb2 + page as u8;
                Self::legacy_symbol_font(&CMAP, &os2)
            })
            .as_ref()?;
        let glyph = harfrust::ShaperFont::new(font).default_nominal_glyph(u32::from(ch))?;
        char::from_u32(glyph.to_u32()).filter(|ch| ('\u{e000}'..='\u{f8ff}').contains(ch))
    }
}
