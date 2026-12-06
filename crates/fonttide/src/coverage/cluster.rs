//! Conservative cluster coverage using cmap and an isolated shaping probe.

use harfrust::unicode::{Decomposed, decompose};
use harfrust::{Buffer, Direction, Feature, Script, ShapeOptions, ShaperFont, Tag};
use ttf_parser::Face;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

use super::PlatformCmap;
use crate::query::GlyphFallback;

pub(crate) fn is_default_ignorable(ch: char) -> bool {
    // Preserve the spacing fillers used as real glyphs by the shaping engine.
    matches!(
        ch,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{fff0}'..='\u{fff8}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}'
    )
}

fn is_variation_selector(ch: char) -> bool {
    // The Mongolian selectors participate in script shaping instead.
    matches!(ch, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

pub(crate) fn has_variation_sequence(text: &str) -> bool {
    variation_sequences(text).next().is_some()
}

pub(crate) fn variation_sequences(text: &str) -> impl Iterator<Item = (char, char)> + '_ {
    text.chars()
        .zip(text.chars().skip(1))
        .filter(|&(base, selector)| !is_default_ignorable(base) && is_variation_selector(selector))
}

fn variation_clusters(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.char_indices()
        .skip(1)
        .filter_map(|(index, ch)| (!is_mark(ch)).then_some(index))
        .chain(std::iter::once(text.len()))
        .scan(0, move |start, end| {
            let cluster = &text[*start..end];
            let index = *start;
            *start = end;
            Some((index, cluster))
        })
        .filter(|(_, cluster)| has_variation_sequence(cluster))
}

fn is_mark(ch: char) -> bool {
    matches!(
        get_general_category(ch),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

fn has_complete_nominal_coverage(
    text: &str,
    rtl: bool,
    mut maps: impl FnMut(char) -> bool,
) -> bool {
    let mut covered = |ch| is_default_ignorable(ch) || scalar_may_map(ch, rtl, &mut maps);
    text.chars().all(&mut covered) || (!text.is_ascii() && text.nfc().all(covered))
}

fn scalar_may_map(ch: char, rtl: bool, maps: &mut impl FnMut(char) -> bool) -> bool {
    if maps(ch) || (rtl && unicode_bidi_mirroring::get_mirrored(ch).is_some_and(&mut *maps)) {
        return true;
    }
    if ch.is_ascii() {
        return false;
    }
    // HarfRust substitutes some spaces and hyphens and decomposes SARA AM
    // when shaping Thai and Lao, before canonical normalization.
    let synthesized = match ch {
        '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => maps(' '),
        '\u{2011}' => maps('\u{2010}'),
        '\u{0e33}' => maps('\u{0e4d}') && maps('\u{0e32}'),
        '\u{0eb3}' => maps('\u{0ecd}') && maps('\u{0eb2}'),
        _ => false,
    };

    synthesized || decomposition_may_map(u32::from(ch), maps)
}

fn decomposition_may_map(ch: u32, maps: &mut impl FnMut(char) -> bool) -> bool {
    // Shaping can recursively decompose the leading scalar if the second maps.
    // One-step decomposition preserves intermediate forms and composition exclusions.
    let base = match decompose(ch) {
        Some(Decomposed::Singleton(base)) => base,
        Some(Decomposed::Pair(base, mark)) if char::from_u32(mark).is_some_and(&mut *maps) => base,
        _ => return false,
    };
    char::from_u32(base).is_some_and(&mut *maps) || decomposition_may_map(base, maps)
}

/// Check for nominal glyphs that could participate in shaping this request.
fn has_candidate_mapping(text: &str, rtl: bool, mut maps: impl FnMut(char) -> bool) -> bool {
    let meaningful = |ch: &char| !is_default_ignorable(*ch);
    let mut chars = text.chars().filter(meaningful).peekable();
    let Some(first) = chars.next() else {
        return true;
    };
    if scalar_may_map(first, rtl, &mut maps) {
        return true;
    }
    if chars.peek().is_none() {
        return false;
    }

    // A multi-scalar cluster can compose or use contextual substitutions. Leave
    // partial nominal coverage for the shaping step to decide.
    chars.any(|ch| scalar_may_map(ch, rtl, &mut maps))
        || (!text.is_ascii()
            && text
                .nfc()
                .filter(meaningful)
                .any(|ch| scalar_may_map(ch, rtl, &mut maps)))
}

#[cfg(any(
    test,
    all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(target_os = "linux", target_os = "freebsd")
    )
))]
pub(crate) fn has_advertised_coverage(
    text: &str,
    rtl: bool,
    maps: impl FnMut(char) -> bool,
) -> bool {
    // A scan rule can deliberately remove a mark the physical font can shape.
    // Allow a complete normalized form when the rule lists a precomposed glyph.
    has_complete_nominal_coverage(text, rtl, maps)
}

#[cfg(any(
    test,
    all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(target_os = "linux", target_os = "freebsd")
    )
))]
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UnadvertisedVariationCoverage {
    pub(crate) bases: Vec<(char, char)>,
    pub(crate) marks: Vec<char>,
}

#[cfg(any(
    test,
    all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(target_os = "linux", target_os = "freebsd")
    )
))]
pub(crate) fn unadvertised_variations(
    text: &str,
    rtl: bool,
    mut maps: impl FnMut(char) -> bool,
) -> Option<UnadvertisedVariationCoverage> {
    let mut missing = UnadvertisedVariationCoverage::default();
    let mut start = 0;
    for (index, cluster) in variation_clusters(text) {
        // Canonical composition is possible outside the selector's cluster.
        if !has_advertised_coverage(&text[start..index], rtl, &mut maps) {
            return None;
        }
        let mut chars = cluster.chars().peekable();
        while let Some(ch) = chars.next() {
            if is_default_ignorable(ch) || scalar_may_map(ch, rtl, &mut maps) {
                continue;
            }
            if let Some(&selector) = chars.peek().filter(|&&ch| is_variation_selector(ch)) {
                // A true non-default glyph can cover an unadvertised base.
                missing.bases.push((ch, selector));
            } else if is_mark(ch) {
                // The bounded shaping probe can determine if a missing physical
                // mark is consumed by a substitution. A scan-only omission stays excluded.
                missing.marks.push(ch);
            } else {
                return None;
            }
        }
        start = index + cluster.len();
    }
    ((!missing.bases.is_empty() || !missing.marks.is_empty())
        && has_advertised_coverage(&text[start..], rtl, maps))
    .then_some(missing)
}

/// Check for any relevant Unicode mapping, including explicit variant glyphs.
#[cfg(any(test, all(feature = "platform-query", windows)))]
pub(crate) fn cmap_may_cover(cmap: &[u8], glyph_count: u16, text: &str, rtl: bool) -> bool {
    PlatformCmap::parse(cmap, glyph_count).is_some_and(|cmap| {
        cmap_may_cover_text(&cmap, text, rtl)
            || (cmap.is_symbol() && text.chars().any(PlatformCmap::may_use_arabic_symbol_page))
    })
}

pub(crate) fn cmap_may_cover_with_os2(
    cmap: &[u8],
    os2: Option<&[u8]>,
    glyph_count: u16,
    text: &str,
    rtl: bool,
) -> bool {
    PlatformCmap::parse_with_os2(cmap, os2, glyph_count)
        .is_some_and(|cmap| cmap_may_cover_text(&cmap, text, rtl))
}

fn cmap_may_cover_text(cmap: &PlatformCmap<'_>, text: &str, rtl: bool) -> bool {
    if !has_variation_sequence(text) {
        return has_candidate_mapping(text, rtl, |ch| cmap.maps(ch));
    }

    let maps_variant = cmap.maps_variation(rtl, false);
    // HarfRust skips normalization in a cluster containing a selector. A base
    // still needs a mapping, but GSUB can consume a mark that maps to glyph zero.
    let mut start = 0;
    for (index, cluster) in variation_clusters(text) {
        if !has_complete_nominal_coverage(&text[start..index], rtl, |ch| cmap.maps(ch)) {
            return false;
        }
        let mut chars = cluster.chars().peekable();
        if !chars
            .find(|&ch| !is_default_ignorable(ch))
            .is_some_and(|ch| {
                cmap.maps_directional(ch, rtl)
                    || chars.peek().is_some_and(|&selector| {
                        is_variation_selector(selector) && maps_variant((ch, selector))
                    })
            })
        {
            return false;
        }
        start = index + cluster.len();
    }
    has_complete_nominal_coverage(&text[start..], rtl, |ch| cmap.maps(ch))
}

/// Check whether a cluster has enough coverage to try shaping with this face.
pub(crate) fn may_shape(face: Face<'_>, request: GlyphFallback<'_>) -> bool {
    let Some(cmap) = face.raw_face().table(ttf_parser::Tag::from_bytes(b"cmap")) else {
        return false;
    };
    let os2 = face.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2"));
    if !cmap_may_cover_with_os2(
        cmap,
        os2,
        face.number_of_glyphs(),
        request.text,
        request.rtl,
    ) {
        return false;
    }
    if !needs_isolated_shaping_probe(request) {
        return true;
    }
    let tables: Vec<_> = [b"head", b"maxp", b"cmap", b"OS/2"]
        .into_iter()
        .chain(SHAPING_TABLES)
        .filter_map(|tag| {
            face.raw_face()
                .table(ttf_parser::Tag::from_bytes(tag))
                .map(|table| (tag, table))
        })
        .collect();
    may_shape_after_cmap(request, &tables)
}

pub(crate) const SHAPING_TABLES: [&[u8; 4]; 5] = [b"GSUB", b"GPOS", b"GDEF", b"morx", b"feat"];
pub(crate) const MAX_SHAPING_TABLE_BYTES: usize = 256 * 1024;

fn is_sara_am(ch: char) -> bool {
    matches!(ch, '\u{0e33}' | '\u{0eb3}')
}

pub(crate) fn needs_isolated_shaping_probe(request: GlyphFallback<'_>) -> bool {
    let text = request.text;
    let has_sara_am = text.chars().any(is_sara_am);
    if !has_sara_am
        && (request.scalar().is_some()
            || (has_variation_sequence(text)
                && text
                    .chars()
                    .filter(|&ch| !is_default_ignorable(ch))
                    .nth(1)
                    .is_none()))
    {
        return false;
    }

    let script = text
        .chars()
        .map(|ch| harfrust::unicode::script(u32::from(ch)))
        .find(|script| {
            !matches!(
                *script,
                Script::COMMON | Script::INHERITED | Script::UNKNOWN
            )
        });
    // Defer scripts that can depend on their surroundings (e.g. Arabic joining)
    // to shaping with the full text run. Thai/Lao SARA AM is decomposed by
    // the script shaper even when the original scalar has a nominal glyph.
    match script {
        None | Some(Script::LATIN | Script::GREEK | Script::CYRILLIC | Script::HAN) => true,
        Some(Script::THAI | Script::LAO) => has_sara_am,
        _ => false,
    }
}

pub(crate) fn may_shape_after_cmap(
    request: GlyphFallback<'_>,
    tables: &[(&'static [u8; 4], &[u8])],
) -> bool {
    use harfrust::font::{Blob, TableFunction};
    use read_fonts::{FontData, FontRead, tables::gsub::Gsub};

    let table = |tag: &[u8; 4]| {
        tables
            .iter()
            .find(|(key, _)| *key == tag)
            .map(|(_, bytes)| *bytes)
    };
    if table(b"GSUB")
        .and_then(|bytes| Gsub::read(FontData::new(bytes)).ok())
        .is_some_and(|gsub| gsub.feature_variations().is_some())
    {
        // Feature variations depend on the coordinates used for full shaping.
        return true;
    }

    let has_substitutions = table(b"GSUB").is_some() || table(b"morx").is_some();
    if SHAPING_TABLES
        .into_iter()
        .any(|tag| table(tag).is_some_and(|bytes| bytes.len() > MAX_SHAPING_TABLE_BYTES))
    {
        return true;
    }
    let tables: Vec<_> = [b"head", b"maxp", b"cmap", b"OS/2"]
        .into_iter()
        .chain(SHAPING_TABLES)
        .filter_map(|tag| table(tag).map(|bytes| (Tag::new(tag), Blob::from(bytes.to_vec()))))
        .collect();
    let source = TableFunction::new(std::sync::Arc::new(move |tag| {
        tables
            .iter()
            .find(|(key, _)| *key == tag)
            .map(|(_, table)| table.clone())
    }));
    let Some(font) = harfrust::Font::new(source, 0) else {
        return true;
    };
    let shaper = ShaperFont::new(&font);
    let fill = |buffer: &mut Buffer| {
        buffer.push_str(request.text);
        buffer.set_direction(if request.rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        });
        buffer.set_language(request.language.and_then(harfrust::Language::new));
        buffer.guess_segment_properties();
    };
    let shape = |buffer: &mut Buffer, features: &[Feature]| {
        // A shaping error leaves the candidate eligible for a full attempt.
        harfrust::shape(&shaper, buffer, ShapeOptions::new().features(features)).is_err()
            || buffer
                .glyph_infos()
                .iter()
                .all(|glyph| (1..font.num_glyphs()).contains(&glyph.glyph_id))
    };
    let mut buffer = Buffer::new();
    fill(&mut buffer);
    if shape(&mut buffer, &[]) {
        return true;
    }

    // The fallback request lacks the span's small-caps and spacing settings.
    if has_substitutions {
        let small_caps = Feature::new(Tag::new(b"smcp"), 1, ..);
        let no_ligatures = [b"liga", b"clig", b"dlig", b"hlig", b"calt"]
            .map(|tag| Feature::new(Tag::new(tag), 0, ..));
        let mut both = [small_caps; 6];
        both[1..].copy_from_slice(&no_ligatures);
        for features in [&[small_caps][..], &no_ligatures, &both] {
            buffer.clear();
            fill(&mut buffer);
            if shape(&mut buffer, features) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests;
