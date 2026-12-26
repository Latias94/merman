//! Dynamic Android API 29+ (`ASystemFontIterator` / `AFont`) native font service backend
//! with `/system/etc/font_fallback.xml`, legacy `/system/etc/fonts.xml`, and OEM
//! `fonts_customization.xml` parsing (including API < 29 XML fallback).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::sfnt::{self, FvarTable, name_id};
use unicase::UniCase;

use crate::budget::{FontLimits, ResourceKind, check_limit};
use crate::control::{Checkpoint, NoopCheckpoint, Stage};
use crate::error::Error;
use crate::face::{
    FaceMetadata, FamilyNameKind, FontClassification, FontStretch as Stretch, FontStyle as Style,
    FontWeight as Weight, LocalizedFamilyName, Variation,
};
use crate::names::Records;
use crate::platform::{
    AcceptFallback, FamilyFace, FamilyQuery, MAX_FVAR_TABLE_BYTES, PlatformFace, PlatformFaceInfo,
    cache::SingleFlightCache, css_width, locale_match_rank, normalize_family_lookup_key,
    requested_generic, stretch_from_percentage,
};
use crate::query::{GenericFamily, GlyphFallback, missing_preferred_axes, style_rank};
use crate::registry::platform_file::{OpenPlatformFont, Probe};
use crate::source::{FileStamp, FileStampProbe};

mod xml;
use xml::RawAndroidFont;

struct ASystemFontIterator {}
struct AFont {}

struct Api {
    open_iterator: unsafe extern "C" fn() -> *mut ASystemFontIterator,
    close_iterator: unsafe extern "C" fn(*mut ASystemFontIterator),
    next_font: unsafe extern "C" fn(*mut ASystemFontIterator) -> *mut AFont,
    close_font: unsafe extern "C" fn(*mut AFont),
    font_file_path: unsafe extern "C" fn(*const AFont) -> *const c_char,
    font_weight: unsafe extern "C" fn(*const AFont) -> u16,
    font_is_italic: unsafe extern "C" fn(*const AFont) -> bool,
    font_locale: unsafe extern "C" fn(*const AFont) -> *const c_char,
    font_collection_index: unsafe extern "C" fn(*const AFont) -> usize,
    font_axis_count: unsafe extern "C" fn(*const AFont) -> usize,
    font_axis_tag: unsafe extern "C" fn(*const AFont, u32) -> u32,
    font_axis_value: unsafe extern "C" fn(*const AFont, u32) -> f32,
    _library: libloading::Library,
}

// SAFETY: Android's NDK font iterator functions operate on per-call opaque iterator handles
// and read-only system font records; the loaded library stays alive for `'static`.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn get() -> Option<&'static Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: Signatures follow Android NDK `<android/system_fonts.h>` / `<android/font.h>`
            // introduced in Android 10 (API 29). Missing library or symbols on older API levels
            // safely return `None`.
            unsafe {
                let library = libloading::Library::new("libandroid.so").ok()?;
                Some(Self {
                    open_iterator: *library.get(b"ASystemFontIterator_open\0").ok()?,
                    close_iterator: *library.get(b"ASystemFontIterator_close\0").ok()?,
                    next_font: *library.get(b"ASystemFontIterator_next\0").ok()?,
                    close_font: *library.get(b"AFont_close\0").ok()?,
                    font_file_path: *library.get(b"AFont_getFontFilePath\0").ok()?,
                    font_weight: *library.get(b"AFont_getWeight\0").ok()?,
                    font_is_italic: *library.get(b"AFont_isItalic\0").ok()?,
                    font_locale: *library.get(b"AFont_getLocale\0").ok()?,
                    font_collection_index: *library.get(b"AFont_getCollectionIndex\0").ok()?,
                    font_axis_count: *library.get(b"AFont_getAxisCount\0").ok()?,
                    font_axis_tag: *library.get(b"AFont_getAxisTag\0").ok()?,
                    font_axis_value: *library.get(b"AFont_getAxisValue\0").ok()?,
                    _library: library,
                })
            }
        })
        .as_ref()
    }
}

#[derive(Clone)]
struct IndexedAndroidFace {
    path: PathBuf,
    index: u32,
    file_stamp: Option<FileStamp>,
    family: String,
    families: Vec<LocalizedFamilyName>,
    other_families: Vec<String>,
    post_script_name: Option<String>,
    all_post_script_names: Vec<String>,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    monospaced: bool,
    classification: FontClassification,
    color_tables: crate::face::ColorTableFlags,
    locale: Option<String>,
    variations: Vec<Variation>,
    variation_axes: Vec<crate::face::VariationAxis>,
    fallback_for: Option<String>,
    xml_priority: Option<usize>,
}

impl IndexedAndroidFace {
    fn location_metadata(&self) -> Arc<crate::FaceMetadata> {
        Arc::new(crate::FaceMetadata {
            families: self.families.clone(),
            post_script_name: self.post_script_name.clone(),
            weight: self.weight,
            stretch: self.stretch,
            style: self.style,
            monospaced: self.monospaced,
            classification: self.classification,
            color_tables: self.color_tables,
            variation_axes: self.variation_axes.clone(),
        })
    }

    fn to_platform_face_with(
        &self,
        family: String,
        post_script_name: Option<String>,
        include_other_families: bool,
    ) -> PlatformFace {
        PlatformFace {
            location_metadata: None,
            index: self.index,
            family,
            post_script_name,
            other_families: if include_other_families {
                self.other_families.clone()
            } else {
                Vec::new()
            },
            variations: self.variations.clone(),
            expected_file_stamp: self.file_stamp,
            fallback_scale: 1.0,
        }
    }

    fn to_platform_face(&self) -> PlatformFace {
        self.to_platform_face_with(self.family.clone(), self.post_script_name.clone(), true)
    }

    fn to_platform_face_for_family(&self) -> PlatformFace {
        self.to_platform_face_with(self.family.clone(), self.post_script_name.clone(), false)
    }

    fn to_platform_face_for_post_script(&self, requested: &str) -> PlatformFace {
        self.to_platform_face_with(self.family.clone(), Some(requested.to_owned()), true)
    }

    fn to_face_info(&self) -> PlatformFaceInfo {
        PlatformFaceInfo {
            family: self.family.clone(),
            families: self.families.clone(),
            post_script_name: self.post_script_name.clone(),
            path: Some(self.path.clone()),
            face_index: Some(self.index),
            weight: self.weight,
            stretch: self.stretch,
            style: self.style,
            variation_axes: self.variation_axes.clone(),
        }
    }

    fn owned_metadata_bytes(&self) -> usize {
        let mut bytes = size_of::<Self>()
            .saturating_add(self.path.as_os_str().len())
            .saturating_add(self.family.len())
            .saturating_add(self.post_script_name.as_deref().map_or(0, str::len))
            .saturating_add(self.locale.as_deref().map_or(0, str::len))
            .saturating_add(self.fallback_for.as_deref().map_or(0, str::len))
            .saturating_add(self.variations.len().saturating_mul(size_of::<Variation>()))
            .saturating_add(
                self.variation_axes
                    .len()
                    .saturating_mul(size_of::<crate::face::VariationAxis>()),
            );
        for entry in &self.families {
            bytes = bytes
                .saturating_add(size_of::<LocalizedFamilyName>())
                .saturating_add(entry.name.len())
                .saturating_add(entry.language.as_deref().map_or(0, str::len));
        }
        for name in &self.other_families {
            bytes = bytes
                .saturating_add(size_of::<String>())
                .saturating_add(name.len());
        }
        for ps_name in &self.all_post_script_names {
            bytes = bytes
                .saturating_add(size_of::<String>())
                .saturating_add(ps_name.len());
        }
        bytes
    }
}

struct IndexedAndroidCatalog {
    faces: Arc<[IndexedAndroidFace]>,
    family_index: HashMap<UniCase<String>, Vec<usize>>,
    normalized_family_index: HashMap<UniCase<String>, Vec<usize>>,
    post_script_index: HashMap<String, Vec<usize>>,
    xml_config: Option<Arc<xml::AndroidFontConfig>>,
    metadata_bytes: usize,
}

struct AndroidInventory {
    raw_snapshot: Arc<[RawAndroidFont]>,
    file_stamps: Arc<HashMap<PathBuf, FileStampProbe>>,
    xml_config: Option<Arc<xml::AndroidFontConfig>>,
    xml_stamps: Arc<[(PathBuf, FileStampProbe)]>,
}

impl AndroidInventory {
    fn enumerate(
        api: Option<&'static Api>,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Self, Error> {
        let (xml_config, xml_stamps) = xml::AndroidFontConfig::load_system(control, stage)?;
        let raw = if let Some(api) = api {
            let mut enumerated = enumerate_system_fonts(api, control, stage)?;
            if let Some(ref config) = xml_config {
                xml::enrich_raw_fonts_with_xml(
                    &mut enumerated,
                    config,
                    xml::resolve_font_path,
                    control,
                    stage,
                )?;
            }
            enumerated
        } else {
            let Some(ref config) = xml_config else {
                return Err(Error::PlatformDiscoveryUnavailable { service: "Android" });
            };
            let enumerated =
                xml::raw_fonts_from_xml(config, xml::resolve_font_path, control, stage)?;
            if enumerated.is_empty() {
                return Err(Error::PlatformDiscoveryUnavailable { service: "Android" });
            }
            enumerated
        };
        let raw_snapshot: Arc<[RawAndroidFont]> = raw.into();
        let file_stamps = Arc::new(collect_file_stamps(&raw_snapshot, control, stage)?);
        Ok(Self {
            raw_snapshot,
            file_stamps,
            xml_config: xml_config.map(Arc::new),
            xml_stamps: xml_stamps.into(),
        })
    }

    fn matches(&self, other: &Self) -> bool {
        self.raw_snapshot == other.raw_snapshot
            && self.file_stamps == other.file_stamps
            && self.xml_stamps == other.xml_stamps
    }
}

struct AndroidSnapshot {
    inventory: Arc<AndroidInventory>,
    indexed: SingleFlightCache<IndexedAndroidCatalog>,
}

impl AndroidSnapshot {
    fn from_inventory(inventory: Arc<AndroidInventory>) -> Self {
        Self {
            inventory,
            indexed: SingleFlightCache::new(),
        }
    }
}

pub(super) struct Catalog {
    api: Option<&'static Api>,
    raw_snapshot: Arc<SingleFlightCache<AndroidSnapshot>>,
    baseline: OnceLock<Arc<AndroidInventory>>,
}

impl Catalog {
    pub(super) fn new() -> Result<Self, Error> {
        if let Some(api) = Api::get() {
            return Ok(Self {
                api: Some(api),
                raw_snapshot: Arc::new(SingleFlightCache::new()),
                baseline: OnceLock::new(),
            });
        }
        // API < 29 fallback: succeed when Android's `/system/etc/font_fallback.xml` or
        // `/system/etc/fonts.xml` parses usable font entries on disk.
        let inv = Arc::new(AndroidInventory::enumerate(
            None,
            &NoopCheckpoint,
            Stage::Admission,
        )?);
        let snap = Arc::new(AndroidSnapshot::from_inventory(Arc::clone(&inv)));
        Ok(Self {
            api: None,
            raw_snapshot: Arc::new(SingleFlightCache::from_ready(snap)),
            baseline: OnceLock::from(inv),
        })
    }

    fn current_baseline(&self) -> Option<Arc<AndroidInventory>> {
        self.raw_snapshot
            .get()
            .map(|snap| Arc::clone(&snap.inventory))
            .or_else(|| self.baseline.get().cloned())
    }

    /// Shares the immutable OS inventory snapshot across normal operations so consecutive
    /// `for_operation()` calls do not re-enumerate `ASystemFontIterator` or re-probe every
    /// system font file on disk.
    pub(super) fn for_operation(&self) -> Self {
        Self {
            api: self.api,
            raw_snapshot: Arc::clone(&self.raw_snapshot),
            baseline: self
                .current_baseline()
                .map(OnceLock::from)
                .unwrap_or_default(),
        }
    }

    /// Drops parsed face metadata while preserving the current inventory snapshot and its
    /// captured file stamps so subsequent `refresh()` calls still detect on-disk font changes.
    pub(super) fn invalidate_cached_faces(&self) -> Self {
        let prev = self.current_baseline();
        let raw_snapshot = match &prev {
            Some(inv) => Arc::new(SingleFlightCache::from_ready(Arc::new(
                AndroidSnapshot::from_inventory(Arc::clone(inv)),
            ))),
            None => Arc::new(SingleFlightCache::new()),
        };
        Self {
            api: self.api,
            raw_snapshot,
            baseline: prev.map(OnceLock::from).unwrap_or_default(),
        }
    }

    pub(super) fn trim_caches(&self, aggressive: bool) {
        if aggressive && let Some(snap) = self.raw_snapshot.get() {
            snap.indexed.clear();
        }
    }

    /// Clears the cached OS inventory snapshot so the next query re-enumerates `/data/fonts/files`
    /// and XML overlays cleanly while preserving `baseline` for subsequent `refresh()` detection.
    pub(super) fn refresh_family(&self) {
        if let Some(snap) = self.raw_snapshot.get() {
            let _ = self.baseline.set(Arc::clone(&snap.inventory));
        }
        self.raw_snapshot.clear();
    }

    /// Drops both the active raw inventory snapshot and parsed face metadata so the next query
    /// re-enumerates `ASystemFontIterator` cleanly, while preserving the prior inventory baseline
    /// so an immediate `refresh()` still detects OS font changes.
    pub(super) fn reset_for_invalidation(&self) -> Self {
        Self {
            api: self.api,
            raw_snapshot: Arc::new(SingleFlightCache::new()),
            baseline: self
                .current_baseline()
                .map(OnceLock::from)
                .unwrap_or_default(),
        }
    }

    pub(super) fn refresh(&self, control: &dyn Checkpoint) -> Result<(Self, bool), Error> {
        let fresh_inv = Arc::new(AndroidInventory::enumerate(
            self.api,
            control,
            Stage::Admission,
        )?);
        let local_baseline = self.baseline.get().cloned();
        if let Some(published) = self.raw_snapshot.get() {
            let published_changed = !published.inventory.matches(&fresh_inv);
            let baseline_changed = local_baseline
                .as_ref()
                .is_some_and(|prev| !prev.matches(&fresh_inv));
            if !published_changed && !baseline_changed {
                let _ = self.baseline.set(Arc::clone(&fresh_inv));
                return Ok((
                    Self {
                        api: self.api,
                        raw_snapshot: Arc::clone(&self.raw_snapshot),
                        baseline: OnceLock::from(fresh_inv),
                    },
                    false,
                ));
            }
            if !published_changed {
                // Shared `raw_snapshot` already reflects `fresh_inv` (e.g., populated by a forked
                // `for_operation()` child after `reset_for_invalidation()`), while this handle's
                // local baseline still points to an older inventory. Reuse the ready snapshot,
                // advance this handle's local baseline, and report `changed = true`.
                return Ok((
                    Self {
                        api: self.api,
                        raw_snapshot: Arc::clone(&self.raw_snapshot),
                        baseline: OnceLock::from(Arc::clone(&published.inventory)),
                    },
                    true,
                ));
            }
            let fresh_snap = Arc::new(AndroidSnapshot::from_inventory(Arc::clone(&fresh_inv)));
            return Ok((
                Self {
                    api: self.api,
                    raw_snapshot: Arc::new(SingleFlightCache::from_ready(fresh_snap)),
                    baseline: OnceLock::from(fresh_inv),
                },
                true,
            ));
        }
        // `raw_snapshot` is currently Empty or Building (for example on a cold catalog or after
        // `reset_for_invalidation()` even when a historical `baseline` is retained). Always publish
        // or isolate atomically via `try_set_ready` so a concurrent builder publishing an older
        // snapshot cannot overwrite or outlive this refresh.
        let historical_baseline = self.baseline.get().cloned();
        let fresh_snap = Arc::new(AndroidSnapshot::from_inventory(Arc::clone(&fresh_inv)));
        match self.raw_snapshot.try_set_ready(Arc::clone(&fresh_snap)) {
            crate::platform::cache::TrySetReady::Inserted => {
                let changed = historical_baseline
                    .as_ref()
                    .is_some_and(|prev| !prev.matches(&fresh_inv));
                let _ = self.baseline.set(Arc::clone(&fresh_inv));
                Ok((
                    Self {
                        api: self.api,
                        raw_snapshot: Arc::clone(&self.raw_snapshot),
                        baseline: OnceLock::from(fresh_inv),
                    },
                    changed,
                ))
            }
            crate::platform::cache::TrySetReady::AlreadyReady(existing)
                if existing.inventory.matches(&fresh_inv) =>
            {
                let changed = historical_baseline
                    .as_ref()
                    .is_some_and(|prev| !prev.matches(&fresh_inv));
                let _ = self.baseline.set(Arc::clone(&existing.inventory));
                Ok((
                    Self {
                        api: self.api,
                        raw_snapshot: Arc::clone(&self.raw_snapshot),
                        baseline: OnceLock::from(Arc::clone(&existing.inventory)),
                    },
                    changed,
                ))
            }
            crate::platform::cache::TrySetReady::AlreadyReady(_)
            | crate::platform::cache::TrySetReady::Building => {
                // A concurrent builder either published a different inventory or is still in flight
                // with an unknown inventory. Isolate the refreshed catalog onto `fresh_snap` and
                // report changed so `FontRegistry::refresh_platform` installs it.
                Ok((
                    Self {
                        api: self.api,
                        raw_snapshot: Arc::new(SingleFlightCache::from_ready(fresh_snap)),
                        baseline: OnceLock::from(fresh_inv),
                    },
                    true,
                ))
            }
        }
    }

    fn snapshot(
        &self,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Arc<AndroidSnapshot>, Error> {
        let snap = self
            .raw_snapshot
            .get_or_try_init(Some(control), stage, || {
                let inv = Arc::new(AndroidInventory::enumerate(self.api, control, stage)?);
                Ok(AndroidSnapshot::from_inventory(inv))
            })?;
        let _ = self.baseline.set(Arc::clone(&snap.inventory));
        Ok(snap)
    }

    fn indexed(
        &self,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Arc<IndexedAndroidCatalog>, Error> {
        let snapshot = self.snapshot(control, stage)?;
        let catalog = snapshot.indexed.get_or_try_init(Some(control), stage, || {
            let mut bytes = preflight_bytes.get();
            let result = index_raw_fonts(
                &snapshot.inventory.raw_snapshot,
                &snapshot.inventory.file_stamps,
                snapshot.inventory.xml_config.clone(),
                limits,
                &mut bytes,
                control,
                stage,
            );
            preflight_bytes.set(bytes);
            result
        })?;
        check_limit(
            ResourceKind::MetadataBytes,
            catalog.metadata_bytes,
            limits.max_metadata_bytes,
        )?;
        Ok(catalog)
    }

    pub(super) fn family_candidates(
        &self,
        query: &FamilyQuery,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        lazy: bool,
        control: &dyn Checkpoint,
    ) -> Result<(Vec<FamilyFace>, usize), Error> {
        let catalog = self.indexed(limits, preflight_bytes, control, Stage::Query)?;
        let (indices, alias_weight) = resolve_android_family_indices(&catalog, &query.name);
        let Some(indices) = indices else {
            return Ok((Vec::new(), catalog.metadata_bytes));
        };
        let effective_weight = match alias_weight {
            Some(weight) if query.weight == Weight::NORMAL => weight,
            _ => query.weight,
        };
        let mut matched: Vec<&IndexedAndroidFace> =
            indices.iter().map(|&idx| &catalog.faces[idx]).collect();
        sort_android_faces(
            &mut matched,
            effective_weight,
            query.stretch,
            query.style,
            &query.preferred_axes,
        );
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        for face in matched {
            control.check(Stage::Query)?;
            let var_key = xml::canonical_variation_key(&face.variations);
            if seen.insert((face.path.clone(), face.index, var_key)) {
                let mut physical = face.to_platform_face_for_family();
                physical.location_metadata = lazy.then(|| face.location_metadata());
                candidates.push(FamilyFace {
                    candidate: physical.into_file(face.path.clone()),
                });
            }
        }
        Ok((candidates, catalog.metadata_bytes))
    }

    pub(super) fn post_script_candidates(
        &self,
        post_script_name: &str,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        lazy: bool,
        control: &dyn Checkpoint,
    ) -> Result<(Vec<FamilyFace>, usize), Error> {
        if post_script_name.is_empty() {
            return Ok((Vec::new(), 0));
        }
        let catalog = self.indexed(limits, preflight_bytes, control, Stage::Query)?;
        let Some(indices) = catalog.post_script_index.get(post_script_name) else {
            return Ok((Vec::new(), catalog.metadata_bytes));
        };
        let mut candidates = Vec::with_capacity(indices.len());
        for &idx in indices {
            control.check(Stage::Query)?;
            let face = &catalog.faces[idx];
            let mut physical = face.to_platform_face_for_post_script(post_script_name);
            physical.location_metadata = lazy.then(|| face.location_metadata());
            candidates.push(FamilyFace {
                candidate: physical.into_file(face.path.clone()),
            });
        }
        Ok((candidates, catalog.metadata_bytes))
    }

    pub(super) fn family_face_infos(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, Error> {
        let cell = Cell::new(*preflight_bytes);
        let catalog = self.indexed(limits, &cell, control, Stage::Query);
        *preflight_bytes = cell.get();
        let catalog = catalog?;
        let (Some(indices), _) = resolve_android_family_indices(&catalog, family) else {
            return Ok(Vec::new());
        };
        let mut infos = Vec::with_capacity(indices.len());
        let mut info_bytes = 0usize;
        for &idx in indices {
            control.check(Stage::Query)?;
            let info = catalog.faces[idx].to_face_info();
            info_bytes = info_bytes.saturating_add(info.owned_metadata_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                info_bytes,
                limits.max_metadata_bytes,
            )?;
            infos.push(info);
        }
        Ok(infos)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fallback<T>(
        &self,
        lazy: bool,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        hant_region: Option<&str>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_, T>,
    ) -> Result<Option<T>, Error> {
        control.check(Stage::Fallback)?;
        let catalog = self.indexed(limits, preflight_bytes, control, Stage::Fallback)?;
        let (weight, stretch, style) = request.style(base);
        let wanted_fallback_for = match requested_generic(request.font) {
            Some(GenericFamily::Serif) => Some("serif"),
            Some(GenericFamily::Monospace) => Some("monospace"),
            Some(GenericFamily::Cursive) => Some("cursive"),
            Some(GenericFamily::Fantasy) => Some("fantasy"),
            _ => None,
        };
        let mut ordered: Vec<(usize, &IndexedAndroidFace)> =
            catalog.faces.iter().enumerate().collect();
        ordered.sort_unstable_by_key(|&(orig_idx, face)| {
            let lang_rank =
                locale_match_rank(request.language, face.locale.as_deref(), hant_region);
            let fallback_for_rank = match (wanted_fallback_for, face.fallback_for.as_deref()) {
                (Some(wanted), Some(actual)) if actual.eq_ignore_ascii_case(wanted) => 0u8,
                (Some(_), None) => 1u8,
                (Some(_), Some(_)) => 2u8,
                (None, None) => 0u8,
                (None, Some(_)) => 1u8,
            };
            (
                lang_rank,
                fallback_for_rank,
                style_rank(
                    f32::from(weight.0),
                    css_width(stretch),
                    style,
                    f32::from(face.weight.0),
                    css_width(face.stretch),
                    face.style,
                ),
                face.xml_priority.unwrap_or(usize::MAX),
                orig_idx,
            )
        });
        for (_, face) in ordered {
            control.check(Stage::Fallback)?;
            let mut physical = face.to_platform_face();
            physical.location_metadata = lazy.then(|| face.location_metadata());
            if let Some(selected) = accept(physical.into_file(face.path.clone()))? {
                return Ok(Some(selected));
            }
        }
        Ok(None)
    }
}

fn resolve_android_family_indices<'a>(
    catalog: &'a IndexedAndroidCatalog,
    family: &str,
) -> (Option<&'a [usize]>, Option<Weight>) {
    let key = UniCase::new(family.to_owned());
    if let Some(indices) = catalog.family_index.get(&key) {
        return (Some(indices.as_slice()), None);
    }
    if let Some(ref config) = catalog.xml_config
        && let Some((target, alias_weight)) = config.resolve_alias(family)
    {
        if let Some(indices) = catalog.family_index.get(&UniCase::new(target.to_owned())) {
            return (Some(indices.as_slice()), alias_weight);
        }
        if let Some(norm_target) = normalize_family_lookup_key(target)
            && let Some(indices) = catalog.normalized_family_index.get(&norm_target)
        {
            return (Some(indices.as_slice()), alias_weight);
        }
    }
    if let Some(norm_key) = normalize_family_lookup_key(family)
        && let Some(indices) = catalog.normalized_family_index.get(&norm_key)
    {
        return (Some(indices.as_slice()), None);
    }
    (None, None)
}

fn collect_file_stamps(
    raw: &[RawAndroidFont],
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<HashMap<PathBuf, FileStampProbe>, Error> {
    let mut stamps = HashMap::new();
    for (idx, entry) in raw.iter().enumerate() {
        if idx % 16 == 0 {
            control.check(stage)?;
        }
        stamps
            .entry(entry.path.clone())
            .or_insert_with(|| FileStamp::probe(&entry.path));
    }
    Ok(stamps)
}

fn sort_android_faces(
    faces: &mut [&IndexedAndroidFace],
    weight: Weight,
    stretch: Stretch,
    style: Style,
    preferred_axes: &[[u8; 4]],
) {
    let requested_weight = f32::from(weight.0);
    let requested_width = css_width(stretch);
    faces.sort_by_key(|face| {
        let base = style_rank(
            requested_weight,
            requested_width,
            style,
            f32::from(face.weight.0),
            css_width(face.stretch),
            face.style,
        );
        if preferred_axes.is_empty() {
            (false, 0usize, base)
        } else {
            let missing = missing_preferred_axes(preferred_axes, &face.variation_axes);
            (base.2 > 0, missing, base)
        }
    });
}

fn enumerate_system_fonts(
    api: &'static Api,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Vec<RawAndroidFont>, Error> {
    control.check(stage)?;
    // SAFETY: `ASystemFontIterator_open` returns an owned iterator or NULL.
    let iterator = unsafe { (api.open_iterator)() };
    if iterator.is_null() {
        return Err(Error::PlatformDiscoveryUnavailable { service: "Android" });
    }
    struct IteratorGuard<'a> {
        api: &'a Api,
        raw: *mut ASystemFontIterator,
    }
    impl Drop for IteratorGuard<'_> {
        fn drop(&mut self) {
            // SAFETY: The iterator handle was returned by `ASystemFontIterator_open`.
            unsafe { (self.api.close_iterator)(self.raw) };
        }
    }
    let _guard = IteratorGuard { api, raw: iterator };
    let mut fonts = Vec::new();
    const MAX_SYSTEM_FONTS: usize = 16_384;
    while fonts.len() < MAX_SYSTEM_FONTS {
        control.check(stage)?;
        // SAFETY: `iterator` is live; returns owned `AFont*` or NULL at end.
        let font = unsafe { (api.next_font)(iterator) };
        if font.is_null() {
            break;
        }
        struct FontGuard<'a> {
            api: &'a Api,
            raw: *mut AFont,
        }
        impl Drop for FontGuard<'_> {
            fn drop(&mut self) {
                // SAFETY: The font handle was returned by `ASystemFontIterator_next`.
                unsafe { (self.api.close_font)(self.raw) };
            }
        }
        let _font_guard = FontGuard { api, raw: font };
        // SAFETY: `font` is live; returned C strings stay valid until `AFont_close`.
        let path_ptr = unsafe { (api.font_file_path)(font) };
        if path_ptr.is_null() {
            continue;
        }
        // SAFETY: NDK guarantees NUL-terminated UTF-8 path while `font` is live.
        let Ok(path_str) = unsafe { CStr::from_ptr(path_ptr) }.to_str() else {
            continue;
        };
        if path_str.is_empty() {
            continue;
        }
        // SAFETY: `font` is live.
        let raw_weight = unsafe { (api.font_weight)(font) };
        let is_italic = unsafe { (api.font_is_italic)(font) };
        let index = u32::try_from(unsafe { (api.font_collection_index)(font) }).unwrap_or(0);
        let locale_ptr = unsafe { (api.font_locale)(font) };
        let locale = (!locale_ptr.is_null())
            .then(|| unsafe { CStr::from_ptr(locale_ptr) }.to_str().ok())
            .flatten()
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let axis_count = unsafe { (api.font_axis_count)(font) }.min(256);
        let mut variations = Vec::with_capacity(axis_count);
        for axis in 0..axis_count {
            let tag = unsafe { (api.font_axis_tag)(font, axis as u32) }.to_be_bytes();
            let value = unsafe { (api.font_axis_value)(font, axis as u32) };
            if value.is_finite() {
                variations.push(Variation::new(tag, value));
            }
        }
        fonts.push(RawAndroidFont {
            path: PathBuf::from(path_str),
            index,
            weight: Weight(raw_weight.clamp(1, 1000)),
            style: if is_italic {
                Style::Italic
            } else {
                Style::Normal
            },
            locale,
            variations,
            xml_families: Vec::new(),
            fallback_for: None,
            xml_priority: None,
        });
    }
    Ok(fonts)
}

fn index_raw_fonts(
    raw: &[RawAndroidFont],
    file_stamps: &HashMap<PathBuf, FileStampProbe>,
    xml_config: Option<Arc<xml::AndroidFontConfig>>,
    limits: &FontLimits,
    scan_bytes: &mut usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<IndexedAndroidCatalog, Error> {
    // Group raw entries by physical path so multi-face TTC collections are opened once,
    // while placing probed results back in exact NDK enumeration order.
    let mut by_path: HashMap<&PathBuf, Vec<usize>> = HashMap::new();
    let mut path_order: Vec<&PathBuf> = Vec::new();
    for (pos, entry) in raw.iter().enumerate() {
        by_path
            .entry(&entry.path)
            .or_insert_with(|| {
                path_order.push(&entry.path);
                Vec::new()
            })
            .push(pos);
    }

    let mut slots: Vec<Option<IndexedAndroidFace>> = vec![None; raw.len()];
    let mut metadata_bytes = 0usize;
    for path in path_order {
        control.check(stage)?;
        let expected_probe = file_stamps
            .get(path)
            .copied()
            .unwrap_or(FileStampProbe::Other);
        let expected_stamp = expected_probe.stamp();
        let mut opened = match OpenPlatformFont::new(path, control) {
            Ok(opened) => opened,
            Err(error) if is_skippable_android_probe_error(&error) => {
                // Distinguish a stably unreadable OEM font (stat-able with unchanged stamp, yet
                // `PermissionDenied` on open, which must be skipped so healthy fonts stay usable)
                // from a file that actually disappeared or changed mid-indexing.
                if FileStamp::probe(path).indicates_change_from(expected_probe) {
                    return Err(crate::error::source_changed(
                        path,
                        "Android system font disappeared or changed while indexing",
                    ));
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        let Some(expected) = expected_stamp else {
            return Err(crate::error::source_changed(
                path,
                "Android system font appeared after inventory snapshot",
            ));
        };
        if FileStamp::of_file(&opened.file) != Some(expected) {
            return Err(crate::error::source_changed(
                path,
                "Android system font changed before indexing",
            ));
        }
        let positions = &by_path[path];
        for &pos in positions {
            control.check(stage)?;
            if let Some(mut face) = probe_android_face_in_file(
                &mut opened,
                &raw[pos],
                limits,
                scan_bytes,
                &mut metadata_bytes,
                control,
                stage,
            )? {
                face.file_stamp = Some(expected);
                slots[pos] = Some(face);
            }
        }
        if FileStamp::probe(path).indicates_change_from(FileStampProbe::Present(expected)) {
            return Err(crate::error::source_changed(
                path,
                "Android system font changed while indexing",
            ));
        }
    }

    let faces: Vec<IndexedAndroidFace> = slots.into_iter().flatten().collect();
    let mut family_index: HashMap<UniCase<String>, Vec<usize>> = HashMap::new();
    let mut normalized_family_index: HashMap<UniCase<String>, Vec<usize>> = HashMap::new();
    let mut post_script_index: HashMap<String, Vec<usize>> = HashMap::new();
    for (face_idx, face) in faces.iter().enumerate() {
        control.check(stage)?;
        for name in std::iter::once(face.family.as_str())
            .chain(face.other_families.iter().map(String::as_str))
        {
            if name.is_empty() {
                continue;
            }
            let key = UniCase::new(name.to_owned());
            let is_new = !family_index.contains_key(&key);
            let push_pos = family_index
                .get(&key)
                .is_none_or(|positions| positions.last().copied() != Some(face_idx));
            let mut added = if is_new {
                size_of::<UniCase<String>>()
                    .saturating_add(size_of::<Vec<usize>>())
                    .saturating_add(name.len())
            } else {
                0
            };
            if push_pos {
                added = added.saturating_add(size_of::<usize>());
            }
            if added > 0 {
                metadata_bytes = metadata_bytes.saturating_add(added);
                check_limit(
                    ResourceKind::MetadataBytes,
                    metadata_bytes,
                    limits.max_metadata_bytes,
                )?;
            }
            let positions = family_index.entry(key).or_default();
            if push_pos {
                positions.push(face_idx);
            }

            if let Some(norm_key) = normalize_family_lookup_key(name) {
                let norm_new = !normalized_family_index.contains_key(&norm_key);
                let norm_push = normalized_family_index
                    .get(&norm_key)
                    .is_none_or(|positions| positions.last().copied() != Some(face_idx));
                let mut norm_added = if norm_new {
                    size_of::<UniCase<String>>()
                        .saturating_add(size_of::<Vec<usize>>())
                        .saturating_add(norm_key.as_ref().len())
                } else {
                    0
                };
                if norm_push {
                    norm_added = norm_added.saturating_add(size_of::<usize>());
                }
                if norm_added > 0 {
                    metadata_bytes = metadata_bytes.saturating_add(norm_added);
                    check_limit(
                        ResourceKind::MetadataBytes,
                        metadata_bytes,
                        limits.max_metadata_bytes,
                    )?;
                }
                let norm_positions = normalized_family_index.entry(norm_key).or_default();
                if norm_push {
                    norm_positions.push(face_idx);
                }
            }
        }
        for ps_name in &face.all_post_script_names {
            if ps_name.is_empty() {
                continue;
            }
            let is_new = !post_script_index.contains_key(ps_name);
            let push_pos = post_script_index
                .get(ps_name)
                .is_none_or(|positions| positions.last().copied() != Some(face_idx));
            let mut added = if is_new {
                size_of::<String>()
                    .saturating_add(size_of::<Vec<usize>>())
                    .saturating_add(ps_name.len())
            } else {
                0
            };
            if push_pos {
                added = added.saturating_add(size_of::<usize>());
            }
            if added > 0 {
                metadata_bytes = metadata_bytes.saturating_add(added);
                check_limit(
                    ResourceKind::MetadataBytes,
                    metadata_bytes,
                    limits.max_metadata_bytes,
                )?;
            }
            let positions = post_script_index.entry(ps_name.clone()).or_default();
            if push_pos {
                positions.push(face_idx);
            }
        }
    }

    Ok(IndexedAndroidCatalog {
        faces: faces.into(),
        family_index,
        normalized_family_index,
        post_script_index,
        xml_config,
        metadata_bytes,
    })
}

fn is_skippable_android_probe_error(error: &Error) -> bool {
    match error {
        Error::Source { .. } => true,
        Error::Io { source, .. } => matches!(
            source.kind(),
            std::io::ErrorKind::NotFound
                | std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::NotADirectory
                | std::io::ErrorKind::InvalidInput
        ),
        _ => false,
    }
}

fn probe_android_face_in_file(
    opened: &mut OpenPlatformFont<'_>,
    entry: &RawAndroidFont,
    limits: &FontLimits,
    scan_bytes: &mut usize,
    metadata_bytes: &mut usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Option<IndexedAndroidFace>, Error> {
    let start_metadata_bytes = *metadata_bytes;
    let mut probe = Probe::new(opened, limits, scan_bytes);
    let Some(directory) = (match probe.directory(entry.index) {
        Ok(directory) => directory,
        Err(error) if is_skippable_android_probe_error(&error) => return Ok(None),
        Err(error) => return Err(error),
    }) else {
        return Ok(None);
    };
    let Some(name_bytes) = (match probe.table(&directory, b"name", limits.max_metadata_bytes) {
        Ok(bytes) => bytes,
        Err(error) if is_skippable_android_probe_error(&error) => return Ok(None),
        Err(error) => return Err(error),
    }) else {
        return Ok(None);
    };
    let Some(records) = Records::parse(&name_bytes) else {
        return Ok(None);
    };
    let family = records
        .find_name(name_id::TYPOGRAPHIC_FAMILY, true, |_| true)
        .or_else(|| records.find_name(name_id::FAMILY, true, |_| true));
    let Some(family) = family else {
        return Ok(None);
    };
    let mut families = crate::names::read(
        &name_bytes,
        start_metadata_bytes,
        limits.max_metadata_bytes,
        control,
        stage,
    )?
    .0;
    if families.is_empty() {
        families.push(LocalizedFamilyName {
            name: family.clone(),
            language: None,
            kind: FamilyNameKind::Legacy,
        });
    }
    let mut transient_bytes = start_metadata_bytes;
    let mut all_families =
        records.all_family_names(&mut transient_bytes, limits.max_metadata_bytes)?;
    for xml_family in &entry.xml_families {
        if !xml_family.is_empty()
            && !unicase::eq(xml_family.as_str(), family.as_str())
            && !all_families
                .iter()
                .any(|existing| unicase::eq(existing.as_str(), xml_family.as_str()))
        {
            all_families.push(xml_family.clone());
        }
    }
    all_families.retain(|name| !unicase::eq(name, &family));
    all_families.shrink_to_fit();
    let other_families = all_families;
    let all_post_script_names = records.all_post_script_names(
        &mut transient_bytes,
        limits.max_metadata_bytes,
        control,
        stage,
    )?;
    let post_script_name = all_post_script_names.first().cloned();
    // Read lightweight header prefixes so OS/2, post, and head drive weight/width/style,
    // monospaced detection, and classification without loading glyph outlines.
    let head_bytes = match probe.prefix(&directory, b"head", 54) {
        Ok(bytes) => bytes,
        Err(error) if is_skippable_android_probe_error(&error) => None,
        Err(error) => return Err(error),
    };
    let post_bytes = match probe.prefix(&directory, b"post", 32) {
        Ok(bytes) => bytes,
        Err(error) if is_skippable_android_probe_error(&error) => None,
        Err(error) => return Err(error),
    };
    let post_header = post_bytes.as_deref().and_then(sfnt::parse_post_header);
    let post_italic = post_header.is_some_and(|(italic_angle, _)| italic_angle != 0.0);
    let monospaced = post_header.is_some_and(|(_, mono)| mono);
    // Read up to 100 bytes so OS/2 versions 0 through 5 all parse cleanly (preserving usWidthClass).
    let os2_bytes = match probe.prefix(&directory, b"OS/2", 100) {
        Ok(bytes) => bytes,
        Err(error) if is_skippable_android_probe_error(&error) => None,
        Err(error) => return Err(error),
    };
    let classification = crate::coverage::classify_lightweight(
        head_bytes.as_deref(),
        os2_bytes.as_deref(),
        monospaced,
    );
    let os2 = os2_bytes.as_deref().and_then(sfnt::parse_os2);
    let weight = if entry.weight.0 != 0 {
        entry.weight
    } else {
        os2.map(|table| table.weight)
            .filter(|weight| weight.0 != 0)
            .unwrap_or(Weight::NORMAL)
    };
    let stretch = entry
        .variations
        .iter()
        .rev()
        .find(|axis| axis.tag == *b"wdth" && axis.value.is_finite())
        .map(|axis| stretch_from_percentage(axis.value))
        .unwrap_or_else(|| os2.map_or(Stretch::Normal, |table| table.width));
    let mut style = if entry.style != Style::Normal {
        entry.style
    } else {
        os2.map_or(Style::Normal, |table| table.style)
    };
    if style == Style::Normal && post_italic {
        style = Style::Italic;
    }
    let fvar_bytes = match probe.table(&directory, b"fvar", MAX_FVAR_TABLE_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if is_skippable_android_probe_error(&error) => None,
        Err(error) => return Err(error),
    };
    let variation_axes = fvar_bytes
        .as_deref()
        .and_then(FvarTable::parse)
        .map(crate::face::parse_fvar_table_axes)
        .unwrap_or_default();
    let face = IndexedAndroidFace {
        path: entry.path.clone(),
        index: entry.index,
        file_stamp: None,
        family,
        families,
        other_families,
        post_script_name,
        all_post_script_names,
        weight,
        stretch,
        style,
        monospaced,
        classification,
        color_tables: directory.color_tables(),
        locale: entry.locale.clone(),
        variations: entry.variations.clone(),
        variation_axes,
        fallback_for: entry.fallback_for.clone(),
        xml_priority: entry.xml_priority,
    };
    *metadata_bytes = start_metadata_bytes.saturating_add(face.owned_metadata_bytes());
    check_limit(
        ResourceKind::MetadataBytes,
        *metadata_bytes,
        limits.max_metadata_bytes,
    )?;
    Ok(Some(face))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_platform_face_drops_other_families_without_retaining_spare_capacity() {
        let indexed = IndexedAndroidFace {
            path: PathBuf::from("/system/fonts/MultiAlias.ttf"),
            index: 0,
            file_stamp: None,
            family: "PrimaryFam".to_owned(),
            families: vec![LocalizedFamilyName {
                name: "PrimaryFam".to_owned(),
                language: Some("en".to_owned()),
                kind: FamilyNameKind::Typographic,
            }],
            other_families: (0..32).map(|i| format!("LocalizedAlias_{i}")).collect(),
            post_script_name: Some("PrimaryFam-Regular".to_owned()),
            all_post_script_names: vec!["PrimaryFam-Regular".to_owned()],
            weight: Weight::NORMAL,
            stretch: Stretch::Normal,
            style: Style::Normal,
            monospaced: false,
            classification: FontClassification::Unclassified,
            color_tables: crate::ColorTableFlags::default(),
            locale: Some("en-US".to_owned()),
            variations: Vec::new(),
            variation_axes: Vec::new(),
            fallback_for: None,
            xml_priority: None,
        };

        let family_face = indexed.to_platform_face_for_family();
        assert_eq!(family_face.family, "PrimaryFam");
        assert!(family_face.other_families.is_empty());
        assert_eq!(family_face.other_families.capacity(), 0);
        assert_eq!(
            family_face.metadata_bytes(),
            "PrimaryFam".len() + "PrimaryFam-Regular".len()
        );
    }

    #[test]
    fn family_platform_face_validates_for_xml_alias_and_normalized_queries() {
        use crate::test_font::{TempDir, font};
        use crate::{CatalogBuilder, FontSource};

        let dir = TempDir::new();
        let path = dir.path().join("MiSans.ttf");
        let bytes = font("Xiaomi Sans", 400, &[('A', 1)]);
        std::fs::write(&path, &bytes).unwrap();

        let xml_bytes = br#"<familyset>
            <family name="sans-serif">
                <font weight="400" style="normal">MiSans.ttf</font>
            </family>
            <alias name="mi-sans" to="sans-serif" />
        </familyset>"#;
        let xml_config = Arc::new(
            xml::AndroidFontConfig::parse_bytes(xml_bytes, &NoopCheckpoint, Stage::Admission)
                .unwrap(),
        );
        let raw = vec![RawAndroidFont {
            path: path.clone(),
            index: 0,
            weight: Weight::NORMAL,
            style: Style::Normal,
            locale: None,
            variations: Vec::new(),
            xml_families: vec!["sans-serif".to_owned()],
            fallback_for: None,
            xml_priority: Some(0),
        }];
        let stamps = collect_file_stamps(&raw, &NoopCheckpoint, Stage::Query).unwrap();
        let mut scan_bytes = 0;
        let indexed = index_raw_fonts(
            &raw,
            &stamps,
            Some(xml_config),
            &FontLimits::default(),
            &mut scan_bytes,
            &NoopCheckpoint,
            Stage::Query,
        )
        .unwrap();

        let resolved = CatalogBuilder::new()
            .with_source(FontSource::Bytes(bytes))
            .build(&NoopCheckpoint)
            .unwrap()
            .initial_faces()[0]
            .clone();

        for query_name in ["sans-serif", "mi-sans", "XiaomiSans", "Xiaomi Sans"] {
            let (indices, _) = resolve_android_family_indices(&indexed, query_name);
            let indices = indices.unwrap_or_else(|| panic!("expected match for {query_name}"));
            let face = &indexed.faces[indices[0]];
            let platform_face = face.to_platform_face_for_family();
            assert_eq!(platform_face.family, "Xiaomi Sans");
            assert!(platform_face.other_families.is_empty());
            assert_eq!(platform_face.other_families.capacity(), 0);
            platform_face
                .validate(&resolved, &path)
                .unwrap_or_else(|err| panic!("validate failed for {query_name}: {err}"));
        }
    }

    #[test]
    fn probe_android_face_reads_post_32_bytes_wdth_stretch_and_unspecified_xml_weight() {
        use crate::test_font::{TempDir, put_u32, sfnt, tables};

        let dir = TempDir::new();
        let path_with_os2 = dir.path().join("MonoItalicBold.ttf");
        let mut font_tables = tables("ProbeMono", 700, &[('A', 1)]);
        for (tag, data) in &mut font_tables {
            if tag == b"post" {
                // italicAngle = -12.0 (16.16 fixed), isFixedPitch = 1
                put_u32(data, 4, (-12_i32 << 16) as u32);
                put_u32(data, 12, 1);
            }
        }
        std::fs::write(&path_with_os2, sfnt(&font_tables)).unwrap();

        let path_no_os2 = dir.path().join("NoOs2.ttf");
        let no_os2_tables: Vec<_> = tables("NoOs2Fam", 700, &[('A', 1)])
            .into_iter()
            .filter(|(tag, _)| tag != b"OS/2")
            .collect();
        std::fs::write(&path_no_os2, sfnt(&no_os2_tables)).unwrap();

        let limits = FontLimits::default();
        let entry_with_os2 = RawAndroidFont {
            path: path_with_os2.clone(),
            index: 0,
            weight: Weight(0),
            style: Style::Normal,
            locale: None,
            variations: vec![Variation::new(*b"wdth", 75.0)],
            xml_families: Vec::new(),
            fallback_for: None,
            xml_priority: None,
        };
        let mut opened = OpenPlatformFont::new(&path_with_os2, &NoopCheckpoint).unwrap();
        let mut scan_bytes = 0;
        let mut meta_bytes = 0;
        let probed = probe_android_face_in_file(
            &mut opened,
            &entry_with_os2,
            &limits,
            &mut scan_bytes,
            &mut meta_bytes,
            &NoopCheckpoint,
            Stage::Query,
        )
        .unwrap()
        .expect("probed face");
        assert!(probed.monospaced);
        assert_eq!(probed.style, Style::Italic);
        assert_eq!(probed.stretch, Stretch::Condensed);
        assert_eq!(probed.weight, Weight::BOLD);

        let entry_no_os2 = RawAndroidFont {
            path: path_no_os2.clone(),
            index: 0,
            weight: Weight(0),
            style: Style::Normal,
            locale: None,
            variations: Vec::new(),
            xml_families: Vec::new(),
            fallback_for: None,
            xml_priority: None,
        };
        let mut opened_no_os2 = OpenPlatformFont::new(&path_no_os2, &NoopCheckpoint).unwrap();
        let probed_no_os2 = probe_android_face_in_file(
            &mut opened_no_os2,
            &entry_no_os2,
            &limits,
            &mut scan_bytes,
            &mut meta_bytes,
            &NoopCheckpoint,
            Stage::Query,
        )
        .unwrap()
        .expect("probed face without OS/2");
        assert_eq!(probed_no_os2.weight, Weight::NORMAL);
    }
}
