//! Nominal Unicode mappings and optional cluster shaping preflight.

use crate::face::ResolvedFace;

#[cfg(feature = "cluster-fallback")]
pub(crate) mod cluster;
#[cfg(feature = "cluster-fallback")]
mod cmap;
#[cfg(feature = "cluster-fallback")]
pub(crate) use cmap::PlatformCmap;

/// Classification used when choosing a face for implicit fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontClassification {
    /// A generic code-point-range placeholder face.
    LastResort,
    /// A Microsoft symbol cmap without a Unicode cmap.
    SymbolEncoding,
    /// A symbol or pictorial face identified by its OS/2 metadata.
    Symbolic,
    /// A face inferred to be fixed pitch from its printable ASCII advances.
    Monospace,
    /// A face with a serif family classification.
    Serif,
    /// A face with a sans-serif family classification.
    Sans,
    /// A face without a recognized classification.
    #[default]
    Unclassified,
}

impl FontClassification {
    /// Whether this classification is suitable for implicit text selection.
    pub fn allows_implicit_text(self) -> bool {
        !matches!(
            self,
            Self::SymbolEncoding | Self::Symbolic | Self::LastResort
        )
    }
}

/// Checks for a direct, nonzero glyph mapping within the face's glyph count.
///
/// The lookup considers every Unicode cmap subtable and uses the face index of
/// the resolved face. It does not apply implicit fallback policy, shaping, or
/// variation selectors.
pub fn covers_scalar(face: &ResolvedFace, character: char) -> bool {
    face.parser_face()
        .is_some_and(|face| covers_character(&face, character))
}

/// Checks whether a resolved face is a candidate for shaping a caller-segmented cluster.
///
/// The preflight uses the request's text, language, and direction. A `true`
/// result leaves the face eligible for a full shaping attempt. Surrounding
/// text, variation coordinates, and shaping features can affect the final glyphs.
/// This check does not apply the request's candidate exclusions or family preferences.
#[cfg(feature = "cluster-fallback")]
pub fn may_shape_cluster(face: &ResolvedFace, request: &crate::query::ClusterQuery<'_>) -> bool {
    face.parser_face()
        .is_some_and(|face| cluster::may_shape(face, request.glyph_fallback()))
}

/// Checks whether an already parsed face maps a scalar to a valid Unicode glyph.
pub fn covers_character(face: &ttf_parser::Face<'_>, character: char) -> bool {
    face.tables()
        .cmap
        .is_some_and(|cmap| cmap_covers_character(cmap, face.number_of_glyphs(), character))
}

pub(crate) fn cmap_covers_character(
    cmap: ttf_parser::cmap::Table<'_>,
    glyph_count: u16,
    character: char,
) -> bool {
    cmap.subtables.into_iter().any(|table| {
        table.is_unicode()
            && table
                .glyph_index(u32::from(character))
                .is_some_and(|glyph| (1..glyph_count).contains(&glyph.0))
    })
}

/// Classifies an already parsed face for implicit text selection.
pub fn classify(face: &ttf_parser::Face<'_>) -> FontClassification {
    let table = |tag| face.raw_face().table(ttf_parser::Tag::from_bytes(tag));
    let class = classify_tables(table(b"head"), table(b"OS/2"), face.tables().cmap);
    if class.allows_implicit_text() && !face.is_monospaced() && has_fixed_latin_advances(face) {
        FontClassification::Monospace
    } else {
        class
    }
}

fn has_fixed_latin_advances(face: &ttf_parser::Face<'_>) -> bool {
    let glyph_count = face.number_of_glyphs();
    let mut expected = None;
    for character in b' '..=b'~' {
        let Some(advance) = face
            .glyph_index(char::from(character))
            .filter(|glyph| (1..glyph_count).contains(&glyph.0))
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            .filter(|advance| *advance != 0)
        else {
            return false;
        };
        if expected.is_some_and(|expected| expected != advance) {
            return false;
        }
        expected = Some(advance);
    }
    true
}

fn classify_tables(
    head: Option<&[u8]>,
    os2: Option<&[u8]>,
    cmap: Option<ttf_parser::cmap::Table<'_>>,
) -> FontClassification {
    // OpenType head.flags bit 14 marks generic code-point-range placeholders,
    // whose nonzero cmap glyphs do not establish readable character coverage.
    // https://learn.microsoft.com/en-us/typography/opentype/spec/head
    if head.is_some_and(is_last_resort_head) {
        return FontClassification::LastResort;
    }
    if cmap.is_some_and(|cmap| {
        cmap.subtables.into_iter().any(|subtable| {
            subtable.platform_id == ttf_parser::PlatformId::Windows && subtable.encoding_id == 0
        }) && !cmap
            .subtables
            .into_iter()
            .any(|subtable| subtable.is_unicode())
    }) {
        return FontClassification::SymbolEncoding;
    }
    let Some(os2) = os2 else {
        return FontClassification::Unclassified;
    };
    // OpenType OS/2 sFamilyClass and PANOSE bFamilyType/bSerifStyle have fixed offsets.
    let family = os2.get(30).copied().unwrap_or_default();
    let panose = os2.get(32).copied().unwrap_or_default();
    if family == 12 || panose == 5 {
        return FontClassification::Symbolic;
    }
    let serif = os2.get(33).copied().unwrap_or_default();
    if (1..=7).contains(&family) || (panose == 2 && (2..=10).contains(&serif)) {
        FontClassification::Serif
    } else if family == 8 || (panose == 2 && (11..=15).contains(&serif)) {
        FontClassification::Sans
    } else {
        FontClassification::Unclassified
    }
}

pub(crate) fn is_last_resort_head(head: &[u8]) -> bool {
    head.get(16).is_some_and(|flags| flags & 0x40 != 0)
}

/// Eligibility for an implicit match, based on font tables independent of outlines.
#[cfg(feature = "cluster-fallback")]
pub(crate) fn allows_font_tables(
    head: &[u8],
    os2: Option<&[u8]>,
    cmap_data: &[u8],
    maxp: &[u8],
    fallback: Option<(&str, bool)>,
) -> bool {
    use ttf_parser::{cmap, maxp};
    use unicode_general_category::{GeneralCategory, get_general_category};

    let Some(cmap) = cmap::Table::parse(cmap_data) else {
        return false;
    };
    if is_last_resort_head(head) {
        return false;
    }
    if os2.is_some_and(PlatformCmap::is_legacy_arabic_os2)
        && fallback.is_some_and(|(text, rtl)| {
            let Some(glyphs) = maxp::Table::parse(maxp) else {
                return false;
            };
            PlatformCmap::parse_with_os2(cmap_data, os2, glyphs.number_of_glyphs.get()).is_some_and(
                |cmap| {
                    cmap.is_symbol()
                        && text.chars().any(|ch| {
                            PlatformCmap::may_use_arabic_symbol_page(ch)
                                && cmap.maps_directional(ch, rtl)
                        })
                },
            )
        })
    {
        return true;
    }
    if !cmap
        .subtables
        .into_iter()
        .any(|subtable| subtable.is_unicode())
    {
        return false;
    }
    match classify_tables(Some(head), os2, Some(cmap)) {
        FontClassification::LastResort | FontClassification::SymbolEncoding => false,
        FontClassification::Symbolic => fallback.is_some_and(|(text, rtl)| {
            let Some(maxp) = maxp::Table::parse(maxp) else {
                return false;
            };
            let Some(cmap) = PlatformCmap::parse(cmap_data, maxp.number_of_glyphs.get()) else {
                return false;
            };
            let maps_variant = cmap.maps_variation(rtl, false);
            let mut symbol = false;
            let keycap = text.ends_with('\u{20e3}');
            let mut chars = text.chars().peekable();
            while let Some(ch) = chars.next() {
                match get_general_category(ch) {
                    GeneralCategory::MathSymbol
                    | GeneralCategory::CurrencySymbol
                    | GeneralCategory::ModifierSymbol
                    | GeneralCategory::OtherSymbol => {}
                    _ if keycap && matches!(ch, '0'..='9' | '#' | '*') => {}
                    GeneralCategory::NonspacingMark
                    | GeneralCategory::SpacingMark
                    | GeneralCategory::EnclosingMark
                    | GeneralCategory::Format => continue,
                    _ => return false,
                }
                symbol |= cmap.maps_directional(ch, rtl)
                    || chars
                        .peek()
                        .is_some_and(|&selector| maps_variant((ch, selector)));
            }
            symbol
        }),
        _ => true,
    }
}

#[cfg(test)]
mod tests;
