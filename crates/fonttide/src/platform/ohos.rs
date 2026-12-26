//! HarmonyOS NEXT / OpenHarmony `fontconfig.json` parser and native family/fallback resolver.
//!
//! Zero external dependencies: uses a strictly bounded iterative JSON parser (no recursion,
//! <= 2 MiB input, <= 16 nesting depth, bounded token/node count, cooperative [`Checkpoint`]
//! polling) to parse `/system/etc/fontconfig.json` and `/sys_prod/etc/fontconfig.json`.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use unicase::UniCase;

use crate::control::{Checkpoint, Stage};
use crate::error::{Error, io_error};
use crate::face::{FontStyle, FontWeight};
use crate::preset::parse_locale_parts;
use crate::query::GenericFamily;

/// Default HarmonyOS NEXT / OpenHarmony font configuration JSON paths in load order.
pub(crate) const OHOS_FONTCONFIG_PATHS: &[&str] = &[
    "/system/etc/fontconfig.json",
    "/sys_prod/etc/fontconfig.json",
];

/// Fallback HarmonyOS font directories used when `fontconfig.json` is absent or omits `fontdir`.
pub(crate) const OHOS_DEFAULT_FONT_DIRS: &[&str] = &[
    "/data/service/el1/public/for-all-app/fonts",
    "/sys_prod/fonts",
    "/system/fonts",
    "/vendor/fonts",
];

/// Hard upper bound on a single `fontconfig.json` file (2 MiB).
pub(crate) const MAX_OHOS_JSON_BYTES: usize = 2 * 1024 * 1024;
/// Maximum JSON container nesting depth (arrays/objects).
pub(crate) const MAX_OHOS_JSON_DEPTH: usize = 16;
/// Maximum JSON AST nodes permitted in a single file.
pub(crate) const MAX_OHOS_JSON_VALUES: usize = 65_536;
/// Maximum alias resolution hops to prevent cycles.
pub(crate) const MAX_OHOS_ALIAS_DEPTH: usize = 8;

/// A single font entry inside a HarmonyOS `generic` family group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OhosGenericFace {
    pub(crate) file: String,
    pub(crate) weight: FontWeight,
    pub(crate) style: FontStyle,
    pub(crate) lang: Option<String>,
    pub(crate) index: u32,
}

/// An explicit family alias mapping (`name` -> `to`, optional weight override).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OhosAlias {
    pub(crate) name: String,
    pub(crate) to: String,
    pub(crate) weight: Option<FontWeight>,
}

/// A locale-tagged fallback entry from the `fallback` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OhosFallbackEntry {
    pub(crate) lang: Option<String>,
    pub(crate) file: String,
    pub(crate) weight: FontWeight,
    pub(crate) style: FontStyle,
    pub(crate) fallback_for: Option<String>,
}

/// Parsed HarmonyOS NEXT `fontconfig.json` configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HarmonyFontConfig {
    pub(crate) font_dirs: Vec<PathBuf>,
    pub(crate) generic: HashMap<UniCase<String>, Vec<OhosGenericFace>>,
    pub(crate) aliases: HashMap<UniCase<String>, OhosAlias>,
    pub(crate) fallbacks: Vec<OhosFallbackEntry>,
}

impl HarmonyFontConfig {
    /// Loads and merges HarmonyOS system font configurations from `/system/etc/fontconfig.json`
    /// and `/sys_prod/etc/fontconfig.json`. Missing or malformed files are skipped gracefully.
    #[allow(dead_code)]
    pub(crate) fn load_system(control: &dyn Checkpoint) -> Result<Self, Error> {
        let paths: Vec<&Path> = OHOS_FONTCONFIG_PATHS.iter().map(Path::new).collect();
        Self::load_from_paths(&paths, control)
    }

    /// Loads and merges one or more HarmonyOS `fontconfig.json` files in order.
    ///
    /// Propagates cooperative cancellation (`Error::Aborted`), while missing, unreadable,
    /// oversized, or malformed JSON files are skipped gracefully so discovery never crashes.
    pub(crate) fn load_from_paths(
        paths: &[&Path],
        control: &dyn Checkpoint,
    ) -> Result<Self, Error> {
        let mut merged = Self::default();
        for &path in paths {
            control.check(Stage::Discovery)?;
            let bytes = match read_bounded_json_file(path, control) {
                Ok(Some(bytes)) => bytes,
                Ok(None) => continue,
                Err(err @ Error::Aborted(_)) => return Err(err),
                Err(_) => continue,
            };
            match Self::parse_bytes(&bytes, control) {
                Ok(parsed) => merged.merge(parsed),
                Err(err @ Error::Aborted(_)) => return Err(err),
                Err(_) => continue,
            }
        }
        Ok(merged)
    }

    /// Parses a single HarmonyOS `fontconfig.json` byte slice with strict DoS bounds.
    pub(crate) fn parse_bytes(bytes: &[u8], control: &dyn Checkpoint) -> Result<Self, Error> {
        control.check(Stage::Discovery)?;
        if bytes.len() > MAX_OHOS_JSON_BYTES {
            return Err(Error::InvalidFont {
                path: None,
                message: "HarmonyOS fontconfig.json exceeds maximum allowed size".into(),
            });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::InvalidFont {
            path: None,
            message: "HarmonyOS fontconfig.json is not valid UTF-8".into(),
        })?;
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let root = parse_json_bounded(text, control)?;
        let mut config = Self::default();
        let JsonValue::Object(entries) = root else {
            return Err(Error::InvalidFont {
                path: None,
                message: "HarmonyOS fontconfig.json root must be a JSON object".into(),
            });
        };

        for (key, value) in entries {
            control.check(Stage::Discovery)?;
            if key.eq_ignore_ascii_case("fontdir") {
                if let JsonValue::Array(dirs) = value {
                    for dir in dirs {
                        if let JsonValue::String(path_str) = dir {
                            let trimmed = path_str.trim();
                            if !trimmed.is_empty() {
                                let pb = PathBuf::from(trimmed);
                                if !config.font_dirs.contains(&pb) {
                                    config.font_dirs.push(pb);
                                }
                            }
                        }
                    }
                }
            } else if key.eq_ignore_ascii_case("generic") {
                if let JsonValue::Array(groups) = value {
                    for group in groups {
                        control.check(Stage::Discovery)?;
                        parse_generic_group(group, &mut config);
                    }
                }
            } else if key.eq_ignore_ascii_case("alias") {
                if let JsonValue::Array(aliases) = value {
                    for item in aliases {
                        control.check(Stage::Discovery)?;
                        parse_alias_entry(item, &mut config);
                    }
                }
            } else if key.eq_ignore_ascii_case("fallback")
                && let JsonValue::Array(groups) = value
            {
                for group in groups {
                    control.check(Stage::Discovery)?;
                    parse_fallback_entry(group, &mut config);
                }
            }
        }
        Ok(config)
    }

    fn merge(&mut self, other: Self) {
        for dir in other.font_dirs {
            if !self.font_dirs.contains(&dir) {
                self.font_dirs.push(dir);
            }
        }
        for (key, faces) in other.generic {
            let entry = self.generic.entry(key).or_default();
            for face in faces {
                if !entry.contains(&face) {
                    entry.push(face);
                }
            }
        }
        for (key, alias) in other.aliases {
            self.aliases.insert(key, alias);
        }
        for fb in other.fallbacks {
            if !self.fallbacks.contains(&fb) {
                self.fallbacks.push(fb);
            }
        }
    }

    /// Returns parsed `fontdir` entries followed by any missing default HarmonyOS font directories.
    pub(crate) fn effective_font_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = self.font_dirs.clone();
        for &default_dir in OHOS_DEFAULT_FONT_DIRS {
            let pb = PathBuf::from(default_dir);
            if !dirs.contains(&pb) {
                dirs.push(pb);
            }
        }
        dirs
    }

    /// Resolves an alias chain with a strict hop cap (`MAX_OHOS_ALIAS_DEPTH`), breaking
    /// immediately on cycles.
    ///
    /// Returns `(canonical_family, optional_weight_override)`.
    pub(crate) fn resolve_alias<'a>(&'a self, name: &'a str) -> (&'a str, Option<FontWeight>) {
        let same_name = |a: &str, b: &str| {
            unicase::eq(a, b) || crate::platform::family_names_match_normalized(a, b)
        };
        let mut current = name;
        let mut weight_override = None;
        let mut visited: [&str; MAX_OHOS_ALIAS_DEPTH] = [""; MAX_OHOS_ALIAS_DEPTH];
        let mut hops = 0usize;
        while hops < MAX_OHOS_ALIAS_DEPTH {
            let alias = self
                .aliases
                .get(&UniCase::new(current.to_owned()))
                .or_else(|| {
                    self.aliases.values().find(|entry| {
                        crate::platform::family_names_match_normalized(&entry.name, current)
                    })
                });
            let Some(alias) = alias else {
                break;
            };
            if weight_override.is_none() {
                weight_override = alias.weight;
            }
            if visited[..hops]
                .iter()
                .any(|seen| same_name(seen, alias.to.as_str()))
                || same_name(alias.to.as_str(), current)
            {
                break;
            }
            visited[hops] = current;
            current = alias.to.as_str();
            hops += 1;
        }
        (current, weight_override)
    }

    fn lookup_generic_faces(&self, name: &str) -> Option<&[OhosGenericFace]> {
        if let Some(faces) = self.generic.get(&UniCase::new(name.to_owned())) {
            return Some(faces.as_slice());
        }
        self.generic
            .iter()
            .find(|(key, _)| crate::platform::family_names_match_normalized(key.as_ref(), name))
            .map(|(_, faces)| faces.as_slice())
    }

    /// Resolves a CSS generic family (`sans-serif`, `serif`, `monospace`, `system-ui`, etc.)
    /// to ordered candidate font filenames/entries from this configuration.
    pub(crate) fn resolve_generic(
        &self,
        generic: GenericFamily,
        language: Option<&str>,
    ) -> Vec<&OhosGenericFace> {
        let lookup_names: &[&str] = match generic {
            GenericFamily::SansSerif => &["sans-serif", "HarmonyOS-Sans"],
            GenericFamily::Serif => &["serif", "HarmonyOS-Serif"],
            GenericFamily::Monospace => &["monospace", "HarmonyOS-Sans-Mono"],
            GenericFamily::SystemUi => &["system-ui", "HarmonyOS-Sans", "sans-serif"],
            GenericFamily::Cursive => &["cursive", "serif", "sans-serif"],
            GenericFamily::Fantasy => &["fantasy", "sans-serif"],
        };
        for &name in lookup_names {
            let (resolved, _) = self.resolve_alias(name);
            if let Some(faces) = self.lookup_generic_faces(resolved)
                && !faces.is_empty()
            {
                return rank_generic_faces(faces, language);
            }
        }
        Vec::new()
    }

    /// Resolves an arbitrary family or alias name against `aliases` and `generic` entries.
    pub(crate) fn resolve_family(
        &self,
        family: &str,
        language: Option<&str>,
    ) -> (Vec<&OhosGenericFace>, Option<FontWeight>) {
        let (canonical, weight_override) = self.resolve_alias(family);
        if let Some(faces) = self.lookup_generic_faces(canonical) {
            return (rank_generic_faces(faces, language), weight_override);
        }
        (Vec::new(), weight_override)
    }

    /// Returns ordered fallback entries prioritized for `language` (supporting CJK BCP 47 locales
    /// such as `zh-Hans`, `zh-Hant`, `ja`, `ko`, and optional `fallback_for` family hints).
    pub(crate) fn fallback_entries(
        &self,
        language: Option<&str>,
        fallback_for: Option<&str>,
    ) -> Vec<&OhosFallbackEntry> {
        let mut ranked: Vec<(u8, usize, &OhosFallbackEntry)> = self
            .fallbacks
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let rank = fallback_match_rank(entry, language, fallback_for);
                (rank, idx, entry)
            })
            .collect();
        ranked.sort_unstable_by_key(|&(rank, idx, _)| (rank, idx));
        ranked.into_iter().map(|(_, _, entry)| entry).collect()
    }

    /// Resolves a filename declared in `fontconfig.json` against `font_dirs` without allowing
    /// parent-directory (`..`) traversal, returning `Some(path)` only when the file exists on disk.
    #[allow(dead_code)]
    pub(crate) fn resolve_font_path(&self, file: &str) -> Option<PathBuf> {
        let trimmed = file.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return None;
        }
        let candidate = Path::new(trimmed);
        if candidate
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return None;
        }
        if candidate.is_absolute() {
            return candidate.is_file().then(|| candidate.to_path_buf());
        }
        let dirs = self.effective_font_dirs();
        for dir in &dirs {
            let joined = dir.join(candidate);
            if joined.is_file() {
                return Some(joined);
            }
        }
        None
    }
}

/// Returns effective HarmonyOS system font directories parsed from `fontconfig.json` (plus
/// built-in fallback directories) when running on `target_env = "ohos"`.
#[cfg(all(target_os = "linux", target_env = "ohos"))]
pub(crate) fn system_font_dirs() -> Vec<PathBuf> {
    match HarmonyFontConfig::load_system(&crate::NoopCheckpoint) {
        Ok(config) => config.effective_font_dirs(),
        Err(_) => OHOS_DEFAULT_FONT_DIRS.iter().map(PathBuf::from).collect(),
    }
}

fn rank_generic_faces<'a>(
    faces: &'a [OhosGenericFace],
    language: Option<&str>,
) -> Vec<&'a OhosGenericFace> {
    let mut ranked: Vec<(u8, usize, &'a OhosGenericFace)> = faces
        .iter()
        .enumerate()
        .map(|(idx, face)| {
            let lang_rank = match (language, face.lang.as_deref()) {
                (Some(req), Some(entry_lang)) if locale_matches(req, entry_lang) => 0,
                (_, None) => 1,
                _ => 2,
            };
            (lang_rank, idx, face)
        })
        .collect();
    ranked.sort_unstable_by_key(|&(rank, idx, _)| (rank, idx));
    ranked.into_iter().map(|(_, _, face)| face).collect()
}

fn fallback_match_rank(
    entry: &OhosFallbackEntry,
    language: Option<&str>,
    fallback_for: Option<&str>,
) -> u8 {
    let family_matches = match (fallback_for, entry.fallback_for.as_deref()) {
        (Some(req), Some(target)) => unicase::eq(req, target),
        (_, None) => true,
        (None, Some(_)) => false,
    };
    let lang_rank = match (language, entry.lang.as_deref()) {
        (Some(req), Some(entry_lang)) => locale_specificity_rank(req, entry_lang),
        (None, None) => 1,
        (None, Some(_)) => 2,
        (Some(_), None) => 3,
    };
    if family_matches {
        lang_rank
    } else {
        lang_rank.saturating_add(5)
    }
}

fn locale_matches(requested: &str, candidate: &str) -> bool {
    locale_specificity_rank(requested, candidate) <= 1
}

/// Returns `0` for an exact/script match (e.g. `zh-Hans` vs `zh-Hans`, `zh-CN` -> `zh-Hans`,
/// `zh-TW`/`zh-HK` -> `zh-Hant`), `1` for same primary language, `4` for non-match or script
/// conflict (strictly worse than a language-neutral fallback at rank `3`).
fn locale_specificity_rank(requested: &str, candidate: &str) -> u8 {
    let mut best = 4u8;
    for req_tok in requested
        .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
    {
        for cand_tok in candidate
            .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
        {
            best = best.min(locale_specificity_rank_single(req_tok, cand_tok));
            if best == 0 {
                return 0;
            }
        }
    }
    best
}

fn locale_specificity_rank_single(requested: &str, candidate: &str) -> u8 {
    if unicase::eq(requested, candidate) {
        return 0;
    }
    let (req_lang, req_script, req_region) = parse_locale_parts(requested);
    let (cand_lang, cand_script, cand_region) = parse_locale_parts(candidate);
    let (Some(rl), Some(cl)) = (req_lang, cand_lang) else {
        return 4;
    };
    if !rl.eq_ignore_ascii_case(cl) {
        return 4;
    }
    let normalize_zh_script =
        |script: Option<&str>, region: Option<&str>| -> Option<&'static str> {
            if let Some(s) = script {
                if s.eq_ignore_ascii_case("hans") {
                    return Some("Hans");
                }
                if s.eq_ignore_ascii_case("hant") {
                    return Some("Hant");
                }
            }
            if let Some(r) = region {
                if r.eq_ignore_ascii_case("cn") || r.eq_ignore_ascii_case("sg") {
                    return Some("Hans");
                }
                if r.eq_ignore_ascii_case("tw")
                    || r.eq_ignore_ascii_case("hk")
                    || r.eq_ignore_ascii_case("mo")
                {
                    return Some("Hant");
                }
            }
            None
        };
    if rl.eq_ignore_ascii_case("zh") {
        let rs = normalize_zh_script(req_script, req_region);
        let cs = normalize_zh_script(cand_script, cand_region);
        if rs.is_some() && rs == cs {
            return 0;
        }
        if rs.is_some() && cs.is_some() && rs != cs {
            return 4;
        }
    }
    if let (Some(rs), Some(cs)) = (req_script, cand_script)
        && !rs.eq_ignore_ascii_case(cs)
    {
        return 4;
    }
    1
}

fn parse_generic_group(group: JsonValue, config: &mut HarmonyFontConfig) {
    let JsonValue::Object(fields) = group else {
        return;
    };
    let mut primary_name: Option<String> = None;
    let mut extra_aliases: Vec<(String, Option<FontWeight>)> = Vec::new();
    let mut faces: Vec<OhosGenericFace> = Vec::new();

    for (key, value) in fields {
        if key.eq_ignore_ascii_case("alias") {
            match value {
                JsonValue::String(name) if !name.trim().is_empty() => {
                    primary_name = Some(name.trim().to_owned());
                }
                JsonValue::Array(items) => {
                    for item in items {
                        if let JsonValue::Object(map) = item {
                            for (alias_name, w) in map {
                                let trimmed = alias_name.trim();
                                if !trimmed.is_empty() {
                                    let weight = json_weight(&w).filter(|fw| fw.0 > 0);
                                    extra_aliases.push((trimmed.to_owned(), weight));
                                }
                            }
                        } else if let JsonValue::String(s) = item
                            && !s.trim().is_empty()
                        {
                            extra_aliases.push((s.trim().to_owned(), None));
                        }
                    }
                }
                _ => {}
            }
        } else if key.eq_ignore_ascii_case("name") {
            if let JsonValue::String(name) = value
                && !name.trim().is_empty()
                && primary_name.is_none()
            {
                primary_name = Some(name.trim().to_owned());
            }
        } else if key.eq_ignore_ascii_case("family") {
            match value {
                JsonValue::Array(items) => {
                    for item in items {
                        parse_generic_face_item(item, &mut faces);
                    }
                }
                JsonValue::String(file) if !file.trim().is_empty() => {
                    faces.push(OhosGenericFace {
                        file: file.trim().to_owned(),
                        weight: FontWeight::NORMAL,
                        style: FontStyle::Normal,
                        lang: None,
                        index: 0,
                    });
                }
                _ => {}
            }
        }
    }

    let Some(canonical) =
        primary_name.or_else(|| extra_aliases.first().map(|(first, _)| first.clone()))
    else {
        return;
    };

    if !faces.is_empty() {
        let entry = config
            .generic
            .entry(UniCase::new(canonical.clone()))
            .or_default();
        for face in faces {
            if !entry.contains(&face) {
                entry.push(face);
            }
        }
    }
    for (alias_name, weight) in extra_aliases {
        if !unicase::eq(alias_name.as_str(), canonical.as_str()) {
            config.aliases.insert(
                UniCase::new(alias_name.clone()),
                OhosAlias {
                    name: alias_name,
                    to: canonical.clone(),
                    weight,
                },
            );
        }
    }
}

fn parse_generic_face_item(item: JsonValue, out: &mut Vec<OhosGenericFace>) {
    match item {
        JsonValue::String(file) => {
            let trimmed = file.trim();
            if !trimmed.is_empty() {
                out.push(OhosGenericFace {
                    file: trimmed.to_owned(),
                    weight: FontWeight::NORMAL,
                    style: FontStyle::Normal,
                    lang: None,
                    index: 0,
                });
            }
        }
        JsonValue::Object(fields) => {
            let mut file = None;
            let mut weight = FontWeight::NORMAL;
            let mut style = FontStyle::Normal;
            let mut lang = None;
            let mut index = 0u32;
            for (k, v) in fields {
                if k.eq_ignore_ascii_case("file") {
                    if let JsonValue::String(s) = v
                        && !s.trim().is_empty()
                    {
                        file = Some(s.trim().to_owned());
                    }
                } else if k.eq_ignore_ascii_case("weight") {
                    if let Some(w) = json_weight(&v) {
                        weight = w;
                    }
                } else if k.eq_ignore_ascii_case("style") {
                    if let JsonValue::String(s) = v {
                        style = parse_style_str(&s);
                    }
                } else if k.eq_ignore_ascii_case("lang") {
                    if let JsonValue::String(s) = v
                        && !s.trim().is_empty()
                    {
                        lang = Some(s.trim().to_owned());
                    }
                } else if k.eq_ignore_ascii_case("index")
                    && let JsonValue::Number(n) = v
                    && n.is_finite()
                    && n >= 0.0
                {
                    index = (n as u64).min(u64::from(u32::MAX)) as u32;
                }
            }
            if let Some(file) = file {
                out.push(OhosGenericFace {
                    file,
                    weight,
                    style,
                    lang,
                    index,
                });
            }
        }
        _ => {}
    }
}

fn parse_alias_entry(item: JsonValue, config: &mut HarmonyFontConfig) {
    let JsonValue::Object(fields) = item else {
        return;
    };
    let mut name = None;
    let mut to = None;
    let mut weight = None;
    let mut single_pair: Option<(String, String)> = None;
    if fields.len() == 1
        && let Some((k, JsonValue::String(v))) = fields.first()
        && !k.eq_ignore_ascii_case("name")
        && !k.eq_ignore_ascii_case("to")
    {
        single_pair = Some((k.clone(), v.clone()));
    }
    for (k, v) in fields {
        if k.eq_ignore_ascii_case("name") || k.eq_ignore_ascii_case("alias") {
            if let JsonValue::String(s) = v
                && !s.trim().is_empty()
            {
                name = Some(s.trim().to_owned());
            }
        } else if k.eq_ignore_ascii_case("to") {
            if let JsonValue::String(s) = v
                && !s.trim().is_empty()
            {
                to = Some(s.trim().to_owned());
            }
        } else if k.eq_ignore_ascii_case("weight") {
            weight = json_weight(&v);
        }
    }
    let (name, to) = match (name, to) {
        (Some(n), Some(t)) => (n, t),
        _ => match single_pair {
            Some((k, v)) if !k.trim().is_empty() && !v.trim().is_empty() => {
                (k.trim().to_owned(), v.trim().to_owned())
            }
            _ => return,
        },
    };
    config
        .aliases
        .insert(UniCase::new(name.clone()), OhosAlias { name, to, weight });
}

fn parse_fallback_entry(item: JsonValue, config: &mut HarmonyFontConfig) {
    let JsonValue::Object(fields) = item else {
        return;
    };
    // Flat format: { "lang": "zh-Hans", "file": "HarmonyOS_Sans_SC.ttf", "weight": 400, "fallbackFor": "sans-serif" }
    let has_file_key = fields.iter().any(|(k, _)| k.eq_ignore_ascii_case("file"));
    if has_file_key {
        let mut lang = None;
        let mut file = None;
        let mut weight = FontWeight::NORMAL;
        let mut style = FontStyle::Normal;
        let mut fallback_for = None;
        for (k, v) in fields {
            if k.eq_ignore_ascii_case("file") {
                if let JsonValue::String(s) = v
                    && !s.trim().is_empty()
                {
                    file = Some(s.trim().to_owned());
                }
            } else if k.eq_ignore_ascii_case("lang") {
                if let JsonValue::String(s) = v
                    && !s.trim().is_empty()
                {
                    lang = Some(s.trim().to_owned());
                }
            } else if k.eq_ignore_ascii_case("weight") {
                if let Some(w) = json_weight(&v) {
                    weight = w;
                }
            } else if k.eq_ignore_ascii_case("style") {
                if let JsonValue::String(s) = v {
                    style = parse_style_str(&s);
                }
            } else if k.eq_ignore_ascii_case("fallbackFor")
                && let JsonValue::String(s) = v
                && !s.trim().is_empty()
            {
                fallback_for = Some(s.trim().to_owned());
            }
        }
        if let Some(file) = file {
            config.fallbacks.push(OhosFallbackEntry {
                lang,
                file,
                weight,
                style,
                fallback_for,
            });
        }
        return;
    }

    // OpenHarmony grouped format: { "english": [ { "zh-Hans": "HarmonyOS_Sans_SC.ttf" }, ... ] }
    // or { "zh-Hans": "HarmonyOS_Sans_SC.ttf" }.
    for (k, v) in fields {
        match v {
            JsonValue::String(file) if !file.trim().is_empty() => {
                let lang = (!k.trim().is_empty()).then(|| k.trim().to_owned());
                config.fallbacks.push(OhosFallbackEntry {
                    lang,
                    file: file.trim().to_owned(),
                    weight: FontWeight::NORMAL,
                    style: FontStyle::Normal,
                    fallback_for: None,
                });
            }
            JsonValue::Array(items) => {
                let group_hint = (!k.trim().is_empty()
                    && !k.eq_ignore_ascii_case("english")
                    && !k.eq_ignore_ascii_case("default"))
                .then(|| k.trim().to_owned());
                for sub in items {
                    if let JsonValue::Object(sub_fields) = sub {
                        let sub_has_file = sub_fields
                            .iter()
                            .any(|(sk, _)| sk.eq_ignore_ascii_case("file"));
                        if sub_has_file {
                            parse_fallback_entry(JsonValue::Object(sub_fields), config);
                        } else {
                            for (lang_key, file_val) in sub_fields {
                                if let JsonValue::String(file) = file_val
                                    && !file.trim().is_empty()
                                {
                                    let lang = (!lang_key.trim().is_empty())
                                        .then(|| lang_key.trim().to_owned());
                                    config.fallbacks.push(OhosFallbackEntry {
                                        lang,
                                        file: file.trim().to_owned(),
                                        weight: FontWeight::NORMAL,
                                        style: FontStyle::Normal,
                                        fallback_for: group_hint.clone(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn json_weight(value: &JsonValue) -> Option<FontWeight> {
    let JsonValue::Number(n) = value else {
        return None;
    };
    if !n.is_finite() || *n < 0.0 {
        return None;
    }
    let rounded = n.round().clamp(0.0, 1000.0) as u16;
    // HarmonyOS / OpenHarmony sometimes specifies weights as 1..=10 or 100..=1000.
    let weight = if (1..=10).contains(&rounded) {
        rounded * 100
    } else {
        rounded
    };
    Some(FontWeight(weight))
}

fn parse_style_str(s: &str) -> FontStyle {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("italic") {
        FontStyle::Italic
    } else if trimmed.eq_ignore_ascii_case("oblique") {
        FontStyle::Oblique
    } else {
        FontStyle::Normal
    }
}

fn read_bounded_json_file(path: &Path, control: &dyn Checkpoint) -> Result<Option<Vec<u8>>, Error> {
    control.check(Stage::Discovery)?;
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(None);
        }
        Err(err) => return Err(io_error(path, err)),
    };
    if let Ok(meta) = file.metadata()
        && meta.len() > MAX_OHOS_JSON_BYTES as u64
    {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        control.check(Stage::Discovery)?;
        let n = file.read(&mut chunk).map_err(|err| io_error(path, err))?;
        if n == 0 {
            break;
        }
        if bytes.len().saturating_add(n) > MAX_OHOS_JSON_BYTES {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    Ok(Some(bytes))
}

// ============================================================================
// Strictly bounded, zero-recursion iterative JSON parser (no serde_json)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

enum Container {
    Array(Vec<JsonValue>),
    Object {
        entries: Vec<(String, JsonValue)>,
        pending_key: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    Value,
    AfterValue,
    ObjectKeyOrEnd,
    ObjectKey,
    Colon,
}

fn json_err(message: &'static str) -> Error {
    Error::InvalidFont {
        path: None,
        message: message.into(),
    }
}

fn parse_json_bounded(input: &str, control: &dyn Checkpoint) -> Result<JsonValue, Error> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut stack: Vec<Container> = Vec::new();
    let mut root: Option<JsonValue> = None;
    let mut expect = Expect::Value;
    let mut value_count = 0usize;

    let skip_ws = |pos: &mut usize| {
        while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        }
    };

    let push_value = |val: JsonValue,
                      stack: &mut Vec<Container>,
                      root: &mut Option<JsonValue>|
     -> Result<(), Error> {
        match stack.last_mut() {
            None => {
                if root.is_some() {
                    return Err(json_err("multiple top-level JSON values"));
                }
                *root = Some(val);
            }
            Some(Container::Array(items)) => items.push(val),
            Some(Container::Object {
                entries,
                pending_key,
            }) => {
                let key = pending_key
                    .take()
                    .ok_or_else(|| json_err("JSON object value without key"))?;
                entries.push((key, val));
            }
        }
        Ok(())
    };

    loop {
        if value_count.is_multiple_of(256) {
            control.check(Stage::Discovery)?;
        }
        skip_ws(&mut pos);
        match expect {
            Expect::Value => {
                if pos >= bytes.len() {
                    return Err(json_err("unexpected end of JSON input"));
                }
                let b = bytes[pos];
                match b {
                    b'[' => {
                        if stack.len() >= MAX_OHOS_JSON_DEPTH {
                            return Err(json_err("JSON nesting depth limit exceeded"));
                        }
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        pos += 1;
                        skip_ws(&mut pos);
                        if pos < bytes.len() && bytes[pos] == b']' {
                            pos += 1;
                            push_value(JsonValue::Array(Vec::new()), &mut stack, &mut root)?;
                            expect = Expect::AfterValue;
                        } else {
                            stack.push(Container::Array(Vec::new()));
                            expect = Expect::Value;
                        }
                    }
                    b'{' => {
                        if stack.len() >= MAX_OHOS_JSON_DEPTH {
                            return Err(json_err("JSON nesting depth limit exceeded"));
                        }
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        pos += 1;
                        stack.push(Container::Object {
                            entries: Vec::new(),
                            pending_key: None,
                        });
                        expect = Expect::ObjectKeyOrEnd;
                    }
                    b'"' => {
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        let s = parse_json_string(input, &mut pos)?;
                        push_value(JsonValue::String(s), &mut stack, &mut root)?;
                        expect = Expect::AfterValue;
                    }
                    b't' => {
                        if bytes.get(pos..pos + 4) != Some(b"true") {
                            return Err(json_err("invalid JSON literal"));
                        }
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        pos += 4;
                        push_value(JsonValue::Bool(true), &mut stack, &mut root)?;
                        expect = Expect::AfterValue;
                    }
                    b'f' => {
                        if bytes.get(pos..pos + 5) != Some(b"false") {
                            return Err(json_err("invalid JSON literal"));
                        }
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        pos += 5;
                        push_value(JsonValue::Bool(false), &mut stack, &mut root)?;
                        expect = Expect::AfterValue;
                    }
                    b'n' => {
                        if bytes.get(pos..pos + 4) != Some(b"null") {
                            return Err(json_err("invalid JSON literal"));
                        }
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        pos += 4;
                        push_value(JsonValue::Null, &mut stack, &mut root)?;
                        expect = Expect::AfterValue;
                    }
                    b'-' | b'0'..=b'9' => {
                        value_count += 1;
                        if value_count > MAX_OHOS_JSON_VALUES {
                            return Err(json_err("JSON value count limit exceeded"));
                        }
                        let num = parse_json_number(input, &mut pos)?;
                        push_value(JsonValue::Number(num), &mut stack, &mut root)?;
                        expect = Expect::AfterValue;
                    }
                    _ => return Err(json_err("unexpected token in JSON value")),
                }
            }
            Expect::ObjectKeyOrEnd => {
                if pos >= bytes.len() {
                    return Err(json_err("unterminated JSON object"));
                }
                if bytes[pos] == b'}' {
                    pos += 1;
                    let Some(Container::Object { entries, .. }) = stack.pop() else {
                        return Err(json_err("mismatched JSON object close"));
                    };
                    push_value(JsonValue::Object(entries), &mut stack, &mut root)?;
                    expect = Expect::AfterValue;
                } else {
                    expect = Expect::ObjectKey;
                }
            }
            Expect::ObjectKey => {
                if pos >= bytes.len() || bytes[pos] != b'"' {
                    return Err(json_err("expected string key in JSON object"));
                }
                let key = parse_json_string(input, &mut pos)?;
                let Some(Container::Object { pending_key, .. }) = stack.last_mut() else {
                    return Err(json_err("JSON key outside object"));
                };
                *pending_key = Some(key);
                expect = Expect::Colon;
            }
            Expect::Colon => {
                if pos >= bytes.len() || bytes[pos] != b':' {
                    return Err(json_err("expected ':' after JSON object key"));
                }
                pos += 1;
                expect = Expect::Value;
            }
            Expect::AfterValue => match stack.last() {
                None => {
                    if pos != bytes.len() {
                        return Err(json_err("trailing characters after JSON root"));
                    }
                    return root.ok_or_else(|| json_err("empty JSON document"));
                }
                Some(Container::Array(_)) => {
                    if pos >= bytes.len() {
                        return Err(json_err("unterminated JSON array"));
                    }
                    match bytes[pos] {
                        b',' => {
                            pos += 1;
                            expect = Expect::Value;
                        }
                        b']' => {
                            pos += 1;
                            let Some(Container::Array(items)) = stack.pop() else {
                                return Err(json_err("mismatched JSON array close"));
                            };
                            push_value(JsonValue::Array(items), &mut stack, &mut root)?;
                            expect = Expect::AfterValue;
                        }
                        _ => return Err(json_err("expected ',' or ']' in JSON array")),
                    }
                }
                Some(Container::Object { .. }) => {
                    if pos >= bytes.len() {
                        return Err(json_err("unterminated JSON object"));
                    }
                    match bytes[pos] {
                        b',' => {
                            pos += 1;
                            expect = Expect::ObjectKey;
                        }
                        b'}' => {
                            pos += 1;
                            let Some(Container::Object { entries, .. }) = stack.pop() else {
                                return Err(json_err("mismatched JSON object close"));
                            };
                            push_value(JsonValue::Object(entries), &mut stack, &mut root)?;
                            expect = Expect::AfterValue;
                        }
                        _ => return Err(json_err("expected ',' or '}' in JSON object")),
                    }
                }
            },
        }
    }
}

fn parse_json_string(input: &str, pos: &mut usize) -> Result<String, Error> {
    let bytes = input.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Err(json_err("expected opening quote"));
    }
    *pos += 1;
    let mut out = String::new();
    let mut seg_start = *pos;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            out.push_str(&input[seg_start..*pos]);
            *pos += 1;
            return Ok(out);
        }
        if b < 0x20 {
            return Err(json_err("unescaped control character in JSON string"));
        }
        if b == b'\\' {
            out.push_str(&input[seg_start..*pos]);
            *pos += 1;
            let Some(&esc) = bytes.get(*pos) else {
                return Err(json_err("unterminated escape sequence in JSON string"));
            };
            *pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let unit = parse_hex4(bytes, pos)?;
                    if (0xD800..=0xDBFF).contains(&unit) {
                        if bytes.get(*pos..*pos + 2) != Some(b"\\u") {
                            return Err(json_err("unpaired high surrogate in JSON string"));
                        }
                        *pos += 2;
                        let low = parse_hex4(bytes, pos)?;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err(json_err("invalid low surrogate in JSON string"));
                        }
                        let scalar = 0x10000
                            + (((u32::from(unit) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                        let ch = char::from_u32(scalar)
                            .ok_or_else(|| json_err("invalid surrogate scalar"))?;
                        out.push(ch);
                    } else if (0xDC00..=0xDFFF).contains(&unit) {
                        return Err(json_err("unexpected low surrogate in JSON string"));
                    } else {
                        let ch = char::from_u32(u32::from(unit))
                            .ok_or_else(|| json_err("invalid unicode escape"))?;
                        out.push(ch);
                    }
                }
                _ => return Err(json_err("invalid escape sequence in JSON string")),
            }
            seg_start = *pos;
        } else {
            *pos += 1;
        }
    }
    Err(json_err("unterminated JSON string"))
}

fn parse_hex4(bytes: &[u8], pos: &mut usize) -> Result<u16, Error> {
    let slice = bytes
        .get(*pos..*pos + 4)
        .ok_or_else(|| json_err("truncated \\uXXXX escape"))?;
    let mut val = 0u16;
    for &b in slice {
        let digit = match b {
            b'0'..=b'9' => u16::from(b - b'0'),
            b'a'..=b'f' => u16::from(b - b'a' + 10),
            b'A'..=b'F' => u16::from(b - b'A' + 10),
            _ => return Err(json_err("invalid hex digit in \\uXXXX escape")),
        };
        val = (val << 4) | digit;
    }
    *pos += 4;
    Ok(val)
}

fn parse_json_number(input: &str, pos: &mut usize) -> Result<f64, Error> {
    let bytes = input.as_bytes();
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    match bytes.get(*pos) {
        Some(b'0') => *pos += 1,
        Some(b'1'..=b'9') => {
            *pos += 1;
            while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
                *pos += 1;
            }
        }
        _ => return Err(json_err("invalid JSON number")),
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err(json_err("invalid fractional JSON number"));
        }
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err(json_err("invalid exponent in JSON number"));
        }
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    let num: f64 = input[start..*pos]
        .parse()
        .map_err(|_| json_err("JSON number out of range"))?;
    if !num.is_finite() {
        return Err(json_err("non-finite JSON number"));
    }
    Ok(num)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CancellationToken, NoopCheckpoint as Control};

    const REAL_OHOS_FONTCONFIG: &str = r#"{
        "fontdir": [
            "/system/fonts/",
            "/sys_prod/fonts/"
        ],
        "generic": [
            {
                "alias": "HarmonyOS-Sans",
                "family": [
                    { "weight": 400, "file": "HarmonyOS_Sans.ttf", "lang": "en" },
                    { "weight": 700, "file": "HarmonyOS_Sans_Bold.ttf", "lang": "en" },
                    { "weight": 400, "file": "HarmonyOS_Sans_SC.ttf", "lang": "zh-Hans" }
                ]
            },
            {
                "alias": "serif",
                "family": [
                    { "weight": 400, "file": "HarmonyOS_Serif_SC.ttf", "lang": "zh-Hans" },
                    { "weight": 400, "file": "NotoSerif-Regular.ttf" }
                ]
            },
            {
                "alias": "monospace",
                "family": [
                    "HarmonyOS_Sans_Mono.ttf"
                ]
            }
        ],
        "alias": [
            { "name": "sans-serif", "to": "HarmonyOS-Sans" },
            { "name": "system-ui", "to": "HarmonyOS-Sans" },
            { "name": "Roboto", "to": "sans-serif", "weight": 400 },
            { "name": "CycleA", "to": "CycleB" },
            { "name": "CycleB", "to": "CycleA" }
        ],
        "fallback": [
            {
                "english": [
                    { "zh-Hans": "HarmonyOS_Sans_SC.ttf" },
                    { "zh-Hant": "HarmonyOS_Sans_TC.ttf" },
                    { "ja": "NotoSansCJK-Regular.ttc" },
                    { "ko": "NotoSansCJK-KR.ttf" }
                ]
            },
            {
                "lang": "zh-Hans",
                "file": "HarmonyOS_Serif_SC.ttf",
                "weight": 400,
                "fallbackFor": "serif"
            }
        ]
    }"#;

    #[test]
    fn parses_real_harmonyos_fontconfig_generics_aliases_and_cjk_fallbacks() {
        let cfg =
            HarmonyFontConfig::parse_bytes(REAL_OHOS_FONTCONFIG.as_bytes(), &Control).unwrap();

        assert_eq!(
            cfg.font_dirs,
            vec![
                PathBuf::from("/system/fonts/"),
                PathBuf::from("/sys_prod/fonts/"),
            ]
        );
        let dirs = cfg.effective_font_dirs();
        assert!(dirs.contains(&PathBuf::from("/vendor/fonts")));
        assert!(dirs.contains(&PathBuf::from("/data/service/el1/public/for-all-app/fonts")));

        // Chained alias resolution (Roboto -> sans-serif -> HarmonyOS-Sans)
        let (canonical, weight) = cfg.resolve_alias("Roboto");
        assert_eq!(canonical, "HarmonyOS-Sans");
        assert_eq!(weight, Some(FontWeight::NORMAL));

        // Cycle protection terminates cleanly within MAX_OHOS_ALIAS_DEPTH without hanging.
        let (cycled, _) = cfg.resolve_alias("CycleA");
        assert!(cycled == "CycleA" || cycled == "CycleB");

        // Generic families resolve natively with locale ranking.
        let sans_zh = cfg.resolve_generic(GenericFamily::SansSerif, Some("zh-CN"));
        assert_eq!(sans_zh[0].file, "HarmonyOS_Sans_SC.ttf");

        let sys_en = cfg.resolve_generic(GenericFamily::SystemUi, Some("en-US"));
        assert_eq!(sys_en[0].file, "HarmonyOS_Sans.ttf");

        let serif_zh = cfg.resolve_generic(GenericFamily::Serif, Some("zh-Hans"));
        assert_eq!(serif_zh[0].file, "HarmonyOS_Serif_SC.ttf");

        let mono = cfg.resolve_generic(GenericFamily::Monospace, None);
        assert_eq!(mono[0].file, "HarmonyOS_Sans_Mono.ttf");

        // CJK locale fallback prioritization across zh-Hans, zh-Hant, ja, ko + fallbackFor=serif.
        let fb_sc = cfg.fallback_entries(Some("zh-CN"), Some("sans-serif"));
        assert_eq!(fb_sc[0].file, "HarmonyOS_Sans_SC.ttf");

        let fb_tc = cfg.fallback_entries(Some("zh-TW"), Some("sans-serif"));
        assert_eq!(fb_tc[0].file, "HarmonyOS_Sans_TC.ttf");

        let fb_ja = cfg.fallback_entries(Some("ja-JP"), None);
        assert_eq!(fb_ja[0].file, "NotoSansCJK-Regular.ttc");

        let fb_ko = cfg.fallback_entries(Some("ko-KR"), None);
        assert_eq!(fb_ko[0].file, "NotoSansCJK-KR.ttf");

        let fb_serif_sc = cfg.fallback_entries(Some("zh-Hans"), Some("serif"));
        assert!(
            fb_serif_sc
                .iter()
                .take(2)
                .any(|e| e.file == "HarmonyOS_Serif_SC.ttf")
        );

        let (roboto_faces, roboto_weight) = cfg.resolve_family("Roboto", Some("zh-Hans"));
        assert_eq!(roboto_weight, Some(FontWeight::NORMAL));
        assert_eq!(roboto_faces[0].file, "HarmonyOS_Sans_SC.ttf");
    }

    #[test]
    fn enforces_dos_size_depth_value_caps_unicode_escapes_and_cancellation() {
        // 1. Over-size (> 2 MiB) rejected immediately.
        let huge = vec![b' '; MAX_OHOS_JSON_BYTES + 1];
        assert!(HarmonyFontConfig::parse_bytes(&huge, &Control).is_err());

        // 2. Deep nesting (> MAX_OHOS_JSON_DEPTH) rejected iteratively without stack overflow.
        let mut deep = String::new();
        for _ in 0..=MAX_OHOS_JSON_DEPTH {
            deep.push_str("{\"a\":");
        }
        deep.push('1');
        for _ in 0..=MAX_OHOS_JSON_DEPTH {
            deep.push('}');
        }
        assert!(HarmonyFontConfig::parse_bytes(deep.as_bytes(), &Control).is_err());

        // 3. Unicode escapes including surrogate pairs decode accurately.
        let escaped = r#"{"fontdir":["/fonts/\u4E2D\u6587/\uD83D\uDE00"]}"#;
        let cfg = HarmonyFontConfig::parse_bytes(escaped.as_bytes(), &Control).unwrap();
        assert_eq!(
            cfg.font_dirs,
            vec![PathBuf::from("/fonts/\u{4E2D}\u{6587}/\u{1F600}")]
        );

        // 4. Malformed JSON rejected cleanly.
        for bad in ["", "[]", "{\"a\":}", "{\"a\":\"\\uD800\"}", "{trailing}"] {
            assert!(HarmonyFontConfig::parse_bytes(bad.as_bytes(), &Control).is_err());
        }

        // 5. Cooperative cancellation aborts cleanly.
        let token = CancellationToken::new();
        token.cancel();
        let err =
            HarmonyFontConfig::parse_bytes(REAL_OHOS_FONTCONFIG.as_bytes(), &token).unwrap_err();
        assert!(matches!(err, Error::Aborted(_)));
    }

    #[test]
    fn load_from_paths_merges_overlays_and_skips_missing_or_corrupt_files() {
        let dir = crate::test_font::TempDir::new();
        let base_path = dir.path().join("fontconfig.json");
        let prod_path = dir.path().join("sys_prod_fontconfig.json");
        let corrupt_path = dir.path().join("corrupt.json");
        let missing_path = dir.path().join("does_not_exist.json");

        std::fs::write(&base_path, REAL_OHOS_FONTCONFIG).unwrap();
        std::fs::write(
            &prod_path,
            r#"{"fontdir":["/oem/fonts"],"alias":[{"name":"BrandSans","to":"HarmonyOS-Sans"}]}"#,
        )
        .unwrap();
        std::fs::write(&corrupt_path, b"{not valid json").unwrap();

        let merged = HarmonyFontConfig::load_from_paths(
            &[&missing_path, &base_path, &corrupt_path, &prod_path],
            &Control,
        )
        .unwrap();
        assert!(merged.font_dirs.contains(&PathBuf::from("/oem/fonts")));
        assert_eq!(merged.resolve_alias("BrandSans").0, "HarmonyOS-Sans");
        assert_eq!(merged.resolve_alias("Brand-Sans").0, "HarmonyOS-Sans");
        assert_eq!(
            merged.resolve_family("HarmonyOS Sans", Some("zh-Hans")).0[0].file,
            "HarmonyOS_Sans_SC.ttf"
        );
        assert_eq!(
            merged.resolve_family("HarmonyOSSans", Some("zh-Hans")).0[0].file,
            "HarmonyOS_Sans_SC.ttf"
        );
        assert!(
            locale_specificity_rank("zh-TW", "zh-Hant,zh-Bopo")
                < locale_specificity_rank("zh-TW", "zh-Hans")
        );
    }

    #[test]
    fn resolve_font_path_rejects_traversal_invalid_and_missing_files() {
        let dir = crate::test_font::TempDir::new();
        let fonts_dir = dir.path().join("fonts");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        let existing = fonts_dir.join("HarmonyOS_Sans.ttf");
        std::fs::write(&existing, b"ttf").unwrap();

        let mut cfg = HarmonyFontConfig::default();
        cfg.font_dirs.push(fonts_dir.clone());

        assert_eq!(
            cfg.resolve_font_path("HarmonyOS_Sans.ttf"),
            Some(existing.clone())
        );
        assert_eq!(
            cfg.resolve_font_path(existing.to_str().unwrap()),
            Some(existing)
        );
        assert_eq!(cfg.resolve_font_path(""), None);
        assert_eq!(cfg.resolve_font_path("   "), None);
        assert_eq!(cfg.resolve_font_path("bad\0name.ttf"), None);
        assert_eq!(cfg.resolve_font_path("../HarmonyOS_Sans.ttf"), None);
        assert_eq!(cfg.resolve_font_path("sub/../../escape.ttf"), None);
        assert_eq!(cfg.resolve_font_path("DoesNotExist.ttf"), None);
        assert_eq!(
            cfg.resolve_font_path(dir.path().join("missing.ttf").to_str().unwrap()),
            None
        );
    }

    #[test]
    fn resolve_generic_normalized_cycles_and_script_conflict_fallback_ranking() {
        let json = r#"{
            "generic": [
                {
                    "alias": "HarmonyOS Sans",
                    "family": [
                        { "weight": 400, "file": "HarmonyOS_Sans_Space.ttf" }
                    ]
                }
            ],
            "alias": [
                { "name": "Cyc1", "to": "Cyc2", "weight": 500 },
                { "name": "Cyc2", "to": "Cyc3" },
                { "name": "Cyc3", "to": "Cyc1" },
                { "name": "Norm-A", "to": "NormB" },
                { "name": "NormB", "to": "Norm A" }
            ],
            "fallback": [
                { "lang": "zh-Hans", "file": "ConflictSC.ttf" },
                { "file": "Neutral.ttf" },
                { "lang": "zh-Hant", "file": "WrongFamilyTC.ttf", "fallbackFor": "serif" },
                { "lang": "zh", "file": "GenericZh.ttf" },
                { "lang": "zh-Hant", "file": "ExactTC.ttf" }
            ]
        }"#;
        let cfg = HarmonyFontConfig::parse_bytes(json.as_bytes(), &Control).unwrap();

        // `resolve_generic` matches `"HarmonyOS Sans"` via normalized lookup for `"HarmonyOS-Sans"`.
        let sans = cfg.resolve_generic(GenericFamily::SansSerif, None);
        assert_eq!(sans.len(), 1);
        assert_eq!(sans[0].file, "HarmonyOS_Sans_Space.ttf");

        // 3-cycle breaks immediately at Cyc3 (before revisiting Cyc1) while keeping weight.
        let (target, weight) = cfg.resolve_alias("Cyc1");
        assert_eq!(target, "Cyc3");
        assert_eq!(weight, Some(FontWeight(500)));

        // Normalized-name cycle breaks immediately at NormB (before revisiting Norm A == Norm-A).
        let (norm_target, _) = cfg.resolve_alias("Norm-A");
        assert_eq!(norm_target, "NormB");

        // Script conflict (`zh-Hans` when requesting `zh-TW`) ranks strictly worse (4) than
        // language-neutral fallback (`lang: None`, rank 3), while mismatched `fallbackFor`
        // (`serif` for a `sans-serif` request, rank 0+5=5) ranks strictly worse than all
        // matching-family fallbacks.
        let ordered = cfg.fallback_entries(Some("zh-TW"), Some("sans-serif"));
        let files: Vec<&str> = ordered.iter().map(|e| e.file.as_str()).collect();
        assert_eq!(
            files,
            vec![
                "ExactTC.ttf",
                "GenericZh.ttf",
                "Neutral.ttf",
                "ConflictSC.ttf",
                "WrongFamilyTC.ttf",
            ]
        );
    }
}
