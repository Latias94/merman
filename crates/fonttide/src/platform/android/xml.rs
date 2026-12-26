//! Zero-dependency, DoS-bounded streaming parser for Android `/system/etc/font_fallback.xml`,
//! legacy `/system/etc/fonts.xml`, and OEM `fonts_customization.xml` overlays.
//!
//! Compiled on Android and in cross-host unit tests (`#[cfg(any(target_os = "android", test))]`)
//! so every host architecture validates Android XML parsing, alias chains, and DoS limits.

#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::control::{Abort, Checkpoint, Stage};
use crate::error::Error;
use crate::face::{FontStyle, FontWeight, Variation};
use crate::platform::family_names_match_normalized;
use crate::source::{FileStamp, FileStampProbe};

/// Maximum XML configuration file size accepted per document (2 MiB).
pub(crate) const MAX_XML_BYTES: usize = 2 * 1024 * 1024;
/// Maximum XML element nesting depth.
pub(crate) const MAX_XML_DEPTH: usize = 16;
/// Maximum total XML elements parsed per document.
pub(crate) const MAX_XML_ELEMENTS: usize = 16_384;
/// Maximum `<alias>` indirection hops before aborting a chain.
pub(crate) const MAX_ALIAS_DEPTH: usize = 8;

/// Standard Android primary font configuration paths in preference order (Android 15+ first).
pub(crate) const ANDROID_PRIMARY_XML_PATHS: &[&str] =
    &["/system/etc/font_fallback.xml", "/system/etc/fonts.xml"];

/// Standard Android OEM customization overlay paths merged on top of the primary XML.
pub(crate) const ANDROID_OVERLAY_XML_PATHS: &[&str] = &[
    "/product/etc/fonts_customization.xml",
    "/system_ext/etc/fonts_customization.xml",
    "/vendor/etc/fonts_customization.xml",
];

/// Standard Android font file search directories in preference order (updatable fonts first).
pub(crate) const ANDROID_FONT_DIRS: &[&str] = &[
    "/data/fonts/files",
    "/product/fonts",
    "/system_ext/fonts",
    "/vendor/fonts",
    "/system/fonts",
    "/sys_prod/fonts",
];

/// A single `<font>` element parsed from Android's font XML configuration.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct XmlFontEntry {
    pub(crate) filename: String,
    pub(crate) index: u32,
    pub(crate) weight: Option<FontWeight>,
    pub(crate) style: Option<FontStyle>,
    pub(crate) fallback_for: Option<String>,
    pub(crate) post_script_name: Option<String>,
    pub(crate) variations: Vec<Variation>,
}

/// A `<family>` element parsed from Android's font XML configuration.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct XmlFamily {
    pub(crate) name: Option<String>,
    pub(crate) lang: Option<String>,
    pub(crate) variant: Option<String>,
    pub(crate) customization_type: Option<String>,
    pub(crate) priority: usize,
    pub(crate) fonts: Vec<XmlFontEntry>,
}

/// An `<alias>` mapping parsed from Android's font XML configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XmlAlias {
    pub(crate) name: String,
    pub(crate) to: String,
    pub(crate) weight: Option<FontWeight>,
}

/// Parsed Android font fallback, named family, and alias configuration.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct AndroidFontConfig {
    pub(crate) families: Vec<XmlFamily>,
    pub(crate) aliases: Vec<XmlAlias>,
}

#[derive(Debug)]
#[allow(dead_code)]
pub(crate) enum XmlParseError {
    TooLarge,
    InvalidUtf8,
    MaxDepthExceeded,
    MaxElementsExceeded,
    DisallowedMarkup(&'static str),
    Malformed(&'static str),
    Aborted(Abort),
}

/// Result of loading host XML configuration files paired with file-stamp probes for every
/// inspected config path.
pub(crate) type LoadedXmlConfig = (Option<AndroidFontConfig>, Vec<(PathBuf, FileStampProbe)>);

type XmlAttrs<'a> = Vec<(&'a str, String)>;

impl AndroidFontConfig {
    /// Parses a single Android font XML document (`font_fallback.xml`, `fonts.xml`, or
    /// `fonts_customization.xml`) using an iterative, bounded streaming scanner.
    pub(crate) fn parse_bytes(
        bytes: &[u8],
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Self, XmlParseError> {
        control.check(stage).map_err(XmlParseError::Aborted)?;
        if bytes.len() > MAX_XML_BYTES {
            return Err(XmlParseError::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| XmlParseError::InvalidUtf8)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Parser::new(text, control, stage).parse()
    }

    /// Merges a lower-precedence primary XML document (such as legacy `/system/etc/fonts.xml`)
    /// onto a higher-precedence primary document (such as Android 15+ `/system/etc/font_fallback.xml`)
    /// so entries missing from the primary file are complemented without overriding primary order.
    pub(crate) fn merge_complementary(&mut self, secondary: Self) {
        type FallbackKey = (
            Option<String>,
            String,
            u32,
            Vec<([u8; 4], u32)>,
            Option<String>,
        );
        let fallback_key = |lang: Option<&str>, entry: &XmlFontEntry| -> FallbackKey {
            let basename = Path::new(&entry.filename)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&entry.filename)
                .to_ascii_lowercase();
            (
                lang.map(str::to_ascii_lowercase),
                basename,
                entry.index,
                canonical_variation_key(&entry.variations),
                entry.fallback_for.as_deref().map(str::to_ascii_lowercase),
            )
        };

        let mut existing_fallbacks: HashSet<FallbackKey> = HashSet::new();
        for fam in &self.families {
            if fam.name.is_none() {
                for font in &fam.fonts {
                    existing_fallbacks.insert(fallback_key(fam.lang.as_deref(), font));
                }
            }
        }

        for mut family in secondary.families {
            if let Some(ref sec_name) = family.name {
                let already_defined = self.families.iter().any(|existing| {
                    existing.name.as_deref().is_some_and(|name| {
                        name.eq_ignore_ascii_case(sec_name)
                            || family_names_match_normalized(name, sec_name)
                    })
                });
                if !already_defined {
                    family.priority = self.families.len();
                    self.families.push(family);
                }
            } else {
                let lang = family.lang.clone();
                family
                    .fonts
                    .retain(|font| existing_fallbacks.insert(fallback_key(lang.as_deref(), font)));
                if !family.fonts.is_empty() {
                    family.priority = self.families.len();
                    self.families.push(family);
                }
            }
        }

        for alias in secondary.aliases {
            let already_defined = self.aliases.iter().any(|existing| {
                existing.name.eq_ignore_ascii_case(&alias.name)
                    || family_names_match_normalized(&existing.name, &alias.name)
            });
            if !already_defined {
                self.aliases.push(alias);
            }
        }
    }

    /// Merges an OEM `fonts_customization.xml` overlay onto this configuration.
    pub(crate) fn merge_overlay(&mut self, overlay: Self) {
        for mut family in overlay.families {
            if let Some(ref name) = family.name
                && family
                    .customization_type
                    .as_deref()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("new-named-family"))
            {
                self.families.retain(|existing| {
                    !existing
                        .name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                });
            }
            family.priority = self.families.len();
            self.families.push(family);
        }
        for alias in overlay.aliases {
            if let Some(existing) = self
                .aliases
                .iter_mut()
                .find(|entry| entry.name.eq_ignore_ascii_case(&alias.name))
            {
                *existing = alias;
            } else {
                self.aliases.push(alias);
            }
        }
    }

    /// Resolves an `<alias>` chain iteratively up to [`MAX_ALIAS_DEPTH`] hops, preventing cycles.
    ///
    /// Matches exact case-insensitive names first and falls back to whitespace/hyphen/underscore
    /// normalized matching (so queries like `"XiaomiSans"` or `"Xiaomi-Sans"` match
    /// `<alias name="Xiaomi Sans" .../>`). Returns `(target_family, effective_weight)` if `name`
    /// matched at least one `<alias>`, or `None` when `name` is not aliased.
    pub(crate) fn resolve_alias<'a>(
        &'a self,
        name: &'a str,
    ) -> Option<(&'a str, Option<FontWeight>)> {
        let find_alias = |needle: &str| -> Option<&'a XmlAlias> {
            self.aliases
                .iter()
                .find(|entry| entry.name.eq_ignore_ascii_case(needle))
                .or_else(|| {
                    self.aliases
                        .iter()
                        .find(|entry| family_names_match_normalized(&entry.name, needle))
                })
        };
        let same_name =
            |a: &str, b: &str| a.eq_ignore_ascii_case(b) || family_names_match_normalized(a, b);
        let mut current = name;
        let mut weight: Option<FontWeight> = None;
        let mut visited: [&str; MAX_ALIAS_DEPTH] = [""; MAX_ALIAS_DEPTH];
        let mut hops = 0usize;
        while hops < MAX_ALIAS_DEPTH {
            let Some(alias) = find_alias(current) else {
                break;
            };
            if visited[..hops]
                .iter()
                .any(|seen| same_name(seen, &alias.to))
                || same_name(&alias.to, current)
            {
                return None;
            }
            visited[hops] = current;
            if weight.is_none() {
                weight = alias.weight;
            }
            current = alias.to.as_str();
            hops += 1;
        }
        if hops == 0 {
            return None;
        }
        // If we exhausted `MAX_ALIAS_DEPTH` and the target is STILL another alias, treat the
        // chain as exceeding the depth cap rather than silently returning an unresolved hop.
        if hops == MAX_ALIAS_DEPTH && find_alias(current).is_some() {
            return None;
        }
        Some((current, weight))
    }

    /// Loads the host Android XML font configuration (merging `/system/etc/font_fallback.xml`
    /// complementarily with legacy `/system/etc/fonts.xml`) plus OEM `fonts_customization.xml`
    /// overlays, returning the merged config (if any parsed cleanly) alongside file-stamp probes
    /// for every inspected path.
    pub(crate) fn load_system(
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<LoadedXmlConfig, Error> {
        let primary_paths: Vec<&Path> = ANDROID_PRIMARY_XML_PATHS.iter().map(Path::new).collect();
        let overlay_paths: Vec<&Path> = ANDROID_OVERLAY_XML_PATHS.iter().map(Path::new).collect();
        Self::load_from_paths(&primary_paths, &overlay_paths, control, stage)
    }

    pub(crate) fn load_from_paths(
        primary_paths: &[&Path],
        overlay_paths: &[&Path],
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<LoadedXmlConfig, Error> {
        let mut stamps = Vec::with_capacity(primary_paths.len() + overlay_paths.len());
        let mut config: Option<Self> = None;

        for &path in primary_paths {
            control.check(stage)?;
            let probe = FileStamp::probe(path);
            stamps.push((path.to_path_buf(), probe));
            if matches!(probe, FileStampProbe::Present(_))
                && let Some(bytes) = read_bounded_xml_file(path, control, stage)?
            {
                match Self::parse_bytes(&bytes, control, stage) {
                    Ok(parsed) if !parsed.families.is_empty() || !parsed.aliases.is_empty() => {
                        match &mut config {
                            Some(base) => base.merge_complementary(parsed),
                            None => config = Some(parsed),
                        }
                    }
                    Err(XmlParseError::Aborted(abort)) => return Err(Error::Aborted(abort)),
                    Ok(_) | Err(_) => {}
                }
            }
        }

        for &path in overlay_paths {
            control.check(stage)?;
            let probe = FileStamp::probe(path);
            stamps.push((path.to_path_buf(), probe));
            if matches!(probe, FileStampProbe::Present(_))
                && let Some(bytes) = read_bounded_xml_file(path, control, stage)?
            {
                match Self::parse_bytes(&bytes, control, stage) {
                    Ok(overlay) if !overlay.families.is_empty() || !overlay.aliases.is_empty() => {
                        match &mut config {
                            Some(base) => base.merge_overlay(overlay),
                            None => config = Some(overlay),
                        }
                    }
                    Err(XmlParseError::Aborted(abort)) => return Err(Error::Aborted(abort)),
                    Ok(_) | Err(_) => {}
                }
            }
        }

        Ok((config, stamps))
    }
}

/// Raw system font entry shared between Android NDK enumeration, XML enrichment, and
/// cross-host unit tests.
#[derive(Clone, Debug)]
pub(crate) struct RawAndroidFont {
    pub(crate) path: PathBuf,
    pub(crate) index: u32,
    pub(crate) weight: FontWeight,
    pub(crate) style: FontStyle,
    pub(crate) locale: Option<String>,
    pub(crate) variations: Vec<Variation>,
    pub(crate) xml_families: Vec<String>,
    pub(crate) fallback_for: Option<String>,
    pub(crate) xml_priority: Option<usize>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct RawAndroidFontKey<'a> {
    path: &'a PathBuf,
    index: u32,
    weight: FontWeight,
    style: FontStyle,
    locale: Option<&'a str>,
    variations: Vec<([u8; 4], u32)>,
    xml_families: &'a [String],
    fallback_for: Option<&'a str>,
    xml_priority: Option<usize>,
}

impl RawAndroidFont {
    pub(crate) fn key(&self) -> RawAndroidFontKey<'_> {
        RawAndroidFontKey {
            path: &self.path,
            index: self.index,
            weight: self.weight,
            style: self.style,
            locale: self.locale.as_deref(),
            variations: canonical_variation_key(&self.variations),
            xml_families: &self.xml_families,
            fallback_for: self.fallback_for.as_deref(),
            xml_priority: self.xml_priority,
        }
    }
}

impl PartialEq for RawAndroidFont {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for RawAndroidFont {}

/// Order-independent variation coordinate key that normalizes `-0.0` to `0.0`.
pub(crate) fn canonical_variation_key(variations: &[Variation]) -> Vec<([u8; 4], u32)> {
    let mut key: Vec<([u8; 4], u32)> = variations
        .iter()
        .map(|axis| {
            let bits = if axis.value == 0.0 {
                0
            } else {
                axis.value.to_bits()
            };
            (axis.tag, bits)
        })
        .collect();
    key.sort_unstable();
    key
}

/// Sentinel weight passed to [`RawAndroidFont`] when an XML `<font>` omits both `weight` and
/// `wght`, letting SFNT probing preserve `OS/2.usWeightClass` (falling back to `400` only if
/// `OS/2` is absent).
pub(crate) const UNSPECIFIED_XML_WEIGHT: FontWeight = FontWeight(0);

fn effective_xml_weight(entry: &XmlFontEntry, fallback: FontWeight) -> FontWeight {
    if let Some(weight) = entry.weight {
        return weight;
    }
    if let Some(axis) = entry
        .variations
        .iter()
        .find(|axis| axis.tag == *b"wght" && axis.value.is_finite())
    {
        return FontWeight(axis.value.round().clamp(1.0, 1000.0) as u16);
    }
    fallback
}

fn effective_xml_style(entry: &XmlFontEntry, fallback: FontStyle) -> FontStyle {
    if let Some(style) = entry.style {
        return style;
    }
    if entry
        .variations
        .iter()
        .any(|axis| axis.tag == *b"ital" && axis.value >= 0.5)
    {
        return FontStyle::Italic;
    }
    if entry
        .variations
        .iter()
        .any(|axis| axis.tag == *b"slnt" && axis.value != 0.0)
    {
        return FontStyle::Oblique;
    }
    fallback
}

fn attach_xml_metadata(
    target: &mut RawAndroidFont,
    family: &XmlFamily,
    entry: &XmlFontEntry,
    priority: usize,
) {
    if let Some(ref fam_name) = family.name
        && !target
            .xml_families
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(fam_name))
    {
        target.xml_families.push(fam_name.clone());
    }
    if target.fallback_for.is_none() {
        target.fallback_for = entry.fallback_for.clone();
    }
    if target.xml_priority.is_none() {
        target.xml_priority = Some(priority);
    }
    if target.locale.is_none() {
        target.locale = family.lang.clone();
    }
}

/// Enriches NDK-enumerated system fonts with XML family names, priorities, locales, and
/// `<axis>` variation instances.
///
/// When an XML `<font>` declares explicit `<axis>` coordinates (such as `wght=550` on a
/// variable font) that are not present among the NDK-enumerated entries for the same
/// `(basename, index)`, synthesizes a dedicated [`RawAndroidFont`] instance pointing at the
/// NDK-discovered file path so named OEM variable instances are never dropped.
pub(crate) fn enrich_raw_fonts_with_xml(
    enumerated: &mut Vec<RawAndroidFont>,
    config: &AndroidFontConfig,
    mut resolve_path: impl FnMut(&str) -> Option<PathBuf>,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<(), Error> {
    let mut by_name_index: HashMap<(String, u32), Vec<usize>> = HashMap::new();
    for (pos, font) in enumerated.iter().enumerate() {
        if let Some(name) = font.path.file_name().and_then(|n| n.to_str()) {
            by_name_index
                .entry((name.to_ascii_lowercase(), font.index))
                .or_default()
                .push(pos);
        }
    }

    for (priority, family) in config.families.iter().enumerate() {
        control.check(stage)?;
        for entry in &family.fonts {
            let basename = Path::new(&entry.filename)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_ascii_lowercase);
            let matched_positions = basename
                .as_ref()
                .and_then(|name| by_name_index.get(&(name.clone(), entry.index)))
                .cloned();
            if let Some(positions) = matched_positions {
                let entry_var_key = canonical_variation_key(&entry.variations);
                if !entry.variations.is_empty() {
                    let matching_var_positions: Vec<usize> = positions
                        .iter()
                        .copied()
                        .filter(|&pos| {
                            canonical_variation_key(&enumerated[pos].variations) == entry_var_key
                        })
                        .collect();
                    if !matching_var_positions.is_empty() {
                        for pos in matching_var_positions {
                            attach_xml_metadata(&mut enumerated[pos], family, entry, priority);
                        }
                    } else {
                        let base_path = enumerated[positions[0]].path.clone();
                        let base_locale = enumerated[positions[0]].locale.clone();
                        let new_pos = enumerated.len();
                        enumerated.push(RawAndroidFont {
                            path: base_path,
                            index: entry.index,
                            weight: effective_xml_weight(entry, UNSPECIFIED_XML_WEIGHT),
                            style: effective_xml_style(entry, FontStyle::Normal),
                            locale: family.lang.clone().or(base_locale),
                            variations: entry.variations.clone(),
                            xml_families: family.name.iter().cloned().collect(),
                            fallback_for: entry.fallback_for.clone(),
                            xml_priority: Some(priority),
                        });
                        if let Some(name) = basename {
                            by_name_index
                                .entry((name, entry.index))
                                .or_default()
                                .push(new_pos);
                        }
                    }
                } else {
                    let axis_free: Vec<usize> = positions
                        .iter()
                        .copied()
                        .filter(|&pos| enumerated[pos].variations.is_empty())
                        .collect();
                    let pool = if !axis_free.is_empty() {
                        axis_free
                    } else {
                        positions
                    };
                    let style_matched: Vec<usize> =
                        if entry.weight.is_some() || entry.style.is_some() {
                            pool.iter()
                                .copied()
                                .filter(|&pos| {
                                    entry.weight.is_none_or(|w| enumerated[pos].weight == w)
                                        && entry.style.is_none_or(|s| enumerated[pos].style == s)
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                    let targets = if !style_matched.is_empty() {
                        style_matched
                    } else {
                        pool
                    };
                    for pos in targets {
                        attach_xml_metadata(&mut enumerated[pos], family, entry, priority);
                    }
                }
            } else if let Some(path) = resolve_path(&entry.filename) {
                let new_pos = enumerated.len();
                enumerated.push(RawAndroidFont {
                    path,
                    index: entry.index,
                    weight: effective_xml_weight(entry, UNSPECIFIED_XML_WEIGHT),
                    style: effective_xml_style(entry, FontStyle::Normal),
                    locale: family.lang.clone(),
                    variations: entry.variations.clone(),
                    xml_families: family.name.iter().cloned().collect(),
                    fallback_for: entry.fallback_for.clone(),
                    xml_priority: Some(priority),
                });
                if let Some(name) = basename {
                    by_name_index
                        .entry((name, entry.index))
                        .or_default()
                        .push(new_pos);
                }
            }
        }
    }
    Ok(())
}

/// Builds raw Android font entries purely from parsed XML configuration (API < 29 fallback).
pub(crate) fn raw_fonts_from_xml(
    config: &AndroidFontConfig,
    mut resolve_path: impl FnMut(&str) -> Option<PathBuf>,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Vec<RawAndroidFont>, Error> {
    let mut fonts = Vec::new();
    for (priority, family) in config.families.iter().enumerate() {
        control.check(stage)?;
        for entry in &family.fonts {
            control.check(stage)?;
            let Some(path) = resolve_path(&entry.filename) else {
                continue;
            };
            fonts.push(RawAndroidFont {
                path,
                index: entry.index,
                weight: effective_xml_weight(entry, UNSPECIFIED_XML_WEIGHT),
                style: effective_xml_style(entry, FontStyle::Normal),
                locale: family.lang.clone(),
                variations: entry.variations.clone(),
                xml_families: family.name.iter().cloned().collect(),
                fallback_for: entry.fallback_for.clone(),
                xml_priority: Some(priority),
            });
        }
    }
    Ok(fonts)
}

/// Resolves a `<font>` filename from Android XML across the standard Android font directories
/// without allowing parent-directory (`..`) traversal.
pub(crate) fn resolve_font_path(filename: &str) -> Option<PathBuf> {
    let dirs: Vec<&Path> = ANDROID_FONT_DIRS.iter().map(Path::new).collect();
    resolve_font_path_in(filename, &dirs)
}

pub(crate) fn resolve_font_path_in(filename: &str, dirs: &[&Path]) -> Option<PathBuf> {
    let trimmed = filename.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let rel = Path::new(trimmed);
    if rel
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    if rel.is_absolute() {
        return rel.is_file().then(|| rel.to_path_buf());
    }
    for &dir in dirs {
        let candidate = dir.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn read_bounded_xml_file(
    path: &Path,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Option<Vec<u8>>, Error> {
    control.check(stage)?;
    let Ok(mut file) = File::open(path) else {
        return Ok(None);
    };
    let Ok(meta) = file.metadata() else {
        return Ok(None);
    };
    if !meta.is_file() || meta.len() > MAX_XML_BYTES as u64 {
        return Ok(None);
    }
    let expected = meta.len() as usize;
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(expected).is_err() {
        return Ok(None);
    }
    let mut buf = [0u8; 16 * 1024];
    loop {
        control.check(stage)?;
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if bytes.len().saturating_add(n) > MAX_XML_BYTES {
                    return Ok(None);
                }
                if bytes.try_reserve(n).is_err() {
                    return Ok(None);
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(None),
        }
    }
    Ok(Some(bytes))
}

#[derive(Debug)]
struct OpenElement {
    name: String,
    ignored: bool,
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    control: &'a dyn Checkpoint,
    stage: Stage,
    elements: usize,
    last_check_pos: usize,
    stack: Vec<OpenElement>,
    ignored_depth: usize,
    config: AndroidFontConfig,
    current_family: Option<XmlFamily>,
    current_font: Option<(XmlFontEntry, String)>,
    current_font_malformed: bool,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, control: &'a dyn Checkpoint, stage: Stage) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            control,
            stage,
            elements: 0,
            last_check_pos: 0,
            stack: Vec::with_capacity(MAX_XML_DEPTH),
            ignored_depth: 0,
            config: AndroidFontConfig::default(),
            current_family: None,
            current_font: None,
            current_font_malformed: false,
        }
    }

    fn maybe_checkpoint(&mut self) -> Result<(), XmlParseError> {
        if self.pos.saturating_sub(self.last_check_pos) >= 16 * 1024
            || self.elements.is_multiple_of(32)
        {
            self.last_check_pos = self.pos;
            self.control
                .check(self.stage)
                .map_err(XmlParseError::Aborted)?;
        }
        Ok(())
    }

    fn parse(mut self) -> Result<AndroidFontConfig, XmlParseError> {
        while self.pos < self.bytes.len() {
            self.maybe_checkpoint()?;
            if self.bytes[self.pos] == b'<' {
                self.parse_markup()?;
            } else {
                self.parse_text()?;
            }
        }
        if !self.stack.is_empty() {
            return Err(XmlParseError::Malformed("unclosed XML element"));
        }
        Ok(self.config)
    }

    fn parse_text(&mut self) -> Result<(), XmlParseError> {
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos] != b'<' {
            self.pos += 1;
        }
        if self.ignored_depth == 0
            && !self.current_font_malformed
            && let Some((_, ref mut text_buf)) = self.current_font
        {
            let chunk = &self.src[start..self.pos];
            match decode_xml_text_into(chunk, text_buf) {
                Ok(()) => {}
                Err(XmlParseError::Malformed(_)) => {
                    self.current_font_malformed = true;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    fn parse_markup(&mut self) -> Result<(), XmlParseError> {
        let rest = &self.src[self.pos..];
        if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end_rel) = after.find("-->") else {
                return Err(XmlParseError::Malformed("unterminated XML comment"));
            };
            self.pos += 4 + end_rel + 3;
            return Ok(());
        }
        if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let Some(end_rel) = after.find("]]>") else {
                return Err(XmlParseError::Malformed("unterminated CDATA section"));
            };
            if self.ignored_depth == 0
                && let Some((_, ref mut text_buf)) = self.current_font
            {
                text_buf.push_str(&after[..end_rel]);
            }
            self.pos += 9 + end_rel + 3;
            return Ok(());
        }
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end_rel) = after.find("?>") else {
                return Err(XmlParseError::Malformed(
                    "unterminated processing instruction",
                ));
            };
            self.pos += 2 + end_rel + 2;
            return Ok(());
        }
        if rest.starts_with("<!") {
            // Reject <!DOCTYPE, <!ENTITY, and any other DTD/markup declaration immediately.
            return Err(XmlParseError::DisallowedMarkup(
                "DOCTYPE and ENTITY declarations are disallowed",
            ));
        }
        if rest.starts_with("</") {
            self.pos += 2;
            return self.parse_end_tag();
        }
        self.pos += 1; // skip '<'
        self.parse_start_tag()
    }

    fn parse_start_tag(&mut self) -> Result<(), XmlParseError> {
        let name = self.read_name()?;
        if name.is_empty() {
            return Err(XmlParseError::Malformed("empty XML element name"));
        }
        self.elements = self.elements.saturating_add(1);
        if self.elements > MAX_XML_ELEMENTS {
            return Err(XmlParseError::MaxElementsExceeded);
        }
        if self.stack.len() >= MAX_XML_DEPTH {
            return Err(XmlParseError::MaxDepthExceeded);
        }

        if name == "font"
            && self.current_family.is_some()
            && self.ignored_depth == 0
            && self.current_font.is_some()
        {
            // Recover locally from an unclosed previous `<font>` before a sibling `<font>`.
            self.discard_open_font();
        }

        let recoverable_font =
            name == "font" && self.current_family.is_some() && self.ignored_depth == 0;
        let recoverable_axis =
            name == "axis" && self.current_font.is_some() && self.ignored_depth == 0;
        let attr_start = self.pos;
        let (attrs, self_closing) = match self.parse_tag_attributes() {
            Ok(parsed) => parsed,
            Err(XmlParseError::Malformed(_)) if recoverable_font => {
                self.pos = attr_start;
                self.skip_malformed_font_element()?;
                return Ok(());
            }
            Err(XmlParseError::Malformed(_)) if recoverable_axis => {
                self.pos = attr_start;
                self.current_font_malformed = true;
                self.skip_malformed_start_tag()?;
                return Ok(());
            }
            Err(err) => return Err(err),
        };

        let elem_ignored = attrs
            .iter()
            .find(|(k, _)| *k == "ignore")
            .is_some_and(|(_, v)| v.eq_ignore_ascii_case("true") || v == "1");
        let effective_ignored = self.ignored_depth > 0 || elem_ignored;

        if !effective_ignored {
            self.on_start_element(name, &attrs);
        }

        if self_closing {
            if !effective_ignored {
                self.on_end_element(name);
            }
        } else {
            if elem_ignored {
                self.ignored_depth += 1;
            }
            self.stack.push(OpenElement {
                name: name.to_owned(),
                ignored: elem_ignored,
            });
        }
        Ok(())
    }

    fn parse_tag_attributes(&mut self) -> Result<(XmlAttrs<'a>, bool), XmlParseError> {
        let mut attrs: XmlAttrs<'a> = Vec::new();
        let self_closing;
        loop {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                return Err(XmlParseError::Malformed("unterminated start tag"));
            }
            match self.bytes[self.pos] {
                b'>' => {
                    self.pos += 1;
                    self_closing = false;
                    break;
                }
                b'/' => {
                    if self.bytes.get(self.pos + 1) != Some(&b'>') {
                        return Err(XmlParseError::Malformed("expected '/>'"));
                    }
                    self.pos += 2;
                    self_closing = true;
                    break;
                }
                _ => {
                    let attr_name = self.read_name()?;
                    if attr_name.is_empty() {
                        return Err(XmlParseError::Malformed("invalid XML attribute name"));
                    }
                    self.skip_ws();
                    if self.bytes.get(self.pos) != Some(&b'=') {
                        return Err(XmlParseError::Malformed("expected '=' after attribute"));
                    }
                    self.pos += 1;
                    self.skip_ws();
                    let attr_val = self.read_attr_value()?;
                    attrs.push((attr_name, attr_val));
                }
            }
        }
        Ok((attrs, self_closing))
    }

    fn discard_open_font(&mut self) {
        self.current_font = None;
        self.current_font_malformed = false;
        while let Some(top) = self.stack.last() {
            if top.name == "font" {
                let popped = self.stack.pop();
                if popped.is_some_and(|e| e.ignored) {
                    self.ignored_depth = self.ignored_depth.saturating_sub(1);
                }
                break;
            }
            if top.name == "family" {
                break;
            }
            let popped = self.stack.pop();
            if popped.is_some_and(|e| e.ignored) {
                self.ignored_depth = self.ignored_depth.saturating_sub(1);
            }
        }
    }

    /// Skips a malformed start tag up to and including `>` (returning `Ok(Some(self_closing))`),
    /// or stops immediately before the next `<` / EOF (returning `Ok(None)`).
    fn skip_malformed_start_tag(&mut self) -> Result<Option<bool>, XmlParseError> {
        while self.pos < self.bytes.len() {
            self.maybe_checkpoint()?;
            match self.bytes[self.pos] {
                b'>' => {
                    let self_closing = self.pos > 0 && self.bytes[self.pos - 1] == b'/';
                    self.pos += 1;
                    return Ok(Some(self_closing));
                }
                b'<' => {
                    // Unclosed start tag followed immediately by another tag; stop before `<`.
                    return Ok(None);
                }
                b'"' | b'\'' => {
                    let quote = self.bytes[self.pos];
                    self.pos += 1;
                    while self.pos < self.bytes.len()
                        && self.bytes[self.pos] != quote
                        && self.bytes[self.pos] != b'<'
                        && self.bytes[self.pos] != b'>'
                    {
                        self.pos += 1;
                    }
                    if self.bytes.get(self.pos) == Some(&quote) {
                        self.pos += 1;
                    }
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
        Ok(None)
    }

    /// Skips a syntactically malformed `<font ...>` entry without aborting the surrounding
    /// `<family>` or document, while still honoring cancellation and rejecting `<!` markup.
    fn skip_malformed_font_element(&mut self) -> Result<(), XmlParseError> {
        let Some(self_closing) = self.skip_malformed_start_tag()? else {
            return Ok(());
        };
        if self_closing {
            return Ok(());
        }
        while self.pos < self.bytes.len() {
            self.maybe_checkpoint()?;
            if self.bytes[self.pos] != b'<' {
                self.pos += 1;
                continue;
            }
            let rest = &self.src[self.pos..];
            if let Some(after) = rest.strip_prefix("<!--") {
                let Some(end_rel) = after.find("-->") else {
                    return Err(XmlParseError::Malformed("unterminated XML comment"));
                };
                self.pos += 4 + end_rel + 3;
                continue;
            }
            if let Some(after) = rest.strip_prefix("<![CDATA[") {
                let Some(end_rel) = after.find("]]>") else {
                    return Err(XmlParseError::Malformed("unterminated CDATA section"));
                };
                self.pos += 9 + end_rel + 3;
                continue;
            }
            if rest.starts_with("<!") {
                return Err(XmlParseError::DisallowedMarkup(
                    "DOCTYPE and ENTITY declarations are disallowed",
                ));
            }
            if let Some(after_close) = rest.strip_prefix("</font") {
                let trimmed = after_close.trim_start_matches(|c: char| c.is_ascii_whitespace());
                if trimmed.starts_with('>') {
                    let ws_len = after_close.len() - trimmed.len();
                    self.pos += 6 + ws_len + 1;
                    return Ok(());
                }
            }
            // Stop before a sibling `<font`, `</family`, or `</familyset` so recovery never
            // swallows healthy following entries.
            if rest.starts_with("<font")
                && rest
                    .as_bytes()
                    .get(5)
                    .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
            {
                return Ok(());
            }
            if rest.starts_with("</family") || rest.starts_with("</familyset") {
                return Ok(());
            }
            // Skip nested child tags like `<axis .../>` inside the malformed `<font>`.
            if let Some(end_rel) = rest.find('>') {
                self.pos += end_rel + 1;
            } else {
                self.pos = self.bytes.len();
            }
        }
        Ok(())
    }

    fn parse_end_tag(&mut self) -> Result<(), XmlParseError> {
        self.skip_ws();
        let name = self.read_name()?;
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'>') {
            return Err(XmlParseError::Malformed("unterminated end tag"));
        }
        self.pos += 1;
        let Some(mut open) = self.stack.pop() else {
            return Err(XmlParseError::Malformed("unexpected closing XML tag"));
        };
        if open.name != name {
            if name == "font"
                && self.current_family.is_some()
                && self.current_font.is_none()
                && open.name == "family"
            {
                // Stray `</font>` inside `<family>` (e.g. after recovering a malformed `<font>`).
                self.stack.push(open);
                return Ok(());
            }
            if name == "axis"
                && self.current_font.is_some()
                && self.current_font_malformed
                && open.name == "font"
            {
                // Stray `</axis>` inside `<font>` after recovering a malformed `<axis ...>`.
                self.stack.push(open);
                return Ok(());
            }
            if name == "font"
                && self.current_font.is_some()
                && self.stack.iter().any(|entry| entry.name == "font")
            {
                // Recover from an unclosed child element (such as `<axis ...>`) inside `<font>`.
                if open.ignored {
                    self.ignored_depth = self.ignored_depth.saturating_sub(1);
                }
                while let Some(next) = self.stack.pop() {
                    if next.name == "font" {
                        open = next;
                        break;
                    }
                    if next.ignored {
                        self.ignored_depth = self.ignored_depth.saturating_sub(1);
                    }
                }
            } else if name == "family"
                && self.current_font.is_some()
                && self.stack.iter().any(|entry| entry.name == "family")
            {
                // Recover from an unclosed `<font>` right before `</family>` by discarding only
                // the broken `<font>` entry and closing `<family>` cleanly.
                self.current_font = None;
                self.current_font_malformed = false;
                if open.ignored {
                    self.ignored_depth = self.ignored_depth.saturating_sub(1);
                }
                while let Some(next) = self.stack.pop() {
                    if next.name == "family" {
                        open = next;
                        break;
                    }
                    if next.ignored {
                        self.ignored_depth = self.ignored_depth.saturating_sub(1);
                    }
                }
            } else {
                return Err(XmlParseError::Malformed("mismatched XML closing tag"));
            }
        }
        if self.ignored_depth == 0 {
            self.on_end_element(name);
        }
        if open.ignored {
            self.ignored_depth = self.ignored_depth.saturating_sub(1);
        }
        Ok(())
    }

    fn on_start_element(&mut self, name: &str, attrs: &[(&str, String)]) {
        let attr = |key: &str| -> Option<&str> {
            attrs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.as_str())
        };
        match name {
            "family" => {
                if self.current_family.is_none() {
                    let family_name = attr("name")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let lang = attr("lang")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let variant = attr("variant")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let customization_type = attr("customizationType")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    self.current_family = Some(XmlFamily {
                        name: family_name,
                        lang,
                        variant,
                        customization_type,
                        priority: self.config.families.len(),
                        fonts: Vec::new(),
                    });
                }
            }
            "font" => {
                if self.current_family.is_some() && self.current_font.is_none() {
                    let mut malformed = false;
                    let index = match attr("index").map(str::trim).filter(|s| !s.is_empty()) {
                        Some(raw) => match raw.parse::<u32>() {
                            Ok(val) => val,
                            Err(_) => {
                                malformed = true;
                                0
                            }
                        },
                        None => 0,
                    };
                    let weight = match attr("weight").map(str::trim).filter(|s| !s.is_empty()) {
                        Some(raw) => match raw.parse::<u16>() {
                            Ok(0) => None,
                            Ok(w) => Some(FontWeight(w.clamp(1, 1000))),
                            Err(_) => {
                                malformed = true;
                                None
                            }
                        },
                        None => None,
                    };
                    let style = attr("style").and_then(|v| {
                        let trimmed = v.trim();
                        if trimmed.eq_ignore_ascii_case("italic") {
                            Some(FontStyle::Italic)
                        } else if trimmed.eq_ignore_ascii_case("oblique") {
                            Some(FontStyle::Oblique)
                        } else if trimmed.eq_ignore_ascii_case("normal") {
                            Some(FontStyle::Normal)
                        } else {
                            None
                        }
                    });
                    let fallback_for = attr("fallbackFor")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let post_script_name = attr("postScriptName")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    self.current_font_malformed = malformed;
                    self.current_font = Some((
                        XmlFontEntry {
                            filename: String::new(),
                            index,
                            weight,
                            style,
                            fallback_for,
                            post_script_name,
                            variations: Vec::new(),
                        },
                        String::new(),
                    ));
                }
            }
            "axis" => {
                if let Some((ref mut font, _)) = self.current_font
                    && let (Some(tag_str), Some(val_str)) = (attr("tag"), attr("stylevalue"))
                    && let Ok(tag) = <[u8; 4]>::try_from(tag_str.as_bytes())
                    && let Ok(value) = val_str.trim().parse::<f32>()
                    && value.is_finite()
                {
                    font.variations.push(Variation::new(tag, value));
                }
            }
            "alias" => {
                if let (Some(from), Some(to)) = (attr("name"), attr("to")) {
                    let from = from.trim();
                    let to = to.trim();
                    if !from.is_empty() && !to.is_empty() {
                        let weight = attr("weight")
                            .and_then(|v| v.trim().parse::<u16>().ok())
                            .filter(|&w| w > 0)
                            .map(|w| FontWeight(w.clamp(1, 1000)));
                        self.config.aliases.push(XmlAlias {
                            name: from.to_owned(),
                            to: to.to_owned(),
                            weight,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn on_end_element(&mut self, name: &str) {
        match name {
            "font" => {
                let malformed = std::mem::take(&mut self.current_font_malformed);
                if let Some((mut font, text)) = self.current_font.take() {
                    let filename = text.trim();
                    let safe_path = !filename.is_empty()
                        && !filename.contains('\0')
                        && !Path::new(filename)
                            .components()
                            .any(|component| matches!(component, Component::ParentDir));
                    if !malformed
                        && safe_path
                        && let Some(ref mut family) = self.current_family
                    {
                        font.filename = filename.to_owned();
                        family.fonts.push(font);
                    }
                }
            }
            "family" => {
                if let Some(family) = self.current_family.take()
                    && !family.fonts.is_empty()
                {
                    self.config.families.push(family);
                }
            }
            _ => {}
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn read_name(&mut self) -> Result<&'a str, XmlParseError> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(&self.src[start..self.pos])
    }

    fn read_attr_value(&mut self) -> Result<String, XmlParseError> {
        let Some(&quote @ (b'"' | b'\'')) = self.bytes.get(self.pos) else {
            return Err(XmlParseError::Malformed("expected quoted attribute value"));
        };
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.bytes.len()
            && self.bytes[self.pos] != quote
            && self.bytes[self.pos] != b'<'
        {
            self.pos += 1;
        }
        let raw = &self.src[start..self.pos];
        if self.pos >= self.bytes.len() || self.bytes[self.pos] == b'<' {
            // Inspect scanned prefix for disallowed entities (e.g. `&xxe;`) before reporting
            // a locally recoverable malformed attribute.
            let mut scratch = String::new();
            if let Err(err @ XmlParseError::DisallowedMarkup(_)) =
                decode_xml_text_into(raw, &mut scratch)
            {
                return Err(err);
            }
            return Err(XmlParseError::Malformed(if self.pos >= self.bytes.len() {
                "unterminated attribute value"
            } else {
                "unexpected '<' in attribute value"
            }));
        }
        self.pos += 1; // skip closing quote
        let mut out = String::with_capacity(raw.len());
        decode_xml_text_into(raw, &mut out)?;
        Ok(out)
    }
}

fn decode_xml_text_into(input: &str, out: &mut String) -> Result<(), XmlParseError> {
    if !input.contains('&') {
        out.push_str(input);
        return Ok(());
    }
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'&' {
                i += 1;
            }
            out.push_str(&input[start..i]);
            continue;
        }
        let rest = &input[i + 1..];
        let Some(semi) = rest.find(';') else {
            return Err(XmlParseError::Malformed("unterminated XML entity"));
        };
        let entity = &rest[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            num if num.starts_with('#') => {
                let code =
                    if let Some(hex) = num.strip_prefix("#x").or_else(|| num.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num[1..].parse::<u32>().ok()
                    };
                let Some(ch) = code.and_then(char::from_u32) else {
                    return Err(XmlParseError::Malformed("invalid numeric XML entity"));
                };
                out.push(ch);
            }
            _ => return Err(XmlParseError::DisallowedMarkup("unknown XML entity")),
        }
        i += 1 + semi + 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{CancellationToken, NoopCheckpoint};
    use crate::test_font::TempDir;

    #[test]
    fn parses_android_15_font_fallback_xml_with_ignore_axes_and_fallback_for() {
        let xml = br#"<?xml version="1.0" encoding="utf-8"?>
        <!-- Android 15 font_fallback.xml -->
        <familyset version="23">
            <family name="sans-serif">
                <font weight="400" style="normal" postScriptName="RobotoFlex-Regular">RobotoFlex-Regular.ttf
                    <axis tag="wght" stylevalue="400" />
                    <axis tag="wdth" stylevalue="100" />
                </font>
                <font weight="700" style="normal" ignore="true">IgnoredBold.ttf</font>
            </family>
            <family name="ignored-family" ignore="true">
                <font weight="400" style="normal">ShouldNotAppear.ttf</font>
            </family>
            <family lang="zh-Hans">
                <font weight="400" style="normal" index="2">NotoSansCJK-Regular.ttc</font>
                <font weight="400" style="normal" index="2" fallbackFor="serif">NotoSerifCJK-Regular.ttc</font>
            </family>
            <alias name="sans-serif-medium" to="sans-serif" weight="500" />
            <alias name="arial" to="sans-serif" />
        </familyset>"#;

        let config = AndroidFontConfig::parse_bytes(xml, &NoopCheckpoint, Stage::Admission)
            .expect("valid Android 15 font_fallback.xml");
        assert_eq!(config.families.len(), 2);

        let sans = &config.families[0];
        assert_eq!(sans.name.as_deref(), Some("sans-serif"));
        assert_eq!(sans.fonts.len(), 1);
        assert_eq!(sans.fonts[0].filename, "RobotoFlex-Regular.ttf");
        assert_eq!(
            sans.fonts[0].post_script_name.as_deref(),
            Some("RobotoFlex-Regular")
        );
        assert_eq!(
            sans.fonts[0].variations,
            vec![
                Variation::new(*b"wght", 400.0),
                Variation::new(*b"wdth", 100.0),
            ]
        );

        let zh = &config.families[1];
        assert_eq!(zh.name, None);
        assert_eq!(zh.lang.as_deref(), Some("zh-Hans"));
        assert_eq!(zh.fonts.len(), 2);
        assert_eq!(zh.fonts[0].index, 2);
        assert_eq!(zh.fonts[0].fallback_for, None);
        assert_eq!(zh.fonts[1].fallback_for.as_deref(), Some("serif"));

        assert_eq!(
            config.resolve_alias("sans-serif-medium"),
            Some(("sans-serif", Some(FontWeight(500))))
        );
        assert_eq!(config.resolve_alias("ARIAL"), Some(("sans-serif", None)));
        assert_eq!(config.resolve_alias("unknown"), None);
    }

    #[test]
    fn parses_legacy_fonts_xml_with_bom_entities_and_cdata() {
        let mut xml = Vec::from("\u{feff}".as_bytes());
        xml.extend_from_slice(
            br#"<familyset version="22">
                <family name="serif" variant="compact">
                    <font weight="400" style="normal"><![CDATA[NotoSerif-Regular.ttf]]></font>
                    <font weight="400" style="italic">Noto&amp;Serif-Italic&#46;ttf</font>
                </family>
            </familyset>"#,
        );
        let config = AndroidFontConfig::parse_bytes(&xml, &NoopCheckpoint, Stage::Admission)
            .expect("legacy fonts.xml");
        assert_eq!(config.families.len(), 1);
        assert_eq!(config.families[0].variant.as_deref(), Some("compact"));
        assert_eq!(
            config.families[0].fonts[0].filename,
            "NotoSerif-Regular.ttf"
        );
        assert_eq!(
            config.families[0].fonts[1].filename,
            "Noto&Serif-Italic.ttf"
        );
        assert_eq!(config.families[0].fonts[1].style, Some(FontStyle::Italic));
    }

    #[test]
    fn merges_oem_fonts_customization_overlay_and_overrides_named_families() {
        let base_xml = br#"<familyset>
            <family name="sans-serif">
                <font weight="400" style="normal">Roboto-Regular.ttf</font>
            </family>
            <alias name="oem-ui" to="sans-serif" />
        </familyset>"#;
        let overlay_xml = br#"<fonts-modification version="1">
            <family customizationType="new-named-family" name="sans-serif">
                <font weight="400" style="normal">OemSans-Regular.ttf</font>
            </family>
            <family customizationType="new-named-family" name="oem-display">
                <font weight="700" style="normal">OemDisplay-Bold.ttf</font>
            </family>
            <alias name="oem-ui" to="oem-display" weight="600" />
        </fonts-modification>"#;

        let mut config =
            AndroidFontConfig::parse_bytes(base_xml, &NoopCheckpoint, Stage::Admission).unwrap();
        let overlay =
            AndroidFontConfig::parse_bytes(overlay_xml, &NoopCheckpoint, Stage::Admission).unwrap();
        config.merge_overlay(overlay);

        assert_eq!(config.families.len(), 2);
        assert_eq!(config.families[0].name.as_deref(), Some("sans-serif"));
        assert_eq!(config.families[0].fonts[0].filename, "OemSans-Regular.ttf");
        assert_eq!(config.families[1].name.as_deref(), Some("oem-display"));
        assert_eq!(
            config.resolve_alias("oem-ui"),
            Some(("oem-display", Some(FontWeight(600))))
        );
    }

    #[test]
    fn alias_resolution_enforces_cycle_protection_and_max_depth() {
        let mut config = AndroidFontConfig::default();
        config.aliases.push(XmlAlias {
            name: "a".into(),
            to: "b".into(),
            weight: Some(FontWeight(500)),
        });
        config.aliases.push(XmlAlias {
            name: "b".into(),
            to: "a".into(),
            weight: None,
        });
        assert_eq!(config.resolve_alias("a"), None);

        // Chain of length 8 resolves; length 9 exceeds MAX_ALIAS_DEPTH.
        let mut chain = AndroidFontConfig::default();
        for i in 0..MAX_ALIAS_DEPTH {
            chain.aliases.push(XmlAlias {
                name: format!("h{i}"),
                to: format!("h{}", i + 1),
                weight: (i == 0).then_some(FontWeight(600)),
            });
        }
        assert_eq!(
            chain.resolve_alias("h0"),
            Some(("h8", Some(FontWeight(600))))
        );
        chain.aliases.push(XmlAlias {
            name: format!("h{MAX_ALIAS_DEPTH}"),
            to: "too-deep".into(),
            weight: None,
        });
        assert_eq!(chain.resolve_alias("h0"), None);
    }

    #[test]
    fn enforces_dos_limits_rejects_doctype_entity_and_honors_cancellation() {
        // > 2 MiB rejected immediately.
        let huge = vec![b' '; MAX_XML_BYTES + 1];
        assert!(matches!(
            AndroidFontConfig::parse_bytes(&huge, &NoopCheckpoint, Stage::Admission),
            Err(XmlParseError::TooLarge)
        ));

        // DOCTYPE and ENTITY rejected immediately.
        let doctype = b"<!DOCTYPE familyset [<!ENTITY x \"abc\">]><familyset/>";
        assert!(matches!(
            AndroidFontConfig::parse_bytes(doctype, &NoopCheckpoint, Stage::Admission),
            Err(XmlParseError::DisallowedMarkup(_))
        ));
        let unknown_entity = b"<familyset><family><font>&xxe;</font></family></familyset>";
        assert!(matches!(
            AndroidFontConfig::parse_bytes(unknown_entity, &NoopCheckpoint, Stage::Admission),
            Err(XmlParseError::DisallowedMarkup(_))
        ));

        // Nesting depth > MAX_XML_DEPTH rejected without recursion.
        let mut deep = String::new();
        for _ in 0..=MAX_XML_DEPTH {
            deep.push_str("<a>");
        }
        for _ in 0..=MAX_XML_DEPTH {
            deep.push_str("</a>");
        }
        assert!(matches!(
            AndroidFontConfig::parse_bytes(deep.as_bytes(), &NoopCheckpoint, Stage::Admission),
            Err(XmlParseError::MaxDepthExceeded)
        ));

        // Element count > MAX_XML_ELEMENTS rejected.
        let mut many = String::from("<familyset>");
        for _ in 0..=MAX_XML_ELEMENTS {
            many.push_str("<a/>");
        }
        many.push_str("</familyset>");
        assert!(matches!(
            AndroidFontConfig::parse_bytes(many.as_bytes(), &NoopCheckpoint, Stage::Admission),
            Err(XmlParseError::MaxElementsExceeded)
        ));

        // Cooperative cancellation propagates Abort.
        let token = CancellationToken::new();
        token.cancel();
        assert!(matches!(
            AndroidFontConfig::parse_bytes(b"<familyset/>", &token, Stage::Admission),
            Err(XmlParseError::Aborted(Abort::Cancelled))
        ));
    }

    #[test]
    fn resolve_font_path_prefers_updatable_dir_and_rejects_traversal() {
        let dir = TempDir::new();
        let updatable = dir.path().join("data_fonts");
        let system = dir.path().join("system_fonts");
        std::fs::create_dir_all(&updatable).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(updatable.join("Roboto.ttf"), b"new").unwrap();
        std::fs::write(system.join("Roboto.ttf"), b"old").unwrap();
        std::fs::write(system.join("Serif.ttf"), b"serif").unwrap();

        let search = [updatable.as_path(), system.as_path()];
        assert_eq!(
            resolve_font_path_in("Roboto.ttf", &search),
            Some(updatable.join("Roboto.ttf"))
        );
        assert_eq!(
            resolve_font_path_in("Serif.ttf", &search),
            Some(system.join("Serif.ttf"))
        );
        assert_eq!(resolve_font_path_in("../Roboto.ttf", &search), None);
        assert_eq!(resolve_font_path_in("", &search), None);

        // load_from_paths picks first existing primary XML and merges overlay + records stamps.
        let primary1 = dir.path().join("missing_fallback.xml");
        let primary2 = dir.path().join("fonts.xml");
        let overlay = dir.path().join("fonts_customization.xml");
        std::fs::write(
            &primary2,
            b"<familyset><family name=\"sans-serif\"><font weight=\"400\">Roboto.ttf</font></family></familyset>",
        )
        .unwrap();
        std::fs::write(
            &overlay,
            b"<fonts-modification><alias name=\"ui\" to=\"sans-serif\"/></fonts-modification>",
        )
        .unwrap();
        let (loaded, stamps) = AndroidFontConfig::load_from_paths(
            &[primary1.as_path(), primary2.as_path()],
            &[overlay.as_path()],
            &NoopCheckpoint,
            Stage::Admission,
        )
        .unwrap();
        let loaded = loaded.expect("loaded XML config");
        assert_eq!(loaded.resolve_alias("ui"), Some(("sans-serif", None)));
        assert_eq!(stamps.len(), 3);
        assert_eq!(stamps[0].1, FileStampProbe::Missing);
        assert!(matches!(stamps[1].1, FileStampProbe::Present(_)));
        assert!(matches!(stamps[2].1, FileStampProbe::Present(_)));

        // OEM overlay and font directory tables include Android/HarmonyOS OEM partitions.
        assert!(ANDROID_OVERLAY_XML_PATHS.contains(&"/system_ext/etc/fonts_customization.xml"));
        assert!(ANDROID_FONT_DIRS.contains(&"/sys_prod/fonts"));
    }

    #[test]
    fn alias_resolution_normalizes_oem_whitespace_and_hyphens() {
        let xml = br#"<familyset>
            <family name="Xiaomi Sans">
                <font weight="400" style="normal">MiSansVF.ttf</font>
            </family>
            <alias name="Xiaomi-Sans-Medium" to="Xiaomi Sans" weight="500" />
            <alias name="Mi Sans" to="Xiaomi-Sans-Medium" />
        </familyset>"#;
        let config = AndroidFontConfig::parse_bytes(xml, &NoopCheckpoint, Stage::Admission)
            .expect("OEM alias XML");
        assert_eq!(
            config.resolve_alias("XiaomiSansMedium"),
            Some(("Xiaomi Sans", Some(FontWeight(500))))
        );
        assert_eq!(
            config.resolve_alias("Mi-Sans"),
            Some(("Xiaomi Sans", Some(FontWeight(500))))
        );
        assert_eq!(
            config.resolve_alias("MiSans"),
            Some(("Xiaomi Sans", Some(FontWeight(500))))
        );

        // Normalized self-loop ("Xiaomi-Sans" -> "XiaomiSans") must terminate safely.
        let mut loop_cfg = AndroidFontConfig::default();
        loop_cfg.aliases.push(XmlAlias {
            name: "Xiaomi-Sans".into(),
            to: "XiaomiSans".into(),
            weight: None,
        });
        assert_eq!(loop_cfg.resolve_alias("Xiaomi Sans"), None);
    }

    #[test]
    fn recovers_locally_from_malformed_font_entries_without_dropping_document() {
        let xml = br#"<familyset version="23">
            <family name="sans-serif">
                <font weight=400>UnquotedAttr.ttf</font>
                <font badAttr>MissingEquals.ttf</font>
                <font index="not-a-number" weight="400">BadIndex.ttf</font>
                <font weight="not-a-weight">BadWeight.ttf</font>
                <font weight="400">../Escape.ttf</font>
                <font weight="400">Bare&Ampersand.ttf</font>
                <font weight="400">UnclosedBeforeSibling.ttf
                <font weight="500" style="normal">GoodRegular.ttf
                    <axis tag="wght" stylevalue="500">
                </font>
                <font weight="700" style="normal">GoodBold.ttf</font>
                <font weight="800">UnclosedAtFamilyEnd.ttf
            </family>
            <family lang="zh-Hant,zh-Bopo">
                <font weight="400" index="3">NotoSansCJK-Regular.ttc</font>
            </family>
        </familyset>"#;

        let config = AndroidFontConfig::parse_bytes(xml, &NoopCheckpoint, Stage::Admission)
            .expect("malformed <font> entries should be skipped locally");
        assert_eq!(config.families.len(), 2);
        let sans = &config.families[0];
        let filenames: Vec<&str> = sans.fonts.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(filenames, vec!["GoodRegular.ttf", "GoodBold.ttf"]);
        assert_eq!(
            sans.fonts[0].variations,
            vec![Variation::new(*b"wght", 500.0)]
        );
        assert_eq!(config.families[1].lang.as_deref(), Some("zh-Hant,zh-Bopo"));
        assert_eq!(config.families[1].fonts[0].index, 3);
    }

    #[test]
    fn load_from_paths_merges_font_fallback_and_legacy_fonts_xml_complementarily() {
        let dir = TempDir::new();
        let fallback_xml = dir.path().join("font_fallback.xml");
        let legacy_xml = dir.path().join("fonts.xml");

        std::fs::write(
            &fallback_xml,
            br#"<familyset version="23">
                <family name="sans-serif">
                    <font weight="400">RobotoFlex.ttf</font>
                </family>
                <family lang="zh-Hans">
                    <font weight="400" index="2">NotoSansCJK-Regular.ttc</font>
                </family>
                <alias name="arial" to="sans-serif" />
            </familyset>"#,
        )
        .unwrap();
        std::fs::write(
            &legacy_xml,
            br#"<familyset version="22">
                <family name="sans-serif">
                    <font weight="400">LegacyRoboto.ttf</font>
                </family>
                <family name="Xiaomi Sans">
                    <font weight="400">MiSansVF.ttf</font>
                </family>
                <family lang="zh-Hans">
                    <font weight="400" index="2">NotoSansCJK-Regular.ttc</font>
                </family>
                <family lang="zh-Hant,zh-Bopo">
                    <font weight="400" index="3">NotoSansCJK-Regular.ttc</font>
                </family>
                <alias name="arial" to="legacy-sans" />
                <alias name="mi-sans" to="Xiaomi Sans" />
            </familyset>"#,
        )
        .unwrap();

        let (loaded, stamps) = AndroidFontConfig::load_from_paths(
            &[fallback_xml.as_path(), legacy_xml.as_path()],
            &[],
            &NoopCheckpoint,
            Stage::Admission,
        )
        .unwrap();
        let loaded = loaded.expect("merged primary XML");
        assert_eq!(stamps.len(), 2);

        // Primary font_fallback.xml wins on shared `sans-serif` and `arial`.
        let sans = loaded
            .families
            .iter()
            .find(|f| f.name.as_deref() == Some("sans-serif"))
            .unwrap();
        assert_eq!(sans.fonts[0].filename, "RobotoFlex.ttf");
        assert_eq!(loaded.resolve_alias("arial"), Some(("sans-serif", None)));

        // Legacy fonts.xml complements missing OEM named family, alias, and zh-Hant fallback
        // without duplicating the already-present zh-Hans entry.
        let xiaomi = loaded
            .families
            .iter()
            .find(|f| f.name.as_deref() == Some("Xiaomi Sans"))
            .expect("OEM family from fonts.xml");
        assert_eq!(xiaomi.fonts[0].filename, "MiSansVF.ttf");
        assert_eq!(loaded.resolve_alias("MiSans"), Some(("Xiaomi Sans", None)));

        let zh_hans_count = loaded
            .families
            .iter()
            .filter(|f| f.lang.as_deref() == Some("zh-Hans"))
            .count();
        assert_eq!(zh_hans_count, 1);
        assert!(
            loaded
                .families
                .iter()
                .any(|f| f.lang.as_deref() == Some("zh-Hant,zh-Bopo"))
        );
    }

    #[test]
    fn enrich_raw_fonts_preserves_xml_axis_variation_instances_on_ndk_api29_merge() {
        let xml = br#"<familyset version="23">
            <family name="Xiaomi Sans">
                <font weight="400" style="normal">MiSansVF.ttf
                    <axis tag="wght" stylevalue="400" />
                </font>
                <font weight="550" style="normal">MiSansVF.ttf
                    <axis tag="wght" stylevalue="550" />
                </font>
                <font>MiSansVF.ttf
                    <axis tag="wght" stylevalue="700" />
                    <axis tag="ital" stylevalue="1" />
                </font>
            </family>
            <family name="mi-sans-alias">
                <font weight="550" style="normal">MiSansVF.ttf
                    <axis tag="wght" stylevalue="550" />
                </font>
            </family>
        </familyset>"#;
        let config =
            AndroidFontConfig::parse_bytes(xml, &NoopCheckpoint, Stage::Admission).unwrap();

        // Simulate NDK API 29+ returning only the default wght=400 instance for MiSansVF.ttf.
        let mut enumerated = vec![RawAndroidFont {
            path: PathBuf::from("/product/fonts/MiSansVF.ttf"),
            index: 0,
            weight: FontWeight(400),
            style: FontStyle::Normal,
            locale: None,
            variations: vec![Variation::new(*b"wght", 400.0)],
            xml_families: Vec::new(),
            fallback_for: None,
            xml_priority: None,
        }];

        enrich_raw_fonts_with_xml(
            &mut enumerated,
            &config,
            |_| None,
            &NoopCheckpoint,
            Stage::Admission,
        )
        .unwrap();

        // Expect 3 distinct instances: 400 (enriched NDK), 550 (synthesized once and shared with
        // second family), and 700+ital (synthesized with axis-derived weight/style).
        assert_eq!(enumerated.len(), 3);
        assert_eq!(enumerated[0].weight, FontWeight(400));
        assert_eq!(enumerated[0].xml_families, vec!["Xiaomi Sans"]);

        assert_eq!(
            enumerated[1].path,
            PathBuf::from("/product/fonts/MiSansVF.ttf")
        );
        assert_eq!(enumerated[1].weight, FontWeight(550));
        assert_eq!(
            enumerated[1].variations,
            vec![Variation::new(*b"wght", 550.0)]
        );
        assert_eq!(
            enumerated[1].xml_families,
            vec!["Xiaomi Sans", "mi-sans-alias"]
        );

        assert_eq!(enumerated[2].weight, FontWeight(700));
        assert_eq!(enumerated[2].style, FontStyle::Italic);
        assert_eq!(
            enumerated[2].variations,
            vec![
                Variation::new(*b"wght", 700.0),
                Variation::new(*b"ital", 1.0),
            ]
        );
    }

    #[test]
    fn omits_weight_sentinel_zero_when_xml_omits_weight_and_wght_axis() {
        let xml = br#"<familyset>
            <family name="sans-serif">
                <font>BoldWithoutAttr.ttf</font>
                <font>VarCondensed.ttf<axis tag="wdth" stylevalue="75" /></font>
                <font weight="600">SemiBold.ttf</font>
                <font>AxisBold.ttf<axis tag="wght" stylevalue="700" /></font>
            </family>
        </familyset>"#;
        let config =
            AndroidFontConfig::parse_bytes(xml, &NoopCheckpoint, Stage::Admission).unwrap();

        let from_xml = raw_fonts_from_xml(
            &config,
            |name| Some(PathBuf::from(format!("/system/fonts/{name}"))),
            &NoopCheckpoint,
            Stage::Admission,
        )
        .unwrap();
        assert_eq!(from_xml.len(), 4);
        assert_eq!(from_xml[0].weight, UNSPECIFIED_XML_WEIGHT);
        assert_eq!(from_xml[1].weight, UNSPECIFIED_XML_WEIGHT);
        assert_eq!(from_xml[2].weight, FontWeight(600));
        assert_eq!(from_xml[3].weight, FontWeight(700));

        // Enriching with an existing NDK face that lacks `wdth=75` synthesizes the XML instance
        // with `UNSPECIFIED_XML_WEIGHT` (`FontWeight(0)`), and missing files added via resolve_path
        // also receive `UNSPECIFIED_XML_WEIGHT`.
        let mut enumerated = vec![RawAndroidFont {
            path: PathBuf::from("/system/fonts/VarCondensed.ttf"),
            index: 0,
            weight: FontWeight(400),
            style: FontStyle::Normal,
            locale: None,
            variations: Vec::new(),
            xml_families: Vec::new(),
            fallback_for: None,
            xml_priority: None,
        }];
        enrich_raw_fonts_with_xml(
            &mut enumerated,
            &config,
            |name| {
                (name == "BoldWithoutAttr.ttf")
                    .then(|| PathBuf::from("/system/fonts/BoldWithoutAttr.ttf"))
            },
            &NoopCheckpoint,
            Stage::Admission,
        )
        .unwrap();
        let bold_entry = enumerated
            .iter()
            .find(|f| f.path.ends_with("BoldWithoutAttr.ttf"))
            .unwrap();
        assert_eq!(bold_entry.weight, UNSPECIFIED_XML_WEIGHT);
        let condensed_entry = enumerated
            .iter()
            .find(|f| f.variations == vec![Variation::new(*b"wdth", 75.0)])
            .unwrap();
        assert_eq!(condensed_entry.weight, UNSPECIFIED_XML_WEIGHT);
    }

    #[test]
    fn recovers_unclosed_font_quotes_and_malformed_axis_without_bypassing_security_checks() {
        // 1. Unclosed attribute quotes (both mid-family and last-in-family) must not swallow
        //    subsequent `<font>` entries or the enclosing `</family>`.
        let xml = br#"<familyset version="23">
            <family name="sans-serif">
                <font weight="400>BadMidDouble.ttf</font>
                <font weight="700">GoodAfterDouble.ttf</font>
                <font style='italic>BadMidSingle.ttf</font>
                <font weight="500">GoodAfterSingle.ttf</font>
                <font weight="400">BadAxisUnquoted.ttf
                    <axis tag=wght stylevalue="400" />
                </font>
                <font weight="400">BadAxisUnclosedQuote.ttf
                    <axis tag="wght stylevalue="400" />
                </font>
                <font weight="400">BadAxisWithCloseTag.ttf
                    <axis tag="wght stylevalue="400"></axis>
                </font>
                <font weight="400">BadAxisUnclosedTag.ttf
                    <axis tag="wght"
                </font>
                <font weight="600">GoodAfterAxes.ttf</font>
                <font weight="800>BadLastWithClose.ttf</font>
            </family>
            <family name="serif">
                <font weight="400">GoodSerif.ttf</font>
                <font weight="700>BadLastUnclosed.ttf
            </family>
        </familyset>"#;

        let config = AndroidFontConfig::parse_bytes(xml, &NoopCheckpoint, Stage::Admission)
            .expect("unclosed quotes and malformed <axis> should recover locally");
        assert_eq!(config.families.len(), 2);
        let sans_files: Vec<&str> = config.families[0]
            .fonts
            .iter()
            .map(|f| f.filename.as_str())
            .collect();
        assert_eq!(
            sans_files,
            vec![
                "GoodAfterDouble.ttf",
                "GoodAfterSingle.ttf",
                "GoodAfterAxes.ttf",
            ]
        );
        let serif_files: Vec<&str> = config.families[1]
            .fonts
            .iter()
            .map(|f| f.filename.as_str())
            .collect();
        assert_eq!(serif_files, vec!["GoodSerif.ttf"]);

        // 2. Disallowed markup (`<!DOCTYPE`, `<!ENTITY`, `&xxe;`) must NEVER be bypassed by
        //    malformed `<font>` or `<axis>` recovery.
        for disallowed in [
            b"<familyset><family><font weight=\"400><!DOCTYPE x></font></family></familyset>"
                .as_slice(),
            b"<familyset><family><font weight=\"400<!ENTITY x 'a'>\"></font></family></familyset>"
                .as_slice(),
            b"<familyset><family><font weight=\"&xxe;>Bad.ttf</font></family></familyset>"
                .as_slice(),
            b"<familyset><family><font>A.ttf<axis tag=\"&xxe; /></font></family></familyset>"
                .as_slice(),
            b"<familyset><family><font>A.ttf<axis tag=\"w><!DOCTYPE x></font></family></familyset>"
                .as_slice(),
        ] {
            assert!(
                matches!(
                    AndroidFontConfig::parse_bytes(disallowed, &NoopCheckpoint, Stage::Admission),
                    Err(XmlParseError::DisallowedMarkup(_))
                ),
                "expected DisallowedMarkup for {:?}",
                std::str::from_utf8(disallowed)
            );
        }
    }
}
