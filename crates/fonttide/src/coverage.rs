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

/// Result of querying an OpenType `cmap` format 14 variation sequence `(base, selector)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VariationCoverage {
    /// `cmap` format 14 maps `(base, selector)` to a dedicated non-default glyph ID.
    ExactVariant,
    /// `cmap` format 14 declares `(base, selector)` as a default variation sequence and the
    /// face maps `base` to a valid nominal glyph.
    DefaultSequence,
    /// `cmap` format 14 has no record for `(base, selector)`, so shaping degrades to the face's
    /// valid nominal glyph for `base`.
    DegradedBase,
    /// Neither a valid format 14 mapping nor a valid nominal glyph for `base` exists.
    Unsupported,
}

impl VariationCoverage {
    /// Returns `true` when `cmap` format 14 explicitly declares `(base, selector)`.
    pub const fn is_exact(self) -> bool {
        matches!(self, Self::ExactVariant | Self::DefaultSequence)
    }

    /// Returns `true` when shaping can at least degrade to a valid nominal glyph for `base`.
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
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

/// Inspects OpenType `cmap` format 14 support for `(base, selector)` on `face`.
///
/// Distinguishes dedicated non-default variant mappings (`ExactVariant`), explicit default
/// variation sequences (`DefaultSequence`), nominal-only fallback (`DegradedBase`), and missing
/// coverage (`Unsupported`).
pub fn variation_coverage(face: &ResolvedFace, base: char, selector: char) -> VariationCoverage {
    #[cfg(feature = "cluster-fallback")]
    {
        variation_coverage_in_direction(face, base, selector, crate::TextDirection::LeftToRight)
    }
    #[cfg(not(feature = "cluster-fallback"))]
    {
        let Some(parsed) = face.parser_face() else {
            return VariationCoverage::Unsupported;
        };
        let Some(cmap_bytes) = parsed
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"cmap"))
        else {
            return VariationCoverage::Unsupported;
        };
        let glyph_count = parsed.number_of_glyphs();
        let has_nominal = parsed
            .tables()
            .cmap
            .is_some_and(|cmap| best_subtable_covers_character(cmap, glyph_count, base));
        cmap_format14_variation_coverage(cmap_bytes, glyph_count, base, selector, has_nominal)
    }
}

/// Inspects OpenType `cmap` format 14 support for `(base, selector)` on `face`, applying RTL
/// bidi mirroring to `base` when `direction` is [`crate::TextDirection::RightToLeft`].
#[cfg(feature = "cluster-fallback")]
pub fn variation_coverage_in_direction(
    face: &ResolvedFace,
    base: char,
    selector: char,
    direction: crate::TextDirection,
) -> VariationCoverage {
    let Some(parsed) = face.parser_face() else {
        return VariationCoverage::Unsupported;
    };
    let Some(cmap) = parsed
        .raw_face()
        .table(ttf_parser::Tag::from_bytes(b"cmap"))
    else {
        return VariationCoverage::Unsupported;
    };
    let os2 = parsed
        .raw_face()
        .table(ttf_parser::Tag::from_bytes(b"OS/2"));
    let Some(platform_cmap) = PlatformCmap::parse_with_os2(cmap, os2, parsed.number_of_glyphs())
    else {
        return VariationCoverage::Unsupported;
    };
    platform_cmap.variation_coverage(
        base,
        selector,
        direction == crate::TextDirection::RightToLeft,
    )
}

/// Evaluates the aggregated UVS/IVS match quality of `face` for a cluster request.
///
/// Returns `None` when `request.text` contains no Unicode variation sequences or when a
/// variation sequence has no usable coverage on `face`.
#[cfg(feature = "cluster-fallback")]
pub fn cluster_variation_match(
    face: &ResolvedFace,
    request: &crate::query::ClusterQuery<'_>,
) -> Option<crate::VariationMatch> {
    cluster::variation_match_for_face(face, request.glyph_fallback())
}

/// Mirrors HarfRust / `read_fonts::Cmap::best_subtable()` nominal subtable priority so
/// `variation_coverage` agrees regardless of whether `cluster-fallback` is enabled.
#[cfg(not(feature = "cluster-fallback"))]
fn best_subtable_covers_character(
    cmap: ttf_parser::cmap::Table<'_>,
    glyph_count: u16,
    character: char,
) -> bool {
    use ttf_parser::PlatformId;
    use ttf_parser::cmap::Format;

    let find = |platform: PlatformId, encoding: u16| {
        cmap.subtables.into_iter().find(|subtable| {
            subtable.platform_id == platform
                && subtable.encoding_id == encoding
                && matches!(
                    subtable.format,
                    Format::ByteEncodingTable(_)
                        | Format::SegmentMappingToDeltaValues(_)
                        | Format::TrimmedTableMapping(_)
                        | Format::TrimmedArray(_)
                        | Format::SegmentedCoverage(_)
                        | Format::ManyToOneRangeMappings(_)
                )
        })
    };

    let Some(subtable) = find(PlatformId::Windows, 0)
        .or_else(|| find(PlatformId::Windows, 10))
        .or_else(|| find(PlatformId::Unicode, 6))
        .or_else(|| find(PlatformId::Unicode, 4))
        .or_else(|| find(PlatformId::Windows, 1))
        .or_else(|| find(PlatformId::Unicode, 3))
        .or_else(|| find(PlatformId::Unicode, 2))
        .or_else(|| find(PlatformId::Unicode, 1))
        .or_else(|| find(PlatformId::Unicode, 0))
        .or_else(|| find(PlatformId::Macintosh, 0))
    else {
        return false;
    };

    let valid = |cp: u32| {
        subtable
            .glyph_index(cp)
            .is_some_and(|glyph| glyph.0 != 0 && glyph.0 < glyph_count)
    };
    let cp = u32::from(character);
    if subtable.platform_id == PlatformId::Windows && subtable.encoding_id == 0 {
        valid(cp) || (cp <= 0xff && valid(0xf000 + cp))
    } else if subtable.platform_id == PlatformId::Macintosh && subtable.encoding_id == 0 {
        cp <= 0x7f && valid(cp)
    } else {
        valid(cp)
    }
}

#[cfg(not(feature = "cluster-fallback"))]
fn cmap_format14_variation_coverage(
    cmap: &[u8],
    glyph_count: u16,
    base: char,
    selector: char,
    has_nominal: bool,
) -> VariationCoverage {
    let read_u16 = |slice: &[u8], offset: usize| -> Option<u16> {
        let end = offset.checked_add(2)?;
        Some(u16::from_be_bytes(*slice.get(offset..end)?.first_chunk()?))
    };
    let read_u24 = |slice: &[u8], offset: usize| -> Option<u32> {
        let end = offset.checked_add(3)?;
        let bytes = slice.get(offset..end)?;
        Some((u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]))
    };
    let read_u32 = |slice: &[u8], offset: usize| -> Option<u32> {
        let end = offset.checked_add(4)?;
        Some(u32::from_be_bytes(*slice.get(offset..end)?.first_chunk()?))
    };

    let parse_format14 = || -> Option<VariationCoverage> {
        let num_tables = usize::from(read_u16(cmap, 2)?);
        let mut subtable_slice: Option<&[u8]> = None;
        for index in 0..num_tables {
            let record = 4usize.checked_add(index.checked_mul(8)?)?;
            let platform = read_u16(cmap, record)?;
            let encoding = read_u16(cmap, record.checked_add(2)?)?;
            if platform == 0 && encoding == 5 {
                let offset = usize::try_from(read_u32(cmap, record.checked_add(4)?)?).ok()?;
                if read_u16(cmap, offset) == Some(14) {
                    let declared_len =
                        usize::try_from(read_u32(cmap, offset.checked_add(2)?)?).ok()?;
                    let end = offset.checked_add(declared_len)?;
                    if declared_len >= 10
                        && let Some(slice) = cmap.get(offset..end)
                    {
                        subtable_slice = Some(slice);
                        break;
                    }
                }
            }
        }
        let sub = subtable_slice?;
        let record_count = usize::try_from(read_u32(sub, 6)?).ok()?;
        let records_start = 10usize;
        let records_end = records_start.checked_add(record_count.checked_mul(11)?)?;
        if records_end > sub.len() {
            return None;
        }
        let selector_u32 = u32::from(selector);
        let base_u32 = u32::from(base);

        // Binary search varSelectorRecords (11 bytes each: 3-byte selector, 4-byte default, 4-byte non-default).
        let (mut lo, mut hi) = (0usize, record_count);
        let mut found = None;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let entry = records_start.checked_add(mid.checked_mul(11)?)?;
            let candidate = read_u24(sub, entry)?;
            match candidate.cmp(&selector_u32) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    found = Some((
                        read_u32(sub, entry.checked_add(3)?)?,
                        read_u32(sub, entry.checked_add(7)?)?,
                    ));
                    break;
                }
            }
        }
        let (default_rel, non_default_rel) = found?;

        if non_default_rel != 0 {
            let table = usize::try_from(non_default_rel).ok()?;
            let count = usize::try_from(read_u32(sub, table)?).ok()?;
            let entries = table.checked_add(4)?;
            let entries_end = entries.checked_add(count.checked_mul(5)?)?;
            if entries_end <= sub.len() {
                let (mut lo, mut hi) = (0usize, count);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let entry = entries.checked_add(mid.checked_mul(5)?)?;
                    let value = read_u24(sub, entry)?;
                    match value.cmp(&base_u32) {
                        std::cmp::Ordering::Less => lo = mid + 1,
                        std::cmp::Ordering::Greater => hi = mid,
                        std::cmp::Ordering::Equal => {
                            let gid = read_u16(sub, entry.checked_add(3)?)?;
                            if (1..glyph_count).contains(&gid) {
                                return Some(VariationCoverage::ExactVariant);
                            }
                            break;
                        }
                    }
                }
            }
        }
        if default_rel != 0 {
            let table = usize::try_from(default_rel).ok()?;
            let count = usize::try_from(read_u32(sub, table)?).ok()?;
            let entries = table.checked_add(4)?;
            let entries_end = entries.checked_add(count.checked_mul(4)?)?;
            if entries_end <= sub.len() {
                let (mut lo, mut hi) = (0usize, count);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let entry = entries.checked_add(mid.checked_mul(4)?)?;
                    let start = read_u24(sub, entry)?;
                    let extra = u32::from(*sub.get(entry.checked_add(3)?)?);
                    let end = start.saturating_add(extra);
                    if base_u32 < start {
                        hi = mid;
                    } else if base_u32 > end {
                        lo = mid + 1;
                    } else {
                        return Some(if has_nominal {
                            VariationCoverage::DefaultSequence
                        } else {
                            VariationCoverage::Unsupported
                        });
                    }
                }
            }
        }
        None
    };

    if let Some(exact) = parse_format14() {
        return exact;
    }
    if has_nominal {
        VariationCoverage::DegradedBase
    } else {
        VariationCoverage::Unsupported
    }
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

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
pub(crate) fn classify_probed(
    face: &ttf_parser::Face<'_>,
    head: &[u8],
    os2: Option<&[u8]>,
) -> FontClassification {
    let class = classify_tables(Some(head), os2, face.tables().cmap);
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
