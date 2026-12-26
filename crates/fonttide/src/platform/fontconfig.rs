//! Native Fontconfig matching and borrowed metadata for selected file faces.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString, OsStr, c_int};
use std::io::ErrorKind;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use crate::sfnt::FvarTable;

use crate::budget::{FontLimits, ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::coverage::{PlatformCmap, cluster};
use crate::error::Error;
use crate::face::{
    FamilyNameKind, FontStretch as Stretch, FontStyle as Style, FontWeight as Weight,
    LocalizedFamilyName, ResolvedFace, Variation,
};
use crate::platform::{
    AcceptFallback, AcceptFont, ExplicitFaces, FontCandidate, FontSelection, MAX_FVAR_TABLE_BYTES,
    PlatformFace, PlatformFaceInfo, cache::SingleFlightCache,
};
#[cfg(test)]
use crate::query::FontMatch;
use crate::query::{
    FamilyName, FontQuery, GenericFamily, GlyphFallback, missing_preferred_axes, style_rank,
};
use crate::registry::platform_file::{OpenPlatformFont, Probe};
use unicase::UniCase;

mod config;
mod ffi;
#[cfg(test)]
mod tests;

use config::Watch;
use ffi::{
    Api, CallLock, FC_MATCH_PATTERN, FC_MATCH_SCAN, FC_RESULT_MATCH, FC_RESULT_NO_MATCH,
    FC_SET_APPLICATION, FC_SET_SYSTEM, FC_VALUE_BINDING_WEAK, FcCharSet, FcConfig, FcFontSet,
    FcPattern, FcValue, MemoryFaces,
};

const FC_FAMILY: &CStr = c"family";
const FC_FAMILYLANG: &CStr = c"familylang";
const FC_LANG: &CStr = c"lang";
const FC_WEIGHT: &CStr = c"weight";
const FC_WIDTH: &CStr = c"width";
const FC_SLANT: &CStr = c"slant";
const FC_SPACING: &CStr = c"spacing";
const FC_CHARSET: &CStr = c"charset";
const FC_SYMBOL: &CStr = c"symbol";
const FC_COLOR: &CStr = c"color";
const FC_FILE: &CStr = c"file";
const FC_INDEX: &CStr = c"index";
const FC_POSTSCRIPT_NAME: &CStr = c"postscriptname";
const FC_FONTFORMAT: &CStr = c"fontformat";
const FC_FONT_VARIATIONS: &CStr = c"fontvariations";
const FC_VARIABLE: &CStr = c"variable";

type FamilyEntry = (
    PlatformFaceInfo,
    PlatformFace,
    bool,
    crate::face::FontClassification,
    crate::face::ColorTableFlags,
);

enum FamilyIndexState {
    Indexed {
        map: HashMap<UniCase<String>, Vec<(u8, usize)>>,
        metadata_bytes: usize,
    },
    Overflowed,
}

enum PostScriptIndexState {
    Indexed {
        map: HashMap<String, Vec<(u8, usize)>>,
        metadata_bytes: usize,
    },
    Overflowed,
}

type PatternSlot = (u8, usize);
type BaseFaceMap = HashMap<Box<[u8]>, HashMap<u32, PatternSlot>>;
type OverflowInstanceBases<'a> = HashMap<(Box<[u8]>, u32), Option<PatternRef<'a>>>;
type PreferredFamilies = Arc<[(Box<str>, bool)]>;

enum BaseFaceIndex {
    Indexed(BaseFaceMap),
    Overflowed,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct NamedMissKey {
    families: Box<[Box<str>]>,
    lang_tags: Box<[(Box<str>, bool)]>,
    default_locale: Option<Box<str>>,
    weight: Weight,
    stretch: Stretch,
    style: Style,
}

impl NamedMissKey {
    fn from_query(
        query: &Query<'_>,
        lang_tags: &[(String, bool)],
        default_locale: Option<&str>,
    ) -> Self {
        Self {
            families: query
                .families
                .iter()
                .filter(|name| !name.is_empty())
                .map(|&name| Box::<str>::from(name))
                .collect(),
            lang_tags: lang_tags
                .iter()
                .map(|(tag, weak)| (Box::<str>::from(tag.as_str()), *weak))
                .collect(),
            default_locale: default_locale.map(Box::<str>::from),
            weight: query.weight,
            stretch: query.stretch,
            style: query.style,
        }
    }

    fn byte_size(&self) -> usize {
        size_of::<Self>()
            .saturating_add(self.families.len().saturating_mul(size_of::<Box<str>>()))
            .saturating_add(self.families.iter().map(|s| s.len()).sum::<usize>())
            .saturating_add(
                self.lang_tags
                    .len()
                    .saturating_mul(size_of::<(Box<str>, bool)>()),
            )
            .saturating_add(self.lang_tags.iter().map(|(s, _)| s.len()).sum::<usize>())
            .saturating_add(self.default_locale.as_deref().map_or(0, str::len))
    }
}

/// Bounded FIFO cache of `FcConfigSubstitute` preferred-family lists for named queries whose
/// substituted families have zero installed system matches in this immutable `FcConfig` (inspired
/// by Gecko's `mFcSubstituteCache`). Preserves exact `<alias>` rule semantics for explicit caller
/// faces while avoiding repeated Fontconfig XML rule evaluation on missing EPUB/CSS families.
#[derive(Default)]
struct NamedMissCache {
    entries: HashMap<NamedMissKey, (PreferredFamilies, usize)>,
    order: VecDeque<NamedMissKey>,
    bytes: usize,
}

impl NamedMissCache {
    const MAX_ENTRIES: usize = 512;
    const MAX_BYTES: usize = 128 * 1024;

    fn get(&self, key: &NamedMissKey) -> Option<PreferredFamilies> {
        self.entries
            .get(key)
            .map(|(preferred, _)| Arc::clone(preferred))
    }

    fn insert(&mut self, key: NamedMissKey, preferred: PreferredFamilies) {
        if self.entries.contains_key(&key) {
            return;
        }
        let pref_bytes = size_of::<Arc<[(Box<str>, bool)]>>()
            .saturating_add(
                preferred
                    .len()
                    .saturating_mul(size_of::<(Box<str>, bool)>()),
            )
            .saturating_add(preferred.iter().map(|(s, _)| s.len()).sum::<usize>());
        let entry_bytes = key
            .byte_size()
            .saturating_mul(2)
            .saturating_add(pref_bytes)
            .saturating_add(size_of::<usize>());
        if entry_bytes > Self::MAX_BYTES {
            return;
        }
        while self.entries.len() >= Self::MAX_ENTRIES
            || self.bytes.saturating_add(entry_bytes) > Self::MAX_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, evicted_bytes)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted_bytes);
            }
        }
        self.bytes = self.bytes.saturating_add(entry_bytes);
        self.order.push_back(key.clone());
        self.entries.insert(key, (preferred, entry_bytes));
    }

    fn remove_family(&mut self, family: &str) {
        let mut removed_any = false;
        self.entries.retain(|key, (_, entry_bytes)| {
            if key
                .families
                .iter()
                .any(|item| eq_family(item.as_ref(), family))
            {
                self.bytes = self.bytes.saturating_sub(*entry_bytes);
                removed_any = true;
                false
            } else {
                true
            }
        });
        if removed_any {
            self.order.retain(|key| {
                !key.families
                    .iter()
                    .any(|item| eq_family(item.as_ref(), family))
            });
        }
    }
}

pub(super) struct Catalog {
    api: &'static Api,
    config: NonNull<FcConfig>,
    sysroot: Option<PathBuf>,
    paths: Vec<Watch>,
    cache_dirs: Vec<PathBuf>,
    font_file_watches: Vec<Watch>,
    font_file_stamps: HashMap<PathBuf, crate::source::FileStamp>,
    font_file_watches_truncated: bool,
    needs_reverify: bool,
    cache_watches: std::sync::Mutex<config::CacheWatchState>,
    inventory_digest: [u64; 4],
    inventory_pattern_count: usize,
    inventory_stamps_complete: bool,
    #[cfg(test)]
    watch_limit: usize,
    #[cfg(test)]
    cache_watch_limit: usize,
    #[cfg(test)]
    cache_scan_entry_limit: usize,
    family_index: SingleFlightCache<FamilyIndexState>,
    post_script_index: SingleFlightCache<PostScriptIndexState>,
    base_face_index: Mutex<Option<Arc<BaseFaceIndex>>>,
    named_misses: Mutex<NamedMissCache>,
    #[cfg(test)]
    substitute_calls: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    named_miss_hits: std::sync::atomic::AtomicUsize,
}

// SAFETY: The catalog owns its config. All calls into older ABIs use the compatibility lock.
unsafe impl Send for Catalog {}
// SAFETY: Matches only mutate private patterns. Refresh serializes the rescan timestamp,
// and no native pointer escapes the catalog.
unsafe impl Sync for Catalog {}

#[derive(Clone, Copy)]
pub(super) enum VariationPass {
    ExactOnly,
    NominalOnly,
    #[cfg(test)]
    ExactThenNominal,
}

pub(super) struct Query<'a> {
    pub(super) families: &'a [&'a str],
    pub(super) weight: Weight,
    pub(super) stretch: Stretch,
    pub(super) style: Style,
    pub(super) preferred_axes: &'a [[u8; 4]],
    pub(super) text: Option<&'a str>,
    pub(super) language: Option<&'a str>,
    pub(super) hant_region: Option<&'a str>,
    pub(super) rtl: bool,
    pub(super) variation_pass: VariationPass,
}

enum MatchScope<'a> {
    Named(CallerFaces<'a>),
    SystemUi(CallerFaces<'a>),
    Generic,
    Fallback,
}

#[derive(Clone, Copy)]
struct CallerFaces<'a> {
    explicit: ExplicitFaces<'a>,
    font: Option<&'a FontQuery>,
}

#[derive(Clone, Copy)]
enum CoveragePass {
    Nominal,
    ExactVariation,
    NominalOrVariation,
}

enum Coverage {
    Nominal,
    Variation {
        required: Option<Vec<(char, char)>>,
        unmapped_marks: Vec<char>,
    },
    LegacyArabic([bool; 2]),
}

impl Coverage {
    fn supported_by(&self, face: &ResolvedFace, rtl: bool) -> bool {
        if matches!(self, Self::Nominal) {
            return true;
        }
        let Some(face) = face.parser_face() else {
            return false;
        };
        let table = |tag| face.table(tag);
        if let Self::LegacyArabic(pages) = self {
            return table(b"OS/2")
                .and_then(PlatformCmap::legacy_arabic_page)
                .is_some_and(|page| pages[page]);
        }
        let Self::Variation {
            required,
            unmapped_marks,
        } = self
        else {
            return true;
        };
        table(b"cmap")
            .and_then(|cmap| {
                PlatformCmap::parse_with_os2(cmap, table(b"OS/2"), face.number_of_glyphs())
            })
            .is_some_and(|cmap| {
                unmapped_marks
                    .iter()
                    .all(|&mark| !cmap.maps_directional(mark, rtl))
                    && required
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .copied()
                        .all(cmap.maps_variation(rtl, false))
            })
    }
}

impl Query<'_> {
    fn stage(&self) -> Stage {
        if self.text.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        }
    }

    fn explicit_rank(
        &self,
        metadata: &crate::face::FaceMetadata,
    ) -> (bool, usize, bool, u32, u8, u8, u32) {
        let (other_direction, width_diff, style_order, weight_group, weight_diff) = style_rank(
            f32::from(self.weight.0),
            self.stretch.percentage(),
            self.style,
            f32::from(metadata.weight.0),
            metadata.stretch.percentage(),
            metadata.style,
        );
        if self.preferred_axes.is_empty() {
            (
                false,
                0,
                other_direction,
                width_diff,
                style_order as u8,
                weight_group,
                weight_diff,
            )
        } else {
            let missing = missing_preferred_axes(self.preferred_axes, &metadata.variation_axes);
            (
                style_order > 0,
                missing,
                other_direction,
                width_diff,
                style_order as u8,
                weight_group,
                weight_diff,
            )
        }
    }

    fn explicit_family_faces_cached<'a>(
        &self,
        callers: CallerFaces<'a>,
        name: &str,
        canonical_cache: &mut HashMap<&'a str, Vec<&'a ResolvedFace>>,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<&'a ResolvedFace>, Error> {
        control.check(stage)?;
        let explicit = callers.explicit.faces;
        if let (Some(policy), Some(font)) = (callers.explicit.policy, callers.font) {
            let direct = policy
                .explicit_face(&FamilyName::from(name), font)
                .and_then(|index| explicit.get(index));
            if let Some(face) = direct {
                return Ok(vec![face]);
            }
            let mut matched_family = None;
            for (idx, face) in explicit.iter().enumerate() {
                if idx.is_multiple_of(64) {
                    control.check(stage)?;
                }
                if let Some(family) = face
                    .metadata()
                    .families
                    .iter()
                    .map(|family| family.name.as_str())
                    .find(|family| eq_family(family, name))
                {
                    matched_family = Some(family);
                    break;
                }
            }
            let Some(family) = matched_family else {
                return Ok(Vec::new());
            };
            return Ok(policy
                .explicit_face(&FamilyName::from(family), font)
                .and_then(|index| explicit.get(index))
                .into_iter()
                .collect());
        }
        let mut exact_match = None;
        let mut unicase_match = None;
        let mut loose_match = None;
        'find_canonical: for (idx, face) in explicit.iter().enumerate() {
            if idx.is_multiple_of(64) {
                control.check(stage)?;
            }
            for family in &face.metadata().families {
                let candidate = family.name.as_str();
                if candidate == name {
                    exact_match = Some(candidate);
                    break 'find_canonical;
                }
                if unicase_match.is_none() && unicase::eq(candidate, name) {
                    unicase_match = Some(candidate);
                } else if loose_match.is_none() && eq_family(candidate, name) {
                    loose_match = Some(candidate);
                }
            }
        }
        let Some(canonical) = exact_match.or(unicase_match).or(loose_match) else {
            return Ok(Vec::new());
        };
        if let Some(cached) = canonical_cache.get(canonical) {
            return Ok(cached.clone());
        }
        let mut ranked = Vec::new();
        for (idx, face) in explicit.iter().enumerate() {
            if idx.is_multiple_of(64) {
                control.check(stage)?;
            }
            if face
                .metadata()
                .families
                .iter()
                .any(|family| unicase::eq(family.name.as_str(), canonical))
            {
                ranked.push((self.explicit_rank(face.metadata()), idx, face));
            }
        }
        control.check(stage)?;
        let ordered: Vec<&'a ResolvedFace> = if self.text.is_some() {
            // Cluster fallback tries every matching member in CSS order before moving on to the
            // next family, matching the static catalog path.
            ranked.sort_by_key(|&(rank, idx, _)| (rank, idx));
            ranked.into_iter().map(|(_, _, face)| face).collect()
        } else {
            ranked
                .into_iter()
                .min_by_key(|&(rank, idx, _)| (rank, idx))
                .map(|(_, _, face)| face)
                .into_iter()
                .collect()
        };
        canonical_cache.insert(canonical, ordered.clone());
        Ok(ordered)
    }

    fn explicit_ranked_faces<'a, 'b>(
        &self,
        callers: CallerFaces<'a>,
        ranked_names: impl IntoIterator<Item = (&'b str, usize)>,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<(usize, &'a ResolvedFace)>, Error> {
        if callers.explicit.faces.is_empty() {
            return Ok(Vec::new());
        }
        // Keep only the lowest `(rank, first_idx)` per distinct requested family name so repeated
        // families in a large query never repeat family scans or duplicate member lists.
        let mut best_by_name: HashMap<&'b str, (usize, usize)> = HashMap::new();
        for (idx, (name, rank)) in ranked_names.into_iter().enumerate() {
            if idx.is_multiple_of(64) {
                control.check(stage)?;
            }
            best_by_name
                .entry(name)
                .and_modify(|existing| {
                    if (rank, idx) < *existing {
                        *existing = (rank, idx);
                    }
                })
                .or_insert((rank, idx));
        }
        let mut unique_requests: Vec<(&'b str, usize, usize)> = best_by_name
            .into_iter()
            .map(|(name, (rank, first_idx))| (name, rank, first_idx))
            .collect();
        unique_requests.sort_unstable_by_key(|&(_, rank, first_idx)| (rank, first_idx));
        let mut canonical_cache: HashMap<&'a str, Vec<&'a ResolvedFace>> = HashMap::new();
        let mut seen_faces: HashSet<*const ResolvedFace> = HashSet::new();
        let mut faces = Vec::new();
        for (req_idx, (name, rank, _)) in unique_requests.into_iter().enumerate() {
            if req_idx.is_multiple_of(64) {
                control.check(stage)?;
            }
            for face in self.explicit_family_faces_cached(
                callers,
                name,
                &mut canonical_cache,
                control,
                stage,
            )? {
                if seen_faces.insert(face as *const ResolvedFace) {
                    faces.push((rank, face));
                }
            }
        }
        Ok(faces)
    }

    fn explicit_faces<'a>(
        &self,
        callers: CallerFaces<'a>,
        preferred: &[(&str, bool)],
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<(usize, &'a ResolvedFace)>, Error> {
        if callers.explicit.faces.is_empty() {
            return Ok(Vec::new());
        }
        let mut ranks = vec![preferred.len(); self.families.len()];
        let mut next_strong = preferred.len();
        for (idx, name) in self.families.iter().enumerate().rev() {
            if idx.is_multiple_of(64) {
                control.check(stage)?;
            }
            if let Some(rank) = preferred
                .iter()
                .position(|(family, strong)| *strong && eq_family(family, name))
            {
                next_strong = rank;
            }
            ranks[idx] = next_strong;
        }
        self.explicit_ranked_faces(
            callers,
            self.families.iter().copied().zip(ranks),
            control,
            stage,
        )
    }
}

impl Catalog {
    /// Releases rebuildable in-memory Fontconfig lookup caches without reloading `FcConfig`
    /// or invoking `FcInitLoadConfigAndFonts()`.
    pub(super) fn trim_caches(&self, aggressive: bool) {
        let evicted_misses = std::mem::take(
            &mut *self
                .named_misses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        drop(evicted_misses);
        if aggressive {
            self.family_index.clear();
            self.post_script_index.clear();
            let evicted_base = self
                .base_face_index
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            drop(evicted_base);
        }
    }

    pub(super) fn refresh_family(&self, family: &str) {
        self.named_misses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_family(family);
    }

    pub(super) fn default_family(&self, control: &dyn Checkpoint) -> Result<Option<String>, Error> {
        let query = Query {
            families: &["sans-serif"],
            weight: Weight::NORMAL,
            stretch: Stretch::Normal,
            style: Style::Normal,
            preferred_axes: &[],
            text: None,
            language: None,
            hant_region: None,
            rtl: false,
            variation_pass: VariationPass::NominalOnly,
        };
        control.check(Stage::Query)?;
        let matched = {
            let mut lock = self.api.lock();
            let pattern = self.pattern(&query, false)?;
            let mut status = FC_RESULT_NO_MATCH;
            // SAFETY: The config, substituted request and result storage are live.
            let raw = unsafe {
                (self.api.FcFontMatch)(self.config.as_ptr(), pattern.as_ptr(), &mut status)
            };
            let matched = Pattern::from_raw(self.api, raw);
            lock.outside(|| control.check(Stage::Query))?;
            match (status, matched.as_ref()) {
                (FC_RESULT_MATCH, Some(face)) => self.file_face(
                    face.as_ref(),
                    &mut None,
                    &mut lock,
                    Some(control),
                    Stage::Query,
                )?,
                (FC_RESULT_NO_MATCH, None) => return Ok(None),
                _ => return Err(failed("identifying the default family")),
            }
        };
        if let Some((path, face)) = matched
            && !source_disappeared(&path)
        {
            return Ok(Some(face.family));
        }
        let preflight = std::cell::Cell::new(0);
        self.search(
            query,
            &FontLimits::default(),
            &preflight,
            control,
            MatchScope::Generic,
            |candidate, _| {
                if let FontCandidate::File {
                    path,
                    expected: face,
                    ..
                } = candidate
                    && !source_disappeared(&path)
                {
                    return Ok(Some(face.family.clone()));
                }
                Ok(None)
            },
        )
    }

    pub(super) fn select_post_script_name<T>(
        &self,
        post_script_name: &str,
        limits: &FontLimits,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_, T>,
    ) -> Result<Option<T>, Error> {
        control.check(Stage::Query)?;
        if post_script_name.is_empty() || post_script_name.contains('\0') {
            return Ok(None);
        }
        // Build or reuse the bounded PostScript index outside the Fontconfig compatibility lock.
        let ps_index = self.ensure_post_script_index(limits, control, Stage::Query)?;
        let mut lock = self.api.lock();
        let mut overflow_bases = None;
        let mut first_missing = None;
        let mut candidates_to_try = Vec::new();
        if let Some(index) = ps_index.as_deref()
            && let PostScriptIndexState::Indexed { map, .. } = index
        {
            let Some(slots) = map.get(post_script_name) else {
                return Ok(None);
            };
            for &slot in slots {
                lock.outside(|| control.check(Stage::Query))?;
                if let Some(face) = self.pattern_at(slot) {
                    candidates_to_try.push(face);
                }
            }
        } else {
            for face in self.scan_patterns() {
                lock.outside(|| control.check(Stage::Query))?;
                if face
                    .post_script_names()
                    .any(|name| name == post_script_name)
                {
                    candidates_to_try.push(face);
                }
            }
        }
        for face in candidates_to_try {
            lock.outside(|| control.check(Stage::Query))?;
            let Some((path, mut physical)) = self.file_face(
                face,
                &mut overflow_bases,
                &mut lock,
                Some(control),
                Stage::Query,
            )?
            else {
                continue;
            };
            // Fontconfig can synthesize instance-specific `FC_POSTSCRIPT_NAME` values on named
            // variable instances or attach scan-rule aliases at any position (prepend, assign,
            // append). Mark the candidate for physical OpenType ID 6 filtering inside admission
            // while carrying the file's discovery-time stamp so genuine on-disk file replacements
            // still surface `SourceChanged` and stable synthetic aliases fall through cleanly.
            physical.post_script_name = Some(post_script_name.to_owned());
            physical.post_script_alias_filter = true;
            physical.expected_file_stamp = self.recorded_file_stamp(&path);
            let candidate = physical.into_file(path);
            let matched = lock.outside(|| {
                accept(candidate).or_else(|error| defer_missing_source(error, &mut first_missing))
            })?;
            if let Some(selected) = matched {
                return Ok(Some(selected));
            }
        }
        if let Some(error) = first_missing {
            return Err(error);
        }
        Ok(None)
    }

    pub(super) fn family_face_infos(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, Error> {
        Ok(self
            .family_entries(family, limits, preflight_bytes, control, false)?
            .into_iter()
            .map(|(info, _, _, _, _)| info)
            .collect())
    }

    pub(super) fn locate_family_candidates(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FontCandidate>, Error> {
        Ok(self
            .family_entries(family, limits, preflight_bytes, control, true)?
            .into_iter()
            .map(
                |(info, mut physical, monospaced, classification, color_tables)| {
                    physical.location_metadata = Some(Arc::new(crate::FaceMetadata {
                        families: info.families,
                        post_script_name: info.post_script_name,
                        weight: info.weight,
                        style: info.style,
                        stretch: info.stretch,
                        monospaced,
                        classification,
                        color_tables,
                        variation_axes: info.variation_axes,
                    }));
                    physical.into_file(info.path.unwrap())
                },
            )
            .collect())
    }

    fn family_entries(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
        lazy: bool,
    ) -> Result<Vec<FamilyEntry>, Error> {
        control.check(Stage::Query)?;
        if family.is_empty() {
            return Ok(Vec::new());
        }
        let family_index = self.ensure_family_index(limits, control, Stage::Query)?;
        let mut lock = self.api.lock();
        let mut overflow_bases = None;
        let mut variable_faces = std::collections::HashSet::new();
        let mut color_faces = std::collections::HashSet::new();
        let mut entries = Vec::new();
        let mut matched_patterns = Vec::new();
        if let Some(index) = family_index.as_deref()
            && let FamilyIndexState::Indexed { map, .. } = index
        {
            if let Some(slots) = map.get(&fc_family_key(family)) {
                for &slot in slots {
                    lock.outside(|| control.check(Stage::Query))?;
                    if let Some(face) = self.pattern_at(slot) {
                        matched_patterns.push(face);
                    }
                }
            }
        } else {
            for face in self.scan_patterns() {
                lock.outside(|| control.check(Stage::Query))?;
                if face.families().any(|name| eq_family(name, family)) {
                    matched_patterns.push(face);
                }
            }
        }
        for face in matched_patterns {
            lock.outside(|| control.check(Stage::Query))?;
            let Some((path, physical)) = self.file_face(
                face,
                &mut overflow_bases,
                &mut lock,
                Some(control),
                Stage::Query,
            )?
            else {
                continue;
            };
            if face.get_bool(FC_VARIABLE).unwrap_or(false) {
                variable_faces.insert((path.clone(), physical.index));
            }
            if face.get_bool(FC_COLOR).unwrap_or(false) {
                color_faces.insert((path.clone(), physical.index));
            }
            let weight = face
                .get_integer(FC_WEIGHT)
                .map(fontconfig_weight_to_css)
                .unwrap_or(Weight::NORMAL);
            let stretch = face
                .get_integer(FC_WIDTH)
                .map(fontconfig_width_to_stretch)
                .unwrap_or(Stretch::Normal);
            let style = match face.get_integer(FC_SLANT).unwrap_or(0) {
                100 => Style::Italic,
                110 => Style::Oblique,
                _ => Style::Normal,
            };
            // Fontconfig FC_MONO = 100, FC_CHARCELL = 110.
            let monospaced = face
                .get_integer(FC_SPACING)
                .is_some_and(|spacing| spacing >= 100);
            let classification = if face.is_symbol() {
                crate::face::FontClassification::Symbolic
            } else if monospaced {
                crate::face::FontClassification::Monospace
            } else {
                crate::face::FontClassification::Unclassified
            };
            let localized_families = face.localized_families();
            let mut physical = physical;
            if lazy {
                physical.variations = face.variations();
            }
            entries.push((
                path,
                physical,
                localized_families,
                weight,
                stretch,
                style,
                monospaced,
                classification,
            ));
        }
        let mut seen = std::collections::HashSet::new();
        let mut probed_tables: HashMap<
            (PathBuf, u32),
            (
                Vec<crate::face::VariationAxis>,
                crate::face::ColorTableFlags,
            ),
        > = HashMap::new();
        let mut infos = Vec::new();
        let mut metadata_used = 0usize;
        for (
            path,
            mut physical,
            mut families,
            weight,
            stretch,
            style,
            monospaced,
            classification,
        ) in entries
        {
            lock.outside(|| control.check(Stage::Query))?;
            if !seen.insert((path.clone(), physical.index, physical.named_instance)) {
                continue;
            }
            let key = (path.clone(), physical.index);
            let is_variable = variable_faces.contains(&key);
            let is_color = lazy && color_faces.contains(&key);
            let (variation_axes, color_tables) = if is_variable || is_color {
                if let Some(cached) = probed_tables.get(&key) {
                    cached.clone()
                } else {
                    let probed = lock.outside(|| {
                        probe_face_table_metadata(
                            &path,
                            physical.index,
                            is_variable,
                            limits,
                            preflight_bytes,
                            control,
                        )
                    })?;
                    probed_tables.insert(key, probed.clone());
                    probed
                }
            } else {
                (Vec::new(), crate::face::ColorTableFlags::NONE)
            };
            if families.is_empty() {
                families.push(LocalizedFamilyName {
                    name: physical.family.clone(),
                    language: None,
                    kind: FamilyNameKind::Legacy,
                });
            }
            let info = PlatformFaceInfo {
                family: physical.family.clone(),
                families,
                post_script_name: physical.post_script_name.clone(),
                path: Some(path),
                face_index: Some(physical.index),
                weight,
                stretch,
                style,
                variation_axes,
            };
            metadata_used = metadata_used.saturating_add(info.owned_metadata_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                metadata_used,
                limits.max_metadata_bytes,
            )?;
            if lazy {
                physical.expected_file_stamp =
                    self.recorded_file_stamp(info.path.as_deref().unwrap());
            }
            infos.push((info, physical, monospaced, classification, color_tables));
        }
        Ok(infos)
    }

    #[cfg(test)]
    pub(super) fn select(
        &self,
        font: &FontQuery,
        explicit: ExplicitFaces<'_>,
        fallback: Option<GlyphFallback<'_>>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        let preflight = std::cell::Cell::new(0);
        self.select_with_limits(
            font,
            explicit,
            fallback,
            None,
            &FontLimits::default(),
            &preflight,
            control,
            accept,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn select_with_limits<T>(
        &self,
        font: &FontQuery,
        explicit: ExplicitFaces<'_>,
        fallback: Option<GlyphFallback<'_>>,
        hant_region: Option<&str>,
        limits: &FontLimits,
        preflight_bytes: &std::cell::Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFont<'_, T>,
    ) -> Result<Option<T>, Error> {
        let language = fallback
            .and_then(|request| request.language)
            .or(font.language.as_deref());
        let stage = if fallback.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        };
        let mut first_missing = None;
        let mut accept = |selection, implicit| {
            accept(selection, implicit)
                .or_else(|error| defer_missing_source(error, &mut first_missing))
        };
        let query =
            |names: &[&str], family_fallback_used, scope, accept: &mut AcceptFont<'_, T>| {
                self.search(
                    Query {
                        families: names,
                        weight: font.weight,
                        stretch: font.stretch,
                        style: font.style,
                        preferred_axes: &font.preferred_axes,
                        text: fallback.map(|request| request.text),
                        language,
                        hant_region,
                        rtl: fallback.is_some_and(|request| request.rtl),
                        variation_pass: if fallback
                            .is_some_and(|request| request.require_exact_variation)
                        {
                            VariationPass::ExactOnly
                        } else {
                            VariationPass::NominalOnly
                        },
                    },
                    limits,
                    preflight_bytes,
                    control,
                    scope,
                    |candidate, exact_name| {
                        accept(
                            FontSelection {
                                candidate,
                                family_fallback_used,
                            },
                            !exact_name,
                        )
                    },
                )
            };
        let family_fallback = font
            .family_fallback
            .filter(|_| fallback.is_none())
            .map(FamilyName::Generic);
        let callers = CallerFaces {
            explicit,
            font: Some(font),
        };
        let mut named = Vec::new();
        for (family, family_fallback_used) in font
            .families
            .iter()
            .map(|family| (family, false))
            .chain(family_fallback.as_ref().map(|family| (family, true)))
        {
            control.check(stage)?;
            let (generic, system_ui_alias) = match family {
                FamilyName::Named(name) => {
                    if !name.is_empty() {
                        named.push(name.as_str());
                    }
                    continue;
                }
                FamilyName::SystemUiAlias(alias) => (GenericFamily::SystemUi, Some(alias.as_str())),
                FamilyName::Generic(generic) => (*generic, None),
            };
            if !named.is_empty() {
                if let Some(selected) =
                    query(&named, false, MatchScope::Named(callers), &mut accept)?
                {
                    return Ok(Some(selected));
                }
                named.clear();
            }
            let generic = if generic == GenericFamily::SystemUi {
                let alias = system_ui_alias.unwrap_or("system-ui");
                let names = [alias, "system-ui"];
                let count = if alias.eq_ignore_ascii_case("system-ui") {
                    1
                } else {
                    2
                };
                if let Some(selected) = query(
                    &names[..count],
                    family_fallback_used,
                    MatchScope::SystemUi(callers),
                    &mut accept,
                )? {
                    return Ok(Some(selected));
                }
                GenericFamily::SansSerif
            } else {
                generic
            };
            if fallback.is_some() {
                for face in
                    explicit.candidates(&FamilyName::Generic(generic), font, control, stage)?
                {
                    if let Some(selected) = accept(
                        FontSelection {
                            candidate: FontCandidate::Loaded(face),
                            family_fallback_used,
                        },
                        true,
                    )? {
                        return Ok(Some(selected));
                    }
                }
            } else if let Some(face) =
                explicit.best(&FamilyName::Generic(generic), font, control, stage)?
                && let Some(selected) = accept(
                    FontSelection {
                        candidate: FontCandidate::Loaded(face),
                        family_fallback_used,
                    },
                    true,
                )?
            {
                return Ok(Some(selected));
            }
            let name = match generic {
                GenericFamily::Serif => "serif",
                GenericFamily::SansSerif | GenericFamily::SystemUi => "sans-serif",
                GenericFamily::Monospace => "monospace",
                GenericFamily::Cursive => "cursive",
                GenericFamily::Fantasy => "fantasy",
            };
            if let Some(selected) = query(
                &[name],
                family_fallback_used,
                MatchScope::Generic,
                &mut accept,
            )? {
                return Ok(Some(selected));
            }
        }
        if !named.is_empty()
            && let Some(selected) = query(&named, false, MatchScope::Named(callers), &mut accept)?
        {
            return Ok(Some(selected));
        }
        // Glyph fallback continues with explicit sources and the general platform cascade.
        if fallback.is_none()
            && let Some(error) = first_missing
        {
            return Err(error);
        }
        Ok(None)
    }

    #[cfg(test)]
    pub(super) fn candidates<T>(
        &self,
        query: Query<'_>,
        control: &dyn Checkpoint,
        named_sources: Option<&[ResolvedFace]>,
        accept: impl FnMut(FontCandidate, bool) -> Result<Option<T>, Error>,
    ) -> Result<Option<T>, Error> {
        let preflight = std::cell::Cell::new(0);
        self.candidates_with_limits(
            query,
            &FontLimits::default(),
            &preflight,
            control,
            named_sources,
            accept,
        )
    }

    pub(super) fn candidates_with_limits<T>(
        &self,
        query: Query<'_>,
        limits: &FontLimits,
        preflight_bytes: &std::cell::Cell<usize>,
        control: &dyn Checkpoint,
        named_sources: Option<&[ResolvedFace]>,
        accept: impl FnMut(FontCandidate, bool) -> Result<Option<T>, Error>,
    ) -> Result<Option<T>, Error> {
        let scope = match named_sources {
            Some(explicit) => MatchScope::Named(CallerFaces {
                explicit: ExplicitFaces::new(explicit, None),
                font: None,
            }),
            None if query.text.is_some() => MatchScope::Fallback,
            None => MatchScope::Generic,
        };
        self.search(query, limits, preflight_bytes, control, scope, accept)
    }

    fn search<T>(
        &self,
        query: Query<'_>,
        limits: &FontLimits,
        preflight_bytes: &std::cell::Cell<usize>,
        control: &dyn Checkpoint,
        scope: MatchScope<'_>,
        mut accept: impl FnMut(FontCandidate, bool) -> Result<Option<T>, Error>,
    ) -> Result<Option<T>, Error> {
        let stage = query.stage();
        control.check(stage)?;
        let lang_tags = resolve_query_lang_tags(&query);
        let named_miss_key = if let MatchScope::Named(explicit) = scope
            && query.text.is_none()
        {
            // When no explicit `FC_LANG` tags were attached, `FcDefaultSubstitute` consults the
            // process locale environment (`FcGetDefaultLangs`), so include it in the cache key.
            let default_locale = lang_tags.is_empty().then(default_fc_locale_env).flatten();
            let key = NamedMissKey::from_query(&query, &lang_tags, default_locale.as_deref());
            // Bind outside `if let` so the `MutexGuard` drops strictly before invoking any host
            // callback (`Checkpoint`, `HostSelectionPolicy`, or `accept`).
            let cached_preferred = self
                .named_misses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&key);
            if let Some(cached_preferred) = cached_preferred {
                #[cfg(test)]
                self.named_miss_hits
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if explicit.explicit.faces.is_empty() {
                    control.check(stage)?;
                    return Ok(None);
                }
                let borrowed: Vec<(&str, bool)> = cached_preferred
                    .iter()
                    .map(|(name, strong)| (name.as_ref(), *strong))
                    .collect();
                let mut callers = query.explicit_faces(explicit, &borrowed, control, stage)?;
                callers.sort_by_key(|(rank, _)| *rank);
                control.check(stage)?;
                for (_, face) in callers {
                    control.check(stage)?;
                    if let Some(id) = accept(FontCandidate::Loaded(face.clone()), true)? {
                        return Ok(Some(id));
                    }
                }
                return Ok(None);
            }
            Some(key)
        } else {
            None
        };
        // Build or reuse the bounded family index outside the Fontconfig compatibility lock so
        // waiting threads never hold `LEGACY_ABI` while waiting on `SingleFlightCache`.
        let family_index = if matches!(scope, MatchScope::Named(_) | MatchScope::SystemUi(_)) {
            self.ensure_family_index(limits, control, stage)?
        } else {
            None
        };
        let mut lock = self.api.lock();
        let pattern =
            self.pattern_with_lang_tags(&query, matches!(scope, MatchScope::Fallback), &lang_tags)?;
        let preferred = matches!(scope, MatchScope::Named(_) | MatchScope::SystemUi(_))
            .then(|| pattern.preferred_families());
        let names = preferred.as_deref().unwrap_or_default();
        let mut callers = lock.outside(|| match scope {
            MatchScope::Named(explicit) => query.explicit_faces(explicit, names, control, stage),
            MatchScope::SystemUi(explicit) => query.explicit_ranked_faces(
                explicit,
                names
                    .iter()
                    .enumerate()
                    .map(|(rank, &(name, strong))| (name, family_rank(names, rank, strong))),
                control,
                stage,
            ),
            _ => Ok(Vec::new()),
        })?;
        callers.sort_by_key(|(rank, _)| *rank);
        let weak_callers = if matches!(scope, MatchScope::SystemUi(_)) {
            let first_weak = callers.partition_point(|(rank, _)| *rank < names.len());
            callers.split_off(first_weak)
        } else {
            Vec::new()
        };
        let mut callers = callers.into_iter().peekable();
        let caller_exact = matches!(scope, MatchScope::Named(_));
        // A caller at the first strong position precedes every possible system match.
        while let Some((_, caller)) = callers.next_if(|(rank, _)| *rank == 0) {
            if let Some(result) =
                lock.outside(|| accept(FontCandidate::Loaded(caller.clone()), caller_exact))?
            {
                return Ok(Some(result));
            }
        }

        // Rank weak caller aliases against the same language, coverage and family
        // scores as installed fonts without changing the shared Fontconfig config.
        let weak_patterns = self.weak_caller_patterns(&weak_callers, &mut lock, control, stage)?;
        let mut weak_ptrs: Vec<_> = weak_patterns.iter().map(|(p, _)| p.as_ptr()).collect();
        let (single, sorted) = if !weak_ptrs.is_empty() {
            (None, Some(self.sort(&pattern, query.text, &mut weak_ptrs)?))
        } else if let Some(names) = preferred.as_deref() {
            let (first, multiple) = self.prefilter_preferred_patterns(
                names,
                family_index.as_deref(),
                &mut lock,
                control,
                stage,
            )?;
            if first.is_none()
                && !multiple
                && let Some(miss_key) = named_miss_key
            {
                let owned: Arc<[(Box<str>, bool)]> = names
                    .iter()
                    .map(|&(name, strong)| (Box::<str>::from(name), strong))
                    .collect();
                self.named_misses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(miss_key, owned);
            }
            if multiple {
                (None, Some(self.sort(&pattern, query.text, &mut weak_ptrs)?))
            } else {
                (first, None)
            }
        } else {
            let mut patterns = self.scan_patterns();
            match (patterns.next(), patterns.next()) {
                (first, None) => (first, None),
                _ => (None, Some(self.sort(&pattern, query.text, &mut weak_ptrs)?)),
            }
        };
        let has_variation = query.text.is_some_and(cluster::has_variation_sequence);
        // Keep the named cascade in family order. In a broad cascade driven by `FontRegistry`,
        // outer passes select `ExactOnly` then `NominalOnly` without duplicate scans; direct
        // callers using `ExactThenNominal` run both passes in order.
        let passes: &[_] = match (has_variation, query.variation_pass, preferred.is_some()) {
            (true, VariationPass::ExactOnly, _) => &[CoveragePass::ExactVariation],
            #[cfg(test)]
            (true, VariationPass::ExactThenNominal, false) => {
                &[CoveragePass::ExactVariation, CoveragePass::Nominal]
            }
            (true, VariationPass::NominalOnly, false) => &[CoveragePass::Nominal],
            (true, VariationPass::NominalOnly, true) => &[CoveragePass::NominalOrVariation],
            #[cfg(test)]
            (true, VariationPass::ExactThenNominal, true) => &[CoveragePass::NominalOrVariation],
            (false, _, _) => &[CoveragePass::Nominal],
        };
        let mut overflow_bases = None;
        let mut probed_axes: HashMap<(PathBuf, u32), Vec<crate::face::VariationAxis>> =
            HashMap::new();
        for &pass in passes {
            let mut deferred_group: Option<(Option<usize>, c_int)> = None;
            let mut deferred_without_axes: Vec<(usize, FontCandidate, bool)> = Vec::new();
            for face in single
                .into_iter()
                .chain(sorted.iter().flat_map(FontSet::iter))
            {
                lock.outside(|| control.check(stage))?;
                let face_family_rank = if let Some(names) = &preferred {
                    let Some(rank) = face.family_rank(names) else {
                        continue;
                    };
                    Some(rank)
                } else {
                    None
                };
                let face_slant = face.get_integer(FC_SLANT).unwrap_or(0);
                let current_group = (face_family_rank, face_slant);
                if deferred_group.is_some_and(|group| group != current_group)
                    && !deferred_without_axes.is_empty()
                {
                    deferred_without_axes.sort_by_key(|(missing, ..)| *missing);
                    for (_, candidate, exact_name) in deferred_without_axes.drain(..) {
                        lock.outside(|| control.check(stage))?;
                        if let Some(id) = lock.outside(|| accept(candidate, exact_name))? {
                            return Ok(Some(id));
                        }
                    }
                    deferred_group = None;
                }
                // Insert caller faces at their family positions while preserving the
                // native order of system alternatives.
                if let Some(rank) = face_family_rank {
                    while let Some((_, caller)) = callers.next_if(|(position, _)| *position <= rank)
                    {
                        if !deferred_without_axes.is_empty() {
                            deferred_without_axes.sort_by_key(|(missing, ..)| *missing);
                            for (_, candidate, exact_name) in deferred_without_axes.drain(..) {
                                lock.outside(|| control.check(stage))?;
                                if let Some(id) = lock.outside(|| accept(candidate, exact_name))? {
                                    return Ok(Some(id));
                                }
                            }
                            deferred_group = None;
                        }
                        if let Some(id) = lock.outside(|| {
                            accept(FontCandidate::Loaded(caller.clone()), caller_exact)
                        })? {
                            return Ok(Some(id));
                        }
                    }
                }
                let Some(coverage) = face.coverage(query.text, query.rtl, pass) else {
                    continue;
                };
                if let Some((_, caller)) = weak_patterns
                    .iter()
                    .find(|(p, _)| p.as_ptr() == face.raw.as_ptr())
                {
                    if coverage.supported_by(caller, query.rtl)
                        && let Some(id) = lock
                            .outside(|| accept(FontCandidate::Loaded((*caller).clone()), false))?
                    {
                        return Ok(Some(id));
                    }
                    continue;
                }
                let Some((path, mut physical)) =
                    self.file_face(face, &mut overflow_bases, &mut lock, Some(control), stage)?
                else {
                    continue;
                };
                // SAFETY: The substituted query and borrowed scan pattern are live. This
                // prepares a new pattern, applying render rules and resolving variable ranges.
                let raw = unsafe {
                    (self.api.FcFontRenderPrepare)(
                        self.config.as_ptr(),
                        pattern.as_ptr(),
                        face.raw.as_ptr(),
                    )
                };
                let prepared = Pattern::from_raw(self.api, raw)
                    .ok_or_else(|| failed("preparing a candidate"))?;
                physical.variations = prepared.as_ref().variations();
                match coverage {
                    Coverage::Nominal => {}
                    Coverage::Variation {
                        required,
                        unmapped_marks,
                    } => {
                        physical.required_uvs = required;
                        physical.unmapped_uvs_marks = unmapped_marks;
                    }
                    Coverage::LegacyArabic(pages) => physical.allowed_symbol_pages = Some(pages),
                }
                drop(prepared);
                let exact_name = matches!(scope, MatchScope::Named(_))
                    && query
                        .families
                        .iter()
                        .any(|wanted| face.families().any(|name| eq_family(name, wanted)));
                if !query.preferred_axes.is_empty() && exact_name {
                    let is_variable = face.get_bool(FC_VARIABLE).unwrap_or(false);
                    let missing = if is_variable {
                        let key = (path.clone(), physical.index);
                        let tags = if let Some(cached) = probed_axes.get(&key) {
                            cached.clone()
                        } else {
                            let tags = lock.outside(|| {
                                let mut bytes = preflight_bytes.get();
                                let res = probe_face_table_metadata(
                                    &path,
                                    physical.index,
                                    true,
                                    limits,
                                    &mut bytes,
                                    control,
                                )
                                .map(|(axes, _)| axes);
                                preflight_bytes.set(bytes);
                                res
                            })?;
                            probed_axes.insert(key, tags.clone());
                            tags
                        };
                        missing_preferred_axes(query.preferred_axes, &tags)
                    } else {
                        query.preferred_axes.len()
                    };
                    if missing > 0 {
                        deferred_group = Some(current_group);
                        deferred_without_axes.push((missing, physical.into_file(path), exact_name));
                        continue;
                    }
                } else if !deferred_without_axes.is_empty() {
                    deferred_without_axes.sort_by_key(|(missing, ..)| *missing);
                    for (_, candidate, exact) in deferred_without_axes.drain(..) {
                        lock.outside(|| control.check(stage))?;
                        if let Some(id) = lock.outside(|| accept(candidate, exact))? {
                            return Ok(Some(id));
                        }
                    }
                    deferred_group = None;
                }
                let candidate = physical.into_file(path);
                if let Some(id) = lock.outside(|| accept(candidate, exact_name))? {
                    return Ok(Some(id));
                }
            }
            if !deferred_without_axes.is_empty() {
                deferred_without_axes.sort_by_key(|(missing, ..)| *missing);
                for (_, candidate, exact_name) in deferred_without_axes {
                    lock.outside(|| control.check(stage))?;
                    if let Some(id) = lock.outside(|| accept(candidate, exact_name))? {
                        return Ok(Some(id));
                    }
                }
            }
        }
        lock.outside(|| control.check(stage))?;
        for (_, face) in callers {
            if let Some(id) =
                lock.outside(|| accept(FontCandidate::Loaded(face.clone()), caller_exact))?
            {
                return Ok(Some(id));
            }
        }
        for (_, caller) in weak_callers {
            if !weak_patterns.iter().any(|(_, face)| ptr::eq(*face, caller))
                && let Some(id) =
                    lock.outside(|| accept(FontCandidate::Loaded(caller.clone()), false))?
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    fn weak_caller_patterns<'a>(
        &self,
        callers: &[(usize, &'a ResolvedFace)],
        lock: &mut CallLock,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<(Pattern<'static>, &'a ResolvedFace)>, Error> {
        let mut patterns = Vec::<(Pattern<'static>, &ResolvedFace)>::new();
        if callers.is_empty() {
            return Ok(patterns);
        }
        let Some(faces) = MemoryFaces::new(self.api) else {
            return Ok(patterns);
        };
        for &(_, caller) in callers {
            lock.outside(|| control.check(stage))?;
            if patterns.iter().any(|(_, face)| ptr::eq(*face, caller)) {
                continue;
            }
            let raw = faces.query(self.api, caller.bytes(), caller.face_index());
            let Some(pattern) = Pattern::from_raw(self.api, raw) else {
                continue;
            };
            // SAFETY: The scanned pattern is private. Its file entry refers to
            // a placeholder; caller data is already bound to its snapshot.
            unsafe {
                (self.api.FcPatternDel)(pattern.as_ptr(), FC_FILE.as_ptr());
                if (self.api.FcConfigSubstitute)(
                    self.config.as_ptr(),
                    pattern.as_ptr(),
                    FC_MATCH_SCAN,
                ) == 0
                {
                    return Err(failed("applying caller scan substitutions"));
                }
            }
            patterns.push((pattern, caller));
        }
        Ok(patterns)
    }

    fn sort(
        &self,
        pattern: &Pattern<'_>,
        text: Option<&str>,
        weak_callers: &mut [*mut FcPattern],
    ) -> Result<FontSet, Error> {
        let scoring = pattern.for_scoring(text)?;
        let pattern = scoring.as_ref().unwrap_or(pattern);
        let mut status = FC_RESULT_NO_MATCH;
        // SAFETY: The configuration and pattern are live. Keep all alternatives;
        // candidates with identical advertised coverage can have different eligibility.
        let raw = unsafe {
            if weak_callers.is_empty() {
                (self.api.FcFontSort)(
                    self.config.as_ptr(),
                    pattern.as_ptr(),
                    0,
                    ptr::null_mut(),
                    &mut status,
                )
            } else {
                let mut callers = FcFontSet::borrow(weak_callers)
                    .ok_or_else(|| failed("ranking caller fonts"))?;
                let config = self.config.as_ptr();
                let mut sets = [
                    &mut callers as *mut FcFontSet,
                    (self.api.FcConfigGetFonts)(config, FC_SET_SYSTEM),
                    (self.api.FcConfigGetFonts)(config, FC_SET_APPLICATION),
                ];
                // A config can omit a set. Pass only live sets, including our
                // caller set whose pointer array is borrowed for this call.
                let mut count = 1;
                for index in 1..sets.len() {
                    if !sets[index].is_null() {
                        sets[count] = sets[index];
                        count += 1;
                    }
                }
                (self.api.FcFontSetSort)(
                    config,
                    sets.as_mut_ptr(),
                    count as c_int,
                    pattern.as_ptr(),
                    0,
                    ptr::null_mut(),
                    &mut status,
                )
            }
        };
        // Fontconfig 2.13+ returns an allocated empty set for zero matches. A
        // NULL pointer can also signal internal failure with status still NoMatch.
        let set = FontSet {
            api: self.api,
            raw: NonNull::new(raw).ok_or_else(|| failed("sorting candidates"))?,
        };
        match status {
            FC_RESULT_MATCH | FC_RESULT_NO_MATCH => Ok(set),
            _ => Err(failed("sorting candidates")),
        }
    }

    fn ensure_family_index(
        &self,
        limits: &FontLimits,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<std::sync::Arc<FamilyIndexState>>, Error> {
        const MAX_FAMILY_INDEX_BYTES: usize = 8 * 1024 * 1024;
        if limits.max_metadata_bytes == 0 {
            return Ok(None);
        }
        if let Some(existing) = self.family_index.get() {
            return Ok(match &*existing {
                FamilyIndexState::Indexed { metadata_bytes, .. }
                    if *metadata_bytes <= limits.max_metadata_bytes =>
                {
                    Some(existing)
                }
                _ => None,
            });
        }
        let result = self.family_index.get_or_try_init(Some(control), stage, || {
            let mut lock = self.api.lock();
            let mut map: HashMap<UniCase<String>, Vec<(u8, usize)>> = HashMap::new();
            let mut bytes = 0usize;
            for (visited, (slot, face)) in self.scan_patterns_indexed().enumerate() {
                if visited % 64 == 0 {
                    lock.outside(|| control.check(stage))?;
                }
                for family in face.families() {
                    if family.is_empty() {
                        continue;
                    }
                    let key = fc_family_key(family);
                    let is_new = !map.contains_key(&key);
                    let push_slot = map
                        .get(&key)
                        .is_none_or(|slots| slots.last().copied() != Some(slot));
                    let mut added = if is_new {
                        size_of::<UniCase<String>>()
                            .saturating_add(size_of::<Vec<(u8, usize)>>())
                            .saturating_add(key.as_ref().len())
                    } else {
                        0
                    };
                    if push_slot {
                        added = added.saturating_add(size_of::<(u8, usize)>());
                    }
                    let next_bytes = bytes.saturating_add(added);
                    if next_bytes > MAX_FAMILY_INDEX_BYTES {
                        return Ok(FamilyIndexState::Overflowed);
                    }
                    check_limit(
                        ResourceKind::MetadataBytes,
                        next_bytes,
                        limits.max_metadata_bytes,
                    )?;
                    bytes = next_bytes;
                    let slots = map.entry(key).or_default();
                    if push_slot {
                        slots.push(slot);
                    }
                }
            }
            Ok(FamilyIndexState::Indexed {
                map,
                metadata_bytes: bytes,
            })
        });
        match result {
            Ok(state) => Ok(match &*state {
                FamilyIndexState::Indexed { metadata_bytes, .. }
                    if *metadata_bytes <= limits.max_metadata_bytes =>
                {
                    Some(state)
                }
                _ => None,
            }),
            Err(Error::Limit(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn ensure_post_script_index(
        &self,
        limits: &FontLimits,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<std::sync::Arc<PostScriptIndexState>>, Error> {
        const MAX_POST_SCRIPT_INDEX_BYTES: usize = 8 * 1024 * 1024;
        if limits.max_metadata_bytes == 0 {
            return Ok(None);
        }
        if let Some(existing) = self.post_script_index.get() {
            return Ok(match &*existing {
                PostScriptIndexState::Indexed { metadata_bytes, .. }
                    if *metadata_bytes <= limits.max_metadata_bytes =>
                {
                    Some(existing)
                }
                _ => None,
            });
        }
        let result = self
            .post_script_index
            .get_or_try_init(Some(control), stage, || {
                let mut lock = self.api.lock();
                let mut map: HashMap<String, Vec<(u8, usize)>> = HashMap::new();
                let mut bytes = 0usize;
                for (visited, (slot, face)) in self.scan_patterns_indexed().enumerate() {
                    if visited % 64 == 0 {
                        lock.outside(|| control.check(stage))?;
                    }
                    for ps_name in face.post_script_names() {
                        if ps_name.is_empty() {
                            continue;
                        }
                        let is_new = !map.contains_key(ps_name);
                        let push_slot = map
                            .get(ps_name)
                            .is_none_or(|slots| slots.last().copied() != Some(slot));
                        let mut added = if is_new {
                            size_of::<String>()
                                .saturating_add(size_of::<Vec<(u8, usize)>>())
                                .saturating_add(ps_name.len())
                        } else {
                            0
                        };
                        if push_slot {
                            added = added.saturating_add(size_of::<(u8, usize)>());
                        }
                        let next_bytes = bytes.saturating_add(added);
                        if next_bytes > MAX_POST_SCRIPT_INDEX_BYTES {
                            return Ok(PostScriptIndexState::Overflowed);
                        }
                        check_limit(
                            ResourceKind::MetadataBytes,
                            next_bytes,
                            limits.max_metadata_bytes,
                        )?;
                        bytes = next_bytes;
                        let slots = map.entry(ps_name.to_owned()).or_default();
                        if push_slot {
                            slots.push(slot);
                        }
                    }
                }
                Ok(PostScriptIndexState::Indexed {
                    map,
                    metadata_bytes: bytes,
                })
            });
        match result {
            Ok(state) => Ok(match &*state {
                PostScriptIndexState::Indexed { metadata_bytes, .. }
                    if *metadata_bytes <= limits.max_metadata_bytes =>
                {
                    Some(state)
                }
                _ => None,
            }),
            Err(Error::Limit(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn scan_patterns_indexed(&self) -> impl Iterator<Item = ((u8, usize), PatternRef<'_>)> {
        let api = self.api;
        let config = self.config.as_ptr();
        [FC_SET_SYSTEM, FC_SET_APPLICATION]
            .into_iter()
            .enumerate()
            .filter_map(move |(set_idx, kind)| {
                // SAFETY: The config owns the immutable, possibly absent set.
                let set = unsafe { (api.FcConfigGetFonts)(config, kind).as_ref()? };
                let pointers = if set.nfont > 0 && !set.fonts.is_null() {
                    // SAFETY: A live Fontconfig set with `nfont` entries owns this array.
                    unsafe { std::slice::from_raw_parts(set.fonts, set.nfont as usize) }
                } else {
                    &[]
                };
                Some((set_idx as u8, pointers))
            })
            .flat_map(move |(set_idx, pointers)| {
                pointers.iter().enumerate().filter_map(move |(slot, &p)| {
                    Some((
                        (set_idx, slot),
                        PatternRef {
                            api,
                            raw: NonNull::new(p)?,
                        },
                    ))
                })
            })
    }

    fn pattern_at(&self, (set_idx, slot): (u8, usize)) -> Option<PatternRef<'_>> {
        let kind = match set_idx {
            0 => FC_SET_SYSTEM,
            1 => FC_SET_APPLICATION,
            _ => return None,
        };
        // SAFETY: The config owns the immutable, possibly absent set.
        let set = unsafe { (self.api.FcConfigGetFonts)(self.config.as_ptr(), kind).as_ref()? };
        let count = usize::try_from(set.nfont).ok()?;
        if slot >= count || set.fonts.is_null() {
            return None;
        }
        // SAFETY: `slot < count` and `set.fonts` has `count` entries.
        let ptr = unsafe { *set.fonts.add(slot) };
        Some(PatternRef {
            api: self.api,
            raw: NonNull::new(ptr)?,
        })
    }

    fn prefilter_preferred_patterns(
        &self,
        preferred: &[(&str, bool)],
        family_index: Option<&FamilyIndexState>,
        lock: &mut CallLock,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<(Option<PatternRef<'_>>, bool), Error> {
        if let Some(FamilyIndexState::Indexed { map, .. }) = family_index {
            let mut first_slot: Option<(u8, usize)> = None;
            for (idx, &(name, _)) in preferred.iter().enumerate() {
                if idx % 32 == 0 {
                    lock.outside(|| control.check(stage))?;
                }
                let Some(slots) = map.get(&fc_family_key(name)) else {
                    continue;
                };
                for &slot in slots {
                    match first_slot {
                        None => first_slot = Some(slot),
                        Some(prev) if prev == slot => {}
                        Some(_) => return Ok((None, true)),
                    }
                }
            }
            return Ok((first_slot.and_then(|slot| self.pattern_at(slot)), false));
        }
        let mut first = None;
        for (idx, face) in self.scan_patterns().enumerate() {
            if idx % 64 == 0 {
                lock.outside(|| control.check(stage))?;
            }
            if face.family_rank(preferred).is_some() {
                if first.is_some() {
                    return Ok((None, true));
                }
                first = Some(face);
            }
        }
        Ok((first, false))
    }

    fn scan_patterns(&self) -> impl Iterator<Item = PatternRef<'_>> {
        [FC_SET_SYSTEM, FC_SET_APPLICATION]
            .into_iter()
            .filter_map(|kind| {
                // SAFETY: The config owns the immutable, possibly absent set. The
                // iterator runs with the Fontconfig compatibility lock held.
                unsafe { (self.api.FcConfigGetFonts)(self.config.as_ptr(), kind).as_ref() }
            })
            .flat_map(|set| font_patterns(self.api, set))
    }

    fn pattern(&self, query: &Query<'_>, weak_base: bool) -> Result<Pattern<'static>, Error> {
        let lang_tags = resolve_query_lang_tags(query);
        self.pattern_with_lang_tags(query, weak_base, &lang_tags)
    }

    fn pattern_with_lang_tags(
        &self,
        query: &Query<'_>,
        weak_base: bool,
        lang_tags: &[(String, bool)],
    ) -> Result<Pattern<'static>, Error> {
        let fc = self.api;
        // SAFETY: A nonnull result is a new pattern owned by this method.
        let pattern = Pattern::from_raw(fc, unsafe { (fc.FcPatternCreate)() })
            .ok_or_else(|| failed("allocating a query"))?;
        for family in query.families.iter().filter(|name| !name.is_empty()) {
            // Glyph fallback can prefer a covering sibling, while language retains priority.
            pattern.add_string(FC_FAMILY, family, weak_base)?;
        }
        for (tag, weak) in lang_tags {
            pattern.add_string(FC_LANG, tag, *weak)?;
        }
        let stretch = match query.stretch {
            Stretch::UltraCondensed => 50,
            Stretch::ExtraCondensed => 63,
            Stretch::Condensed => 75,
            Stretch::SemiCondensed => 87,
            Stretch::Normal => 100,
            Stretch::SemiExpanded => 113,
            Stretch::Expanded => 125,
            Stretch::ExtraExpanded => 150,
            Stretch::UltraExpanded => 200,
        };
        let style = match query.style {
            Style::Normal => 0,
            Style::Italic => 100,
            Style::Oblique => 110,
        };
        // SAFETY: All objects are owned/live, and the added numbers are copied by value.
        let added = unsafe {
            let weight = (fc.FcWeightFromOpenTypeDouble)(f64::from(query.weight.0));
            (fc.FcPatternAddDouble)(pattern.as_ptr(), FC_WEIGHT.as_ptr(), weight) != 0
                && (fc.FcPatternAddInteger)(pattern.as_ptr(), FC_WIDTH.as_ptr(), stretch) != 0
                && (fc.FcPatternAddInteger)(pattern.as_ptr(), FC_SLANT.as_ptr(), style) != 0
        };
        if !added {
            return Err(failed("adding query properties"));
        }
        if let Some(chars) = CharSet::from_chars(fc, query.text.into_iter().flat_map(str::chars))? {
            pattern.add_charset(&chars)?;
        }
        #[cfg(test)]
        self.substitute_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // SAFETY: Only the private request is modified, with the initialized config live.
        unsafe {
            if (fc.FcConfigSubstitute)(self.config.as_ptr(), pattern.as_ptr(), FC_MATCH_PATTERN)
                == 0
            {
                return Err(failed("applying query substitutions"));
            }
            (fc.FcDefaultSubstitute)(pattern.as_ptr());
        }
        Ok(pattern)
    }

    #[cfg(test)]
    fn substitute_call_count(&self) -> usize {
        self.substitute_calls
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    fn named_miss_hit_count(&self) -> usize {
        self.named_miss_hits
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn base_face_pattern<'a>(
        &'a self,
        filename: &CStr,
        index: u32,
        overflow_bases: &mut Option<OverflowInstanceBases<'a>>,
        lock: &mut CallLock,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<Option<PatternRef<'a>>, Error> {
        const MAX_BASE_FACE_ENTRIES: usize = 65_536;
        let existing = self
            .base_face_index
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let built = if let Some(existing) = existing {
            existing
        } else {
            // Build outside the mutex with periodic checkpointing so cancellation
            // stays responsive, `LEGACY_ABI` is released during callbacks, and re-entrant queries
            // from a checkpoint can never deadlock on an in-progress initialization.
            let mut map: BaseFaceMap = HashMap::new();
            let mut total_entries = 0usize;
            let mut overflowed = false;
            for (visited, (slot, pattern)) in self.scan_patterns_indexed().enumerate() {
                if visited.is_multiple_of(64)
                    && let Some(control) = control
                {
                    lock.outside(|| control.check(stage))?;
                }
                let Some(raw_idx) = pattern.get_integer(FC_INDEX) else {
                    continue;
                };
                let Ok(idx) = u32::try_from(raw_idx) else {
                    continue;
                };
                if (idx >> 16) != 0 || pattern.get_string(FC_POSTSCRIPT_NAME, 0).is_none() {
                    continue;
                }
                let Some(file) = pattern.get_string(FC_FILE, 0) else {
                    continue;
                };
                if let Some(faces) = map.get_mut(file.to_bytes()) {
                    if faces.contains_key(&idx) {
                        continue;
                    }
                    if total_entries >= MAX_BASE_FACE_ENTRIES {
                        overflowed = true;
                        break;
                    }
                    faces.insert(idx, slot);
                    total_entries += 1;
                } else {
                    if total_entries >= MAX_BASE_FACE_ENTRIES {
                        overflowed = true;
                        break;
                    }
                    let mut faces = HashMap::new();
                    faces.insert(idx, slot);
                    map.insert(file.to_bytes().into(), faces);
                    total_entries += 1;
                }
            }
            let candidate = Arc::new(if overflowed {
                BaseFaceIndex::Overflowed
            } else {
                BaseFaceIndex::Indexed(map)
            });
            let (chosen, discarded) = {
                let mut guard = self
                    .base_face_index
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(prev) = guard.as_ref() {
                    (Arc::clone(prev), Some(candidate))
                } else {
                    *guard = Some(Arc::clone(&candidate));
                    (candidate, None)
                }
            };
            drop(discarded);
            chosen
        };
        match built.as_ref() {
            BaseFaceIndex::Indexed(map) => Ok(map
                .get(filename.to_bytes())
                .and_then(|faces| faces.get(&index).copied())
                .and_then(|slot| self.pattern_at(slot))),
            BaseFaceIndex::Overflowed => {
                let key = (filename.to_bytes().into(), index);
                let cache = overflow_bases.get_or_insert_with(HashMap::new);
                if let Some(&cached) = cache.get(&key) {
                    return Ok(cached);
                }
                let mut found = None;
                for (visited, pattern) in self.scan_patterns().enumerate() {
                    if visited.is_multiple_of(64)
                        && let Some(control) = control
                    {
                        lock.outside(|| control.check(stage))?;
                    }
                    if pattern.get_integer(FC_INDEX) == Some(index as c_int)
                        && pattern.get_string(FC_FILE, 0) == Some(filename)
                        && pattern.get_string(FC_POSTSCRIPT_NAME, 0).is_some()
                    {
                        found = Some(pattern);
                        break;
                    }
                }
                cache.insert(key, found);
                Ok(found)
            }
        }
    }

    fn file_face<'a>(
        &'a self,
        face: PatternRef<'_>,
        overflow_bases: &mut Option<OverflowInstanceBases<'a>>,
        lock: &mut CallLock,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<Option<(PathBuf, PlatformFace)>, Error> {
        // The snapshot parser accepts SFNT faces and collections. FreeType also catalogs
        // other formats, including BDF and PCF, which cannot enter that parser.
        if face
            .get_string(FC_FONTFORMAT, 0)
            .is_some_and(|format| !matches!(format.to_bytes(), b"TrueType" | b"CFF"))
        {
            return Ok(None);
        }
        let Some(filename) = face.get_string(FC_FILE, 0) else {
            return Ok(None);
        };
        let Some(index) = face
            .get_integer(FC_INDEX)
            .and_then(|idx| u32::try_from(idx).ok())
        else {
            return Ok(None);
        };
        let instance = (index >> 16) as u16;
        let named_instance = (instance != 0).then_some(instance);
        let index = index & 0xffff;
        let base = if named_instance.is_some() {
            self.base_face_pattern(filename, index, overflow_bases, lock, control, stage)?
        } else {
            None
        };
        // Named styles can have their own PostScript name. Use the physical scan
        // pattern's names when available, including any scan-rule aliases.
        let mut families = match base {
            Some(pattern) => pattern.families(),
            None => face.families(),
        };
        let Some(family) = families.next() else {
            return Ok(None);
        };
        let post_script_source = if named_instance.is_some() {
            base
        } else {
            Some(face)
        };
        let path = self.resolve_path(Path::new(OsStr::from_bytes(filename.to_bytes())));
        Ok(Some((
            path,
            PlatformFace {
                location_metadata: None,
                index,
                family: family.to_owned(),
                other_families: families.map(str::to_owned).collect(),
                post_script_name: post_script_source
                    .and_then(|pattern| pattern.get_string(FC_POSTSCRIPT_NAME, 0))
                    .and_then(|name| name.to_str().ok())
                    .map(str::to_owned),
                variations: Vec::new(),
                fallback_scale: 1.0,
                named_instance,
                post_script_alias_filter: false,
                expected_file_stamp: None,
                required_uvs: None,
                unmapped_uvs_marks: Vec::new(),
                allowed_symbol_pages: None,
            },
        )))
    }
}

fn resolve_query_lang_tags(query: &Query<'_>) -> Vec<(String, bool)> {
    let Some(language) = query.language else {
        return Vec::new();
    };
    let host = host_locale_env();
    fontconfig_lang_tags(language, host.as_deref(), query.hant_region)
}

fn family_rank(preferred: &[(&str, bool)], rank: usize, strong: bool) -> usize {
    if strong {
        rank
    } else {
        preferred.len() + 1 + rank
    }
}

fn probe_face_table_metadata(
    path: &Path,
    index: u32,
    read_fvar: bool,
    limits: &FontLimits,
    scan_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<
    (
        Vec<crate::face::VariationAxis>,
        crate::face::ColorTableFlags,
    ),
    Error,
> {
    let mut opened = match OpenPlatformFont::new(path, control) {
        Ok(opened) => opened,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => return Ok((Vec::new(), crate::face::ColorTableFlags::NONE)),
    };
    let mut probe = Probe::new(&mut opened, limits, scan_bytes);
    let Some(directory) = (match probe.directory(index) {
        Ok(directory) => directory,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => return Ok((Vec::new(), crate::face::ColorTableFlags::NONE)),
    }) else {
        return Ok((Vec::new(), crate::face::ColorTableFlags::NONE));
    };
    let color_tables = directory.color_tables();
    if !read_fvar {
        return Ok((Vec::new(), color_tables));
    }
    let Some(bytes) = (match probe.table(&directory, b"fvar", MAX_FVAR_TABLE_BYTES) {
        Ok(bytes) => bytes,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => return Ok((Vec::new(), color_tables)),
    }) else {
        return Ok((Vec::new(), color_tables));
    };
    let axes = FvarTable::parse(&bytes)
        .map(crate::face::parse_fvar_table_axes)
        .unwrap_or_default();
    Ok((axes, color_tables))
}

fn fontconfig_weight_to_css(fc_weight: c_int) -> Weight {
    // Upstream Fontconfig `FcWeightToOpenTypeDouble` piecewise-linear knot table.
    const KNOTS: [(c_int, u16); 12] = [
        (0, 100),
        (40, 200),
        (50, 300),
        (55, 350),
        (75, 380),
        (80, 400),
        (100, 500),
        (180, 600),
        (200, 700),
        (205, 800),
        (210, 900),
        (215, 1000),
    ];
    if fc_weight <= KNOTS[0].0 {
        return Weight(KNOTS[0].1);
    }
    for pair in KNOTS.windows(2) {
        if fc_weight <= pair[1].0 {
            let num = (fc_weight - pair[0].0) as f32;
            let den = (pair[1].0 - pair[0].0) as f32;
            let css = f32::from(pair[0].1) + (num / den) * f32::from(pair[1].1 - pair[0].1);
            return Weight(css.round().clamp(1.0, 1000.0) as u16);
        }
    }
    Weight(1000)
}

fn fontconfig_width_to_stretch(fc_width: c_int) -> Stretch {
    match fc_width {
        ..=56 => Stretch::UltraCondensed,
        57..=68 => Stretch::ExtraCondensed,
        69..=81 => Stretch::Condensed,
        82..=93 => Stretch::SemiCondensed,
        94..=106 => Stretch::Normal,
        107..=118 => Stretch::SemiExpanded,
        119..=137 => Stretch::Expanded,
        138..=175 => Stretch::ExtraExpanded,
        176.. => Stretch::UltraExpanded,
    }
}

fn host_locale_env() -> Option<String> {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .find_map(|var| std::env::var(var).ok().filter(|val| !val.trim().is_empty()))
}

fn default_fc_locale_env() -> Option<String> {
    ["FC_LANG", "LC_ALL", "LC_CTYPE", "LANG", "LANGUAGE"]
        .into_iter()
        .find_map(|var| std::env::var(var).ok().filter(|val| !val.trim().is_empty()))
}

/// Converts a BCP 47 or POSIX locale tag into ordered `(tag, weak)` entries for Fontconfig's
/// `FC_LANG` property.
///
/// - Accepts both `'-'` and `'_'` separators and strips `.encoding`/`@modifier` suffixes.
/// - Always preserves the normalized original tag strongly so explicit Fontconfig rules fire first.
/// - Maps explicit 3-part Chinese script+region tags (`zh-Hant-HK`, `zh-Hans-CN`, etc.) to the
///   territory orthography keys (`zh-hk`, `zh-cn`) Fontconfig indexes in its `.orth` tables.
/// - Keeps regionless `zh-Hant` non-destructive: uses an explicitly configured region or a
///   Traditional Chinese host locale (`HK`/`MO`/`TW`) weakly, never unconditionally forcing `zh-tw`.
/// - Adds weak base `ko`/`ja` for regional `ko-KR`/`ja-JP` tags because Fontconfig keys Korean and
///   Japanese orthographies as `ko` and `ja`.
fn fontconfig_lang_tags(
    language: &str,
    host_locale: Option<&str>,
    hant_region: Option<&str>,
) -> Vec<(String, bool)> {
    let cleaned = language
        .trim()
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .trim();
    if cleaned.is_empty() {
        return Vec::new();
    }
    let normalized = cleaned.replace('_', "-");
    let mut tags: Vec<(String, bool)> = vec![(normalized.clone(), false)];
    let push_unique = |tags: &mut Vec<(String, bool)>, candidate: String, weak: bool| {
        if !tags
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(&candidate))
        {
            tags.push((candidate, weak));
        }
    };

    let (lang, script, region) = crate::platform::parse_locale_parts(cleaned);
    let Some(lang) = lang else {
        return tags;
    };
    if lang.eq_ignore_ascii_case("zh") {
        let Some(script) = script else {
            return tags;
        };
        if script.eq_ignore_ascii_case("Hans") {
            if let Some(region) = region {
                let lower = region.to_ascii_lowercase();
                push_unique(&mut tags, format!("zh-{lower}"), false);
                if lower != "cn" {
                    push_unique(&mut tags, "zh-cn".to_owned(), true);
                }
            } else {
                let host_hans = host_locale.and_then(|loc| {
                    let (hl, _, hr) = crate::platform::parse_locale_parts(loc);
                    (hl.is_some_and(|l| l.eq_ignore_ascii_case("zh"))
                        && hr.is_some_and(|r| {
                            r.eq_ignore_ascii_case("cn") || r.eq_ignore_ascii_case("sg")
                        }))
                    .then(|| hr.unwrap().to_ascii_lowercase())
                });
                if let Some(region) = host_hans {
                    push_unique(&mut tags, format!("zh-{region}"), true);
                }
                push_unique(&mut tags, "zh-cn".to_owned(), true);
            }
        } else if script.eq_ignore_ascii_case("Hant") {
            if let Some(region) = region {
                push_unique(
                    &mut tags,
                    format!("zh-{}", region.to_ascii_lowercase()),
                    false,
                );
            } else if let Some(configured) = hant_region {
                push_unique(
                    &mut tags,
                    format!("zh-{}", configured.to_ascii_lowercase()),
                    true,
                );
            } else if let Some(host_hant) = host_locale.and_then(|loc| {
                let (hl, _, hr) = crate::platform::parse_locale_parts(loc);
                (hl.is_some_and(|l| l.eq_ignore_ascii_case("zh"))
                    && hr.is_some_and(|r| {
                        r.eq_ignore_ascii_case("tw")
                            || r.eq_ignore_ascii_case("hk")
                            || r.eq_ignore_ascii_case("mo")
                    }))
                .then(|| hr.unwrap().to_ascii_lowercase())
            }) {
                push_unique(&mut tags, format!("zh-{host_hant}"), true);
            }
        }
    } else if (lang.eq_ignore_ascii_case("ko") || lang.eq_ignore_ascii_case("ja"))
        && region.is_some()
    {
        push_unique(&mut tags, lang.to_ascii_lowercase(), true);
    }
    tags
}

fn eq_family(a: &str, b: &str) -> bool {
    // Fontconfig compares folded Unicode and ignores ASCII spaces. Most names
    // compare directly or can be compared with a byte iterator.
    if a.is_ascii() && b.is_ascii() {
        let fold = |byte: u8| (byte != b' ').then_some(byte.to_ascii_lowercase());
        return a.bytes().filter_map(fold).eq(b.bytes().filter_map(fold));
    }
    if unicase::eq(a, b) {
        return true;
    }
    if !a.contains(' ') && !b.contains(' ') {
        return false;
    }
    let (mut left, mut right) = ([0; 128], [0; 128]);
    unicase::eq(
        &without_blanks(a, &mut left),
        &without_blanks(b, &mut right),
    )
}

fn without_blanks<'a>(name: &'a str, buffer: &'a mut [u8]) -> std::borrow::Cow<'a, str> {
    use std::borrow::Cow;

    if !name.contains(' ') {
        return Cow::Borrowed(name);
    }
    if name.len() > buffer.len() {
        return Cow::Owned(name.replace(' ', ""));
    }
    let mut length = 0;
    for byte in name.bytes().filter(|&byte| byte != b' ') {
        buffer[length] = byte;
        length += 1;
    }
    // Removing ASCII spaces preserves UTF-8.
    Cow::Borrowed(std::str::from_utf8(&buffer[..length]).unwrap_or(name))
}

fn fc_family_key(name: &str) -> UniCase<String> {
    if name.contains(' ') {
        UniCase::new(name.replace(' ', ""))
    } else {
        UniCase::new(name.to_owned())
    }
}

fn failed(operation: &str) -> Error {
    Error::Platform(format!("Fontconfig failed while {operation}"))
}

struct Pattern<'a>(PatternRef<'a>);

impl<'a> Pattern<'a> {
    fn from_raw(api: &'a Api, raw: *mut FcPattern) -> Option<Self> {
        Some(Self(PatternRef {
            api,
            raw: NonNull::new(raw)?,
        }))
    }

    fn as_ptr(&self) -> *mut FcPattern {
        self.0.raw.as_ptr()
    }

    fn as_ref(&self) -> PatternRef<'_> {
        self.0
    }

    fn add_string(&self, key: &CStr, value: &str, weak: bool) -> Result<(), Error> {
        let value = CString::new(value).map_err(|_| failed("encoding a query string"))?;
        // SAFETY: The pattern and NUL-terminated strings are live. Fontconfig copies the value.
        let added = unsafe {
            if weak {
                (self.0.api.FcPatternAddWeak)(
                    self.as_ptr(),
                    key.as_ptr(),
                    FcValue::string(&value),
                    1,
                )
            } else {
                (self.0.api.FcPatternAddString)(self.as_ptr(), key.as_ptr(), value.as_ptr().cast())
            }
        };
        if added == 0 {
            return Err(failed("adding a query string"));
        }
        Ok(())
    }

    fn add_charset(&self, chars: &CharSet<'_>) -> Result<(), Error> {
        // SAFETY: The live pattern retains its own reference to the live charset.
        if unsafe {
            (self.0.api.FcPatternAddCharSet)(self.as_ptr(), FC_CHARSET.as_ptr(), chars.raw.as_ptr())
        } == 0
        {
            return Err(failed("adding query character coverage"));
        }
        Ok(())
    }

    fn for_scoring(&self, text: Option<&str>) -> Result<Option<Self>, Error> {
        let Some(text) = text else { return Ok(None) };
        let fc = self.0.api;
        let Some(omitted) = CharSet::from_chars(
            fc,
            text.chars().filter(|&ch| cluster::is_default_ignorable(ch)),
        )?
        else {
            return Ok(None);
        };
        if self.as_ref().charset(0).is_none() {
            return Ok(None);
        }
        // Keep the full substituted request for render rules. Remove ignored
        // characters only from the scoring copy, keeping other charset edits.
        // SAFETY: Only the new owned pattern is mutated. Its charsets are borrowed
        // from the original live pattern when making each scoring set.
        let scored = unsafe {
            let scored = Self::from_raw(fc, (fc.FcPatternDuplicate)(self.as_ptr()))
                .ok_or_else(|| failed("copying a query for scoring"))?;
            (fc.FcPatternDel)(scored.as_ptr(), FC_CHARSET.as_ptr());
            for chars in (0..).map_while(|index| self.as_ref().charset(index)) {
                let raw = (fc.FcCharSetSubtract)(chars.as_ptr(), omitted.raw.as_ptr());
                let chars = CharSet::from_raw(fc, raw)
                    .ok_or_else(|| failed("filtering query character coverage"))?;
                if (fc.FcCharSetCount)(chars.raw.as_ptr()) != 0 {
                    scored.add_charset(&chars)?;
                }
            }
            scored
        };
        Ok(Some(scored))
    }

    fn preferred_families(&self) -> Vec<(&str, bool)> {
        let mut names = Vec::new();
        let mut last_strong = None;
        for index in 0.. {
            let mut value = MaybeUninit::<FcValue>::uninit();
            let mut binding = FC_VALUE_BINDING_WEAK;
            // SAFETY: The query is live, and both out parameters have the C ABI layout.
            let status = unsafe {
                (self.0.api.FcPatternGetWithBinding)(
                    self.as_ptr(),
                    FC_FAMILY.as_ptr(),
                    index,
                    value.as_mut_ptr(),
                    &mut binding,
                )
            };
            if status != FC_RESULT_MATCH {
                break;
            }
            if let Some(name) = self
                .as_ref()
                .get_string(FC_FAMILY, index)
                .and_then(|s| s.to_str().ok())
            {
                names.push((name, binding != FC_VALUE_BINDING_WEAK));
            }
            // FcValueBindingWeak is zero. Keep weak prefer entries before the last
            // strong/same value as Skia does. Trailing defaults cannot shadow
            // the next authored family.
            if binding != FC_VALUE_BINDING_WEAK {
                last_strong = Some(names.len());
            }
        }
        if let Some(length) = last_strong {
            names.truncate(length);
        }
        names
    }
}

struct CharSet<'a> {
    api: &'a Api,
    raw: NonNull<FcCharSet>,
}

impl<'a> CharSet<'a> {
    fn from_raw(api: &'a Api, raw: *mut FcCharSet) -> Option<Self> {
        Some(Self {
            api,
            raw: NonNull::new(raw)?,
        })
    }

    fn from_chars(
        api: &'a Api,
        mut chars: impl Iterator<Item = char>,
    ) -> Result<Option<Self>, Error> {
        let Some(first) = chars.next() else {
            return Ok(None);
        };
        // SAFETY: A nonnull result is a new set owned by this method.
        let set = Self::from_raw(api, unsafe { (api.FcCharSetCreate)() })
            .ok_or_else(|| failed("allocating a character set"))?;
        // SAFETY: The locally owned set is mutable and each character is copied.
        if !std::iter::once(first)
            .chain(chars)
            .all(|ch| unsafe { (api.FcCharSetAddChar)(set.raw.as_ptr(), u32::from(ch)) != 0 })
        {
            return Err(failed("building query character coverage"));
        }
        Ok(Some(set))
    }
}

impl Drop for CharSet<'_> {
    fn drop(&mut self) {
        // SAFETY: This wrapper owns a reference to the set and is scoped to the lock.
        unsafe { (self.api.FcCharSetDestroy)(self.raw.as_ptr()) };
    }
}

impl Drop for Pattern<'_> {
    fn drop(&mut self) {
        // SAFETY: This wrapper owns the pattern and is scoped to a native call lock.
        unsafe { (self.0.api.FcPatternDestroy)(self.as_ptr()) };
    }
}

#[derive(Clone, Copy)]
struct PatternRef<'a> {
    api: &'a Api,
    raw: NonNull<FcPattern>,
}

impl<'a> PatternRef<'a> {
    fn get_string(self, key: &CStr, index: c_int) -> Option<&'a CStr> {
        let mut value = ptr::null_mut();
        // SAFETY: The pattern stays live and unmodified for the borrow of its owner.
        let status = unsafe {
            (self.api.FcPatternGetString)(self.raw.as_ptr(), key.as_ptr(), index, &mut value)
        };
        (status == FC_RESULT_MATCH && !value.is_null())
            .then(|| unsafe { CStr::from_ptr(value.cast()) })
    }

    fn families(self) -> impl Iterator<Item = &'a str> {
        (0..)
            .map_while(move |index| self.get_string(FC_FAMILY, index))
            .filter_map(|value| value.to_str().ok())
    }

    fn post_script_names(self) -> impl Iterator<Item = &'a str> {
        (0..)
            .map_while(move |index| self.get_string(FC_POSTSCRIPT_NAME, index))
            .filter_map(|value| value.to_str().ok())
    }

    fn localized_families(self) -> Vec<LocalizedFamilyName> {
        let mut families = Vec::new();
        for index in 0.. {
            let Some(name) = self.get_string(FC_FAMILY, index) else {
                break;
            };
            let Ok(name) = name.to_str() else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let language = self
                .get_string(FC_FAMILYLANG, index)
                .and_then(|lang| lang.to_str().ok())
                .filter(|lang| !lang.is_empty() && !lang.eq_ignore_ascii_case("xx"))
                .map(str::to_owned);
            families.push(LocalizedFamilyName {
                name: name.to_owned(),
                language,
                kind: FamilyNameKind::Legacy,
            });
        }
        families
    }

    fn family_rank(self, preferred: &[(&str, bool)]) -> Option<usize> {
        let mut weak = None;
        for (rank, &(name, strong)) in preferred.iter().enumerate() {
            if self.families().any(|family| eq_family(family, name)) {
                if strong {
                    return Some(rank);
                }
                weak.get_or_insert_with(|| family_rank(preferred, rank, false));
            }
        }
        weak
    }

    fn get_integer(self, key: &CStr) -> Option<c_int> {
        let mut value = 0;
        // SAFETY: The pattern and output are live.
        let status = unsafe {
            (self.api.FcPatternGetInteger)(self.raw.as_ptr(), key.as_ptr(), 0, &mut value)
        };
        (status == FC_RESULT_MATCH).then_some(value)
    }

    fn get_bool(self, key: &CStr) -> Option<bool> {
        let mut value = 0;
        // SAFETY: The pattern and output are live.
        let status =
            unsafe { (self.api.FcPatternGetBool)(self.raw.as_ptr(), key.as_ptr(), 0, &mut value) };
        (status == FC_RESULT_MATCH).then_some(value != 0)
    }

    fn is_symbol(self) -> bool {
        self.get_bool(FC_SYMBOL).unwrap_or(false)
    }

    fn charset(self, index: c_int) -> Option<NonNull<FcCharSet>> {
        let mut chars = ptr::null_mut();
        // SAFETY: A returned charset is borrowed from the live immutable pattern.
        let status = unsafe {
            (self.api.FcPatternGetCharSet)(
                self.raw.as_ptr(),
                FC_CHARSET.as_ptr(),
                index,
                &mut chars,
            )
        };
        if status == FC_RESULT_MATCH {
            NonNull::new(chars)
        } else {
            None
        }
    }

    fn coverage(self, text: Option<&str>, rtl: bool, pass: CoveragePass) -> Option<Coverage> {
        let Some(text) = text else {
            return Some(Coverage::Nominal);
        };
        let first = self.charset(0);
        let maps = |ch| {
            let has_char = |chars: NonNull<FcCharSet>| {
                // SAFETY: The charset belongs to this borrowed scan pattern.
                unsafe { (self.api.FcCharSetHasChar)(chars.as_ptr(), u32::from(ch)) != 0 }
            };
            first.is_none_or(|first| {
                has_char(first) || (1..).map_while(|index| self.charset(index)).any(has_char)
            })
        };
        if cluster::has_advertised_coverage(text, rtl, maps) {
            return Some(match pass {
                CoveragePass::ExactVariation => Coverage::Variation {
                    required: Some(Vec::new()),
                    unmapped_marks: Vec::new(),
                },
                _ => Coverage::Nominal,
            });
        }
        if !matches!(pass, CoveragePass::ExactVariation) && self.is_symbol() {
            // Respect scan rules for the PUA alias used by the physical OS/2 page.
            let pages = [0, 1].map(|page| {
                cluster::has_advertised_coverage(text, rtl, |ch| {
                    maps(ch) || PlatformCmap::legacy_arabic_alias(ch, page).is_some_and(maps)
                })
            });
            if pages.iter().any(|&allowed| allowed) {
                return Some(Coverage::LegacyArabic(pages));
            }
        }
        let missing = cluster::unadvertised_variations(text, rtl, maps)?;
        let required = match (pass, missing.bases.is_empty()) {
            (CoveragePass::Nominal, false) => return None,
            (CoveragePass::ExactVariation, _) | (_, false) => Some(missing.bases),
            _ => None,
        };
        Some(Coverage::Variation {
            required,
            unmapped_marks: missing.marks,
        })
    }

    fn variations(self) -> Vec<Variation> {
        let Some(settings) = self
            .get_string(FC_FONT_VARIATIONS, 0)
            .and_then(|s| s.to_str().ok())
        else {
            return Vec::new();
        };
        let mut axes = Vec::<Variation>::new();
        for setting in settings.split(',') {
            let Some((tag, value)) = setting.split_once('=') else {
                continue;
            };
            let Ok(tag) = <[u8; 4]>::try_from(tag.trim().as_bytes()) else {
                continue;
            };
            let Ok(value) = value.trim().parse::<f32>() else {
                continue;
            };
            if !value.is_finite() || !tag.iter().all(|byte| matches!(byte, b' '..=b'~')) {
                continue;
            }
            if let Some(axis) = axes.iter_mut().find(|axis| axis.tag == tag) {
                axis.value = value;
            } else {
                axes.push(Variation { tag, value });
            }
        }
        axes
    }
}

struct FontSet {
    api: &'static Api,
    raw: NonNull<FcFontSet>,
}

impl FontSet {
    fn iter(&self) -> impl Iterator<Item = PatternRef<'_>> {
        // SAFETY: FcFontSort returned this owned font set.
        font_patterns(self.api, unsafe { self.raw.as_ref() })
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        // SAFETY: FcFontSort returned this owned font set.
        unsafe { (self.api.FcFontSetSortDestroy)(self.raw.as_ptr()) };
    }
}

fn font_patterns<'a>(api: &'a Api, set: &'a FcFontSet) -> impl Iterator<Item = PatternRef<'a>> {
    let pointers = if set.nfont > 0 && !set.fonts.is_null() {
        // SAFETY: A live Fontconfig set with nfont entries owns this array.
        unsafe { std::slice::from_raw_parts(set.fonts, set.nfont as usize) }
    } else {
        &[]
    };
    pointers.iter().filter_map(|&p| {
        Some(PatternRef {
            api,
            raw: NonNull::new(p)?,
        })
    })
}

/// Try the rest of the catalog after a file disappears. Admission runs first so retained
/// snapshots win. Dangling symlinks keep their source errors.
pub(super) fn defer_missing_source<T>(
    error: Error,
    first_missing: &mut Option<Error>,
) -> Result<Option<T>, Error> {
    let path = match &error {
        Error::Io { path, .. } | Error::Source { path, .. } | Error::SourceChanged { path, .. } => {
            path
        }
        _ => return Err(error),
    };
    if source_disappeared(path) {
        first_missing.get_or_insert(error);
        Ok(None)
    } else {
        Err(error)
    }
}

fn source_disappeared(path: &Path) -> bool {
    // A dangling ancestor also gives ENOENT at the leaf. Inspect the components
    // before treating the original source error as a stale catalog entry.
    if !matches!(path.symlink_metadata(), Err(error) if error.kind() == ErrorKind::NotFound) {
        return false;
    }
    for component in path
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
    {
        match component.symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Ok(metadata) => {
                return metadata.is_dir() || (metadata.is_symlink() && component.is_dir());
            }
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod named_miss_cache_tests {
    use super::*;

    fn miss_key(families: &[&str]) -> NamedMissKey {
        NamedMissKey {
            families: families.iter().map(|&f| Box::<str>::from(f)).collect(),
            lang_tags: Box::new([]),
            default_locale: None,
            weight: Weight::NORMAL,
            stretch: Stretch::Normal,
            style: Style::Normal,
        }
    }

    #[test]
    fn remove_family_matches_fontconfig_space_insensitive_and_case_folded_names() {
        let mut cache = NamedMissCache::default();
        let no_space = miss_key(&["NotoSans"]);
        let with_unicode = miss_key(&["über  schrift"]);
        let unrelated = miss_key(&["Liberation Serif"]);
        let preferred: PreferredFamilies = Arc::from([]);

        cache.insert(no_space.clone(), Arc::clone(&preferred));
        cache.insert(with_unicode.clone(), Arc::clone(&preferred));
        cache.insert(unrelated.clone(), Arc::clone(&preferred));
        assert_eq!(cache.entries.len(), 3);
        assert_eq!(cache.order.len(), 3);

        // Removing `"Noto Sans"` must evict `"NotoSans"` via `eq_family`.
        cache.remove_family("Noto Sans");
        assert!(cache.get(&no_space).is_none());
        assert!(cache.get(&with_unicode).is_some());
        assert!(cache.get(&unrelated).is_some());
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.order.len(), 2);

        // Removing `"ÜBER SCHRIFT"` must evict `"über  schrift"` via `eq_family`.
        cache.remove_family("ÜBER SCHRIFT");
        assert!(cache.get(&with_unicode).is_none());
        assert!(cache.get(&unrelated).is_some());
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.order.len(), 1);

        // Removing `"LiberationSerif"` leaves the cache empty with zero tracked bytes.
        cache.remove_family("LiberationSerif");
        assert!(cache.entries.is_empty());
        assert!(cache.order.is_empty());
        assert_eq!(cache.bytes, 0);
    }
}
