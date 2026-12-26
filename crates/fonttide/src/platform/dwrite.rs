//! DirectWrite family matching and cluster fallback over local physical font faces.

use crate::budget::{FontLimits, ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::coverage::{allows_font_tables, cluster};
use crate::error::Error as FontError;
use crate::face::{
    FaceMetadata, FamilyNameKind, FontStretch as Stretch, FontStyle as Style, FontWeight as Weight,
    LocalizedFamilyName, Variation as FontVariation,
};
use crate::names::Records;
use crate::platform::{
    AcceptFallback, AvailablePlatformFace, DwriteFileIdentity, FaceAvailability, FamilyFace,
    FamilyQuery, MAX_FVAR_TABLE_BYTES, PlatformFace, PlatformFaceInfo,
    cache::{CanonicalPathCache, NegativeFamilyCache, SingleFlightCache, ascii_or_exact_key},
    css_width, family_names, ranked_axis_faces, requested_generic, stretch_from_percentage,
};
use crate::preset::DisplayDensity;
use crate::query::{FamilyName, GlyphFallback, missing_preferred_axes, style_rank};
use crate::sfnt::{self, FvarTable, name_id};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsString, c_void},
    ops::Range,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex, OnceLock},
};
use unicase::UniCase;
use windows::Win32::Foundation::{
    DWRITE_E_FILEFORMAT, DWRITE_E_NOFONT, DWRITE_E_UNSUPPORTEDOPERATION, E_NOINTERFACE, E_NOTIMPL,
    E_POINTER,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_E_REMOTEFONT, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_ITALIC,
    DWRITE_FONT_AXIS_TAG_SLANT, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_TAG_WIDTH,
    DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_FACE_TYPE_CFF, DWRITE_FONT_FACE_TYPE_OPENTYPE_COLLECTION,
    DWRITE_FONT_FACE_TYPE_TRUETYPE, DWRITE_FONT_PROPERTY, DWRITE_FONT_PROPERTY_ID,
    DWRITE_FONT_PROPERTY_ID_FAMILY_NAME, DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
    DWRITE_FONT_PROPERTY_ID_TYPOGRAPHIC_FAMILY_NAME,
    DWRITE_FONT_PROPERTY_ID_WEIGHT_STRETCH_STYLE_FAMILY_NAME,
    DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME, DWRITE_FONT_STRETCH, DWRITE_FONT_STYLE,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STYLE_OBLIQUE,
    DWRITE_FONT_WEIGHT, DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME, DWRITE_LOCALITY_LOCAL,
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT,
    DWRITE_READING_DIRECTION_RIGHT_TO_LEFT, DWriteCreateFactory, IDWriteFactory, IDWriteFactory2,
    IDWriteFactory3, IDWriteFactory6, IDWriteFont, IDWriteFont3, IDWriteFontCollection,
    IDWriteFontCollection1, IDWriteFontFace, IDWriteFontFace2, IDWriteFontFace5,
    IDWriteFontFaceReference1, IDWriteFontFallback, IDWriteFontFallback1, IDWriteFontFamily1,
    IDWriteFontFamily2, IDWriteFontSet, IDWriteLocalFontFileLoader, IDWriteLocalizedStrings,
    IDWriteNumberSubstitution, IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
};
use windows_core::{Error as WinError, Interface, OutRef, PCWSTR, Result as WinResult, implement};

#[derive(Clone)]
struct FallbackHandles {
    fallback: IDWriteFontFallback,
    modern: Option<IDWriteFontFallback1>,
}

struct BoundedAliasIndex {
    aliases: HashMap<UniCase<String>, Vec<u32>>,
    metadata_bytes: usize,
}

/// Immutable DirectWrite font collection paired with its in-memory `IDWriteFontSet`, legacy
/// localized alias index fallback, confirmed negative family misses, bounded canonical path cache,
/// and lazily acquired system fallback handles.
///
/// Binding `font_set`, `fallback`, `localized_aliases`, `missing_families`, and `canonical_paths`
/// to the exact `IDWriteFontCollection` identity and inventory keeps handles strictly
/// generation-aligned whenever OS fonts are installed or removed between operations.
struct CollectionSnapshot {
    collection: IDWriteFontCollection,
    /// Synchronized `GetSystemFontCollection(..., true)` COM wrapper cached once confirmed
    /// identical to `collection` via `collection_inventory_fingerprint`, so subsequent
    /// `refresh()` calls hit O(1) COM identity without re-scanning or wiping snapshot caches.
    synchronized_collection: OnceLock<IDWriteFontCollection>,
    font_set: Option<IDWriteFontSet>,
    family_count: u32,
    fallback: Mutex<Option<FallbackHandles>>,
    localized_aliases: SingleFlightCache<BoundedAliasIndex>,
    /// Confirmed misses from the zero-cost in-memory `IDWriteFontSet` index (0 metadata bytes).
    font_set_missing_families: Mutex<NegativeFamilyCache<String>>,
    /// Confirmed misses from the legacy `BoundedAliasIndex` scan (bounded by `metadata_bytes`).
    legacy_missing_families: Mutex<NegativeFamilyCache<String>>,
    canonical_paths: Mutex<CanonicalPathCache>,
    #[cfg(test)]
    font_set_disabled: AtomicBool,
    #[cfg(test)]
    canonicalize_calls: AtomicUsize,
    #[cfg(test)]
    fingerprint_checks: AtomicUsize,
}

impl CollectionSnapshot {
    fn new(collection: IDWriteFontCollection, fallback: Option<FallbackHandles>) -> Self {
        // SAFETY: `collection` is a live immutable COM interface.
        let family_count = unsafe { collection.GetFontFamilyCount() };
        let font_set = collection
            .cast::<IDWriteFontCollection1>()
            .ok()
            .and_then(|col1| unsafe { col1.GetFontSet().ok() });
        Self {
            collection,
            synchronized_collection: OnceLock::new(),
            font_set,
            family_count,
            fallback: Mutex::new(fallback),
            localized_aliases: SingleFlightCache::new(),
            font_set_missing_families: Mutex::new(NegativeFamilyCache::default()),
            legacy_missing_families: Mutex::new(NegativeFamilyCache::default()),
            canonical_paths: Mutex::new(CanonicalPathCache::default()),
            #[cfg(test)]
            font_set_disabled: AtomicBool::new(false),
            #[cfg(test)]
            canonicalize_calls: AtomicUsize::new(0),
            #[cfg(test)]
            fingerprint_checks: AtomicUsize::new(0),
        }
    }

    fn active_font_set(&self) -> Option<&IDWriteFontSet> {
        #[cfg(test)]
        if self.font_set_disabled.load(Ordering::SeqCst) {
            return None;
        }
        self.font_set.as_ref()
    }

    fn matches(
        &self,
        other: &IDWriteFontCollection,
        control: Option<&dyn Checkpoint>,
    ) -> Result<bool, FontError> {
        if let Some(control) = control {
            control.check(Stage::Admission)?;
        }
        // SAFETY: Both COM interfaces are live immutable font collections.
        let other_count = unsafe { other.GetFontFamilyCount() };
        if self.family_count != other_count {
            return Ok(false);
        }
        if self.collection == *other || self.synchronized_collection.get() == Some(other) {
            return Ok(true);
        }
        // `GetSystemFontCollection(..., false)` and the first subsequent
        // `GetSystemFontCollection(..., true)` can return distinct COM wrappers for an identical
        // OS font inventory on Windows 10/11. Compare their lightweight in-memory font-set
        // inventory fingerprints before reporting a spurious refresh change, and remember the
        // synchronized COM wrapper once verified so later refreshes hit O(1) COM identity.
        #[cfg(test)]
        self.fingerprint_checks.fetch_add(1, Ordering::SeqCst);
        let left = collection_inventory_fingerprint(&self.collection, self.family_count, control)?;
        let right = collection_inventory_fingerprint(other, other_count, control)?;
        let identical = match (left, right) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        };
        if identical {
            let _ = self.synchronized_collection.set(other.clone());
        }
        Ok(identical)
    }

    fn trim_caches(&self, aggressive: bool) {
        let evicted_font_set = std::mem::take(
            &mut *self
                .font_set_missing_families
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let evicted_legacy = std::mem::take(
            &mut *self
                .legacy_missing_families
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let evicted_paths = std::mem::take(
            &mut *self
                .canonical_paths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        drop(evicted_font_set);
        drop(evicted_legacy);
        drop(evicted_paths);
        if aggressive {
            self.localized_aliases.clear();
        }
    }

    fn remove_missing_family(&self, family: &str) {
        self.font_set_missing_families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_family(family);
        self.legacy_missing_families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_family(family);
    }

    fn canonical_path(&self, path: &Path, stamp: Option<u64>) -> PathBuf {
        let cached = self
            .canonical_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(path, stamp);
        if let Some(cached) = cached {
            return cached;
        }
        #[cfg(test)]
        self.canonicalize_calls.fetch_add(1, Ordering::SeqCst);
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.canonical_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(path.to_path_buf(), stamp, canonical.clone());
        canonical
    }

    fn current_fallback(&self) -> Option<FallbackHandles> {
        self.fallback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn fallback_handles(
        &self,
        factory: Option<&IDWriteFactory>,
    ) -> Result<FallbackHandles, FontError> {
        if let Some(handles) = self.current_fallback() {
            return Ok(handles);
        }
        let factory = factory.ok_or_else(no_collection)?;
        let fresh = system_fallback(factory)?;
        let mut guard = self
            .fallback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(guard.get_or_insert(fresh).clone())
    }
}

pub(super) struct Catalog {
    factory: Option<IDWriteFactory>,
    shared: Arc<Mutex<Option<Arc<CollectionSnapshot>>>>,
    baseline_snapshot: OnceLock<Arc<CollectionSnapshot>>,
    /// Present (`Some`) on `for_operation()` children so a single operation stays pinned to one
    /// immutable `CollectionSnapshot` for its entire lifetime. Root `Catalog` handles leave this
    /// `None` so they observe `update_requested` and updated `shared` snapshots in O(1) without
    /// extra COM calls when no update check is pending.
    pinned_snapshot: Option<OnceLock<Arc<CollectionSnapshot>>>,
    /// Monotonic update-check epochs bumped by `reset_for_invalidation()` and `refresh_family()`
    /// so the next snapshot acquisition calls `GetSystemFontCollection(..., true)` before
    /// returning to the zero-COM-call O(1) fast path.
    update_requested: Arc<AtomicU64>,
    update_completed: Arc<AtomicU64>,
    #[cfg(test)]
    alias_builds: Arc<AtomicUsize>,
}

struct MappedRun {
    len: u32,
    face: Option<MatchedFace>,
    scale: f32,
}

enum MatchedFace {
    Classic(IDWriteFontFace),
    AxisMatched(IDWriteFontFace5),
}

impl MatchedFace {
    fn native(&self) -> &IDWriteFontFace {
        match self {
            Self::Classic(face) => face,
            Self::AxisMatched(face) => face,
        }
    }
}

impl Catalog {
    pub(super) fn new() -> Result<Self, FontError> {
        // SAFETY: The shared factory returns owned interfaces and receives writable out slots.
        let factory = unsafe {
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|error| failed("opening the shared factory", error))?
        };
        // Avoid forcing a synchronous Font Cache Service rescan on initial open (matching
        // Chromium, Skia, and fontique); explicit `refresh()` passes `check_for_updates = true`.
        let collection = system_collection(&factory, false)?;
        let fallback = system_fallback(&factory)?;
        let snapshot = Arc::new(CollectionSnapshot::new(collection, Some(fallback)));
        Ok(Self {
            factory: Some(factory),
            shared: Arc::new(Mutex::new(Some(Arc::clone(&snapshot)))),
            baseline_snapshot: OnceLock::from(snapshot),
            pinned_snapshot: None,
            update_requested: Arc::new(AtomicU64::new(0)),
            update_completed: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            alias_builds: Arc::new(AtomicUsize::new(0)),
        })
    }

    #[cfg(test)]
    fn from_interfaces(
        factory: Option<IDWriteFactory>,
        collection: IDWriteFontCollection,
        fallback: IDWriteFontFallback,
    ) -> Self {
        let modern = fallback.cast().ok();
        let handles = FallbackHandles { fallback, modern };
        let snapshot = Arc::new(CollectionSnapshot::new(collection, Some(handles)));
        Self {
            factory,
            shared: Arc::new(Mutex::new(Some(Arc::clone(&snapshot)))),
            baseline_snapshot: OnceLock::from(snapshot),
            pinned_snapshot: None,
            update_requested: Arc::new(AtomicU64::new(0)),
            update_completed: Arc::new(AtomicU64::new(0)),
            alias_builds: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Starts an independent operation that reuses the shared `CollectionSnapshot` (including its
    /// `IDWriteFontSet`, negative family misses, and canonical path cache) and pins it for the
    /// duration of this operation without triggering a synchronous Font Cache Service rescan
    /// unless an explicit invalidation or `refresh_family` requested one.
    pub(super) fn for_operation(&self) -> Self {
        let baseline = self.current_baseline();
        Self {
            factory: self.factory.clone(),
            shared: Arc::clone(&self.shared),
            baseline_snapshot: baseline.map(OnceLock::from).unwrap_or_default(),
            pinned_snapshot: Some(OnceLock::new()),
            update_requested: Arc::clone(&self.update_requested),
            update_completed: Arc::clone(&self.update_completed),
            #[cfg(test)]
            alias_builds: Arc::clone(&self.alias_builds),
        }
    }

    /// Drops cached localized aliases, negative family misses, and canonical paths while retaining
    /// the current collection and fallback handles (used when files changed on disk under the same
    /// inventory).
    pub(super) fn without_localized_aliases(&self) -> Self {
        let baseline_snap = self.current_baseline();
        let fresh_snap = baseline_snap.map(|snap| {
            let next = CollectionSnapshot::new(snap.collection.clone(), snap.current_fallback());
            #[cfg(test)]
            next.font_set_disabled.store(
                snap.font_set_disabled.load(Ordering::SeqCst),
                Ordering::SeqCst,
            );
            Arc::new(next)
        });
        let baseline_snapshot = fresh_snap
            .as_ref()
            .map(|snap| OnceLock::from(Arc::clone(snap)))
            .unwrap_or_default();
        Self {
            factory: self.factory.clone(),
            shared: Arc::new(Mutex::new(fresh_snap)),
            baseline_snapshot,
            pinned_snapshot: None,
            update_requested: Arc::new(AtomicU64::new(0)),
            update_completed: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            alias_builds: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Drops cached localized aliases, negative family misses, and canonical paths and forces the
    /// next query to re-check DirectWrite for collection updates, while retaining the last known
    /// collection identity as a baseline so an immediate `refresh()` still detects OS font changes.
    pub(super) fn reset_for_invalidation(&self) -> Self {
        let baseline_snap = self.current_baseline();
        let fresh_snap = baseline_snap.map(|snap| {
            let fallback = if self.factory.is_some() {
                None
            } else {
                snap.current_fallback()
            };
            let next = CollectionSnapshot::new(snap.collection.clone(), fallback);
            #[cfg(test)]
            next.font_set_disabled.store(
                snap.font_set_disabled.load(Ordering::SeqCst),
                Ordering::SeqCst,
            );
            Arc::new(next)
        });
        let baseline_snapshot = fresh_snap
            .as_ref()
            .map(|snap| OnceLock::from(Arc::clone(snap)))
            .unwrap_or_default();
        Self {
            factory: self.factory.clone(),
            shared: Arc::new(Mutex::new(fresh_snap)),
            baseline_snapshot,
            pinned_snapshot: None,
            update_requested: Arc::new(AtomicU64::new(u64::from(self.factory.is_some()))),
            update_completed: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            alias_builds: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn current_baseline(&self) -> Option<Arc<CollectionSnapshot>> {
        self.pinned_snapshot
            .as_ref()
            .and_then(OnceLock::get)
            .or_else(|| self.baseline_snapshot.get())
            .cloned()
            .or_else(|| {
                self.shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            })
    }

    pub(super) fn trim_caches(&self, aggressive: bool) {
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut seen = Vec::with_capacity(3);
        for snap in [
            self.pinned_snapshot
                .as_ref()
                .and_then(OnceLock::get)
                .cloned(),
            self.baseline_snapshot.get().cloned(),
            shared,
        ]
        .into_iter()
        .flatten()
        {
            let ptr = Arc::as_ptr(&snap);
            if !seen.contains(&ptr) {
                seen.push(ptr);
                snap.trim_caches(aggressive);
            }
        }
    }

    pub(super) fn refresh_family(
        &self,
        family: &str,
        control: &dyn Checkpoint,
    ) -> Result<(), FontError> {
        control.check(Stage::Admission)?;
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut seen = Vec::with_capacity(3);
        for snap in [
            self.pinned_snapshot
                .as_ref()
                .and_then(OnceLock::get)
                .cloned(),
            self.baseline_snapshot.get().cloned(),
            shared,
        ]
        .into_iter()
        .flatten()
        {
            let ptr = Arc::as_ptr(&snap);
            if !seen.contains(&ptr) {
                seen.push(ptr);
                snap.remove_missing_family(family);
            }
        }
        if self.factory.is_some() {
            self.update_requested.fetch_add(1, Ordering::Release);
        }
        Ok(())
    }

    pub(super) fn refresh(&self, control: &dyn Checkpoint) -> Result<(Self, bool), FontError> {
        control.check(Stage::Admission)?;
        let Some(factory) = &self.factory else {
            return Ok((self.without_localized_aliases(), false));
        };
        let requested_before = self.update_requested.load(Ordering::Acquire);
        let fresh_collection = system_collection(factory, true)?;
        control.check(Stage::Admission)?;
        // Note: `IDWriteFactory2::GetSystemFontFallback()` returns a distinct COM wrapper on
        // every call on Windows 11 even when no fonts changed, whereas
        // `IDWriteFactory3::GetSystemFontCollection(..., true)` preserves COM identity once
        // synchronized and matches the initial `check_for_updates = false` collection via
        // `CollectionSnapshot::matches()` when the inventory is unchanged.
        let prev_snapshot = self.current_baseline();
        let changed = match &prev_snapshot {
            Some(old) => !old.matches(&fresh_collection, Some(control))?,
            None => {
                let baseline = Arc::new(CollectionSnapshot::new(fresh_collection.clone(), None));
                let mut shared = self
                    .shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let chosen = shared.get_or_insert_with(|| Arc::clone(&baseline)).clone();
                let _ = self.baseline_snapshot.set(Arc::clone(&chosen));
                if let Some(pinned) = &self.pinned_snapshot {
                    let _ = pinned.set(chosen);
                }
                false
            }
        };
        if !changed {
            self.update_completed
                .fetch_max(requested_before, Ordering::Release);
            let baseline = self.current_baseline();
            return Ok((
                Self {
                    factory: self.factory.clone(),
                    shared: Arc::clone(&self.shared),
                    baseline_snapshot: baseline.map(OnceLock::from).unwrap_or_default(),
                    pinned_snapshot: None,
                    update_requested: Arc::clone(&self.update_requested),
                    update_completed: Arc::clone(&self.update_completed),
                    #[cfg(test)]
                    alias_builds: Arc::clone(&self.alias_builds),
                },
                false,
            ));
        }
        control.check(Stage::Admission)?;
        let fresh_fallback = system_fallback(factory)?;
        control.check(Stage::Admission)?;
        let next_snapshot = Arc::new(CollectionSnapshot::new(
            fresh_collection,
            Some(fresh_fallback),
        ));
        Ok((
            Self {
                factory: Some(factory.clone()),
                shared: Arc::new(Mutex::new(Some(Arc::clone(&next_snapshot)))),
                baseline_snapshot: OnceLock::from(next_snapshot),
                pinned_snapshot: None,
                update_requested: Arc::new(AtomicU64::new(0)),
                update_completed: Arc::new(AtomicU64::new(0)),
                #[cfg(test)]
                alias_builds: Arc::new(AtomicUsize::new(0)),
            },
            true,
        ))
    }

    fn snapshot(&self) -> Result<Arc<CollectionSnapshot>, FontError> {
        if let Some(pinned) = &self.pinned_snapshot
            && let Some(snapshot) = pinned.get()
        {
            return Ok(Arc::clone(snapshot));
        }
        let requested = self.update_requested.load(Ordering::Acquire);
        let completed = self.update_completed.load(Ordering::Acquire);
        let check_updates = requested > completed;
        if !check_updates {
            let existing = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(existing) = existing {
                let _ = self.baseline_snapshot.set(Arc::clone(&existing));
                if let Some(pinned) = &self.pinned_snapshot {
                    return Ok(Arc::clone(pinned.get_or_init(|| existing)));
                }
                return Ok(existing);
            }
        }
        // Refresh the shared collection when an update check is pending or no snapshot exists yet.
        let factory = self.factory.as_ref().ok_or_else(no_collection)?;
        let collection = system_collection(factory, check_updates)?;
        let chosen = loop {
            let existing = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(existing) = existing {
                if existing.matches(&collection, None)? {
                    break existing;
                }
                let next = Arc::new(CollectionSnapshot::new(collection.clone(), None));
                let mut shared = self
                    .shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if shared
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &existing))
                {
                    let evicted = shared.replace(Arc::clone(&next));
                    drop(shared);
                    drop(evicted);
                    break next;
                }
            } else {
                let next = Arc::new(CollectionSnapshot::new(collection.clone(), None));
                let mut shared = self
                    .shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if shared.is_none() {
                    *shared = Some(Arc::clone(&next));
                    break next;
                }
            }
        };
        if check_updates {
            self.update_completed
                .fetch_max(requested, Ordering::Release);
        }
        let _ = self.baseline_snapshot.set(Arc::clone(&chosen));
        if let Some(pinned) = &self.pinned_snapshot {
            return Ok(Arc::clone(pinned.get_or_init(|| chosen)));
        }
        Ok(chosen)
    }

    fn localized_family_indices(
        &self,
        snapshot: &CollectionSnapshot,
        name_utf16: &[u16],
        key: &UniCase<String>,
        max_metadata_bytes: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<(Vec<u32>, usize, bool), FontError> {
        // Fast path (Windows 10+ and custom `IDWriteFontCollection1`): query DirectWrite's
        // in-memory `IDWriteFontSet` index across WWS, typographic (ID 16), and Win32/legacy
        // (ID 1) localized family names without opening any font face or disk file.
        if let Some(font_set) = snapshot.active_font_set() {
            match font_set_family_indices(
                &snapshot.collection,
                font_set,
                name_utf16,
                control,
                stage,
            )? {
                FontSetLookup::Complete(indices) => return Ok((indices, 0, true)),
                FontSetLookup::Incomplete => {
                    // Fall back to the legacy alias index rather than caching a false negative
                    // when a property API is unsupported or a matched face could not be mapped.
                }
            }
        }
        // Legacy fallback when `IDWriteFontCollection1::GetFontSet()` is unavailable: build a
        // single-flight, budget-bounded alias index once per collection snapshot.
        let built = snapshot
            .localized_aliases
            .get_or_try_init(Some(control), stage, || {
                #[cfg(test)]
                self.alias_builds.fetch_add(1, Ordering::SeqCst);
                build_localized_alias_index(
                    &snapshot.collection,
                    max_metadata_bytes,
                    control,
                    stage,
                )
            })?;
        check_limit(
            ResourceKind::MetadataBytes,
            built.metadata_bytes,
            max_metadata_bytes,
        )?;
        Ok((
            built.aliases.get(key).cloned().unwrap_or_default(),
            built.metadata_bytes,
            false,
        ))
    }

    #[cfg(test)]
    fn alias_build_count(&self) -> usize {
        self.alias_builds.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    fn canonicalize_call_count(&self) -> usize {
        self.current_baseline()
            .map_or(0, |snap| snap.canonicalize_calls.load(Ordering::SeqCst))
    }

    #[cfg(test)]
    fn fingerprint_check_count(&self) -> usize {
        self.current_baseline()
            .map_or(0, |snap| snap.fingerprint_checks.load(Ordering::SeqCst))
    }

    #[cfg(test)]
    fn has_pending_update_check(&self) -> bool {
        self.update_requested.load(Ordering::SeqCst) > self.update_completed.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    fn disable_font_set(&self) {
        self.set_font_set_disabled(true);
    }

    #[cfg(test)]
    fn set_font_set_disabled(&self, disabled: bool) {
        for snap in [
            self.pinned_snapshot
                .as_ref()
                .and_then(OnceLock::get)
                .cloned(),
            self.baseline_snapshot.get().cloned(),
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        ]
        .into_iter()
        .flatten()
        {
            snap.font_set_disabled.store(disabled, Ordering::SeqCst);
        }
    }

    #[cfg(test)]
    fn has_modern_fallback(&self) -> bool {
        self.current_baseline()
            .and_then(|snap| snap.current_fallback())
            .is_some_and(|handles| handles.modern.is_some())
    }

    #[cfg(test)]
    fn disable_modern_fallback(&mut self) {
        for snap in [
            self.pinned_snapshot
                .as_ref()
                .and_then(OnceLock::get)
                .cloned(),
            self.baseline_snapshot.get().cloned(),
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        ]
        .into_iter()
        .flatten()
        {
            let mut guard = snap
                .fallback
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(handles) = guard.as_mut() {
                handles.modern = None;
            }
        }
    }

    pub(super) fn family_candidates(
        &self,
        query: &FamilyQuery,
        limits: &FontLimits,
        control: &dyn Checkpoint,
        remaining_coverage: &mut usize,
    ) -> Result<(Vec<FamilyFace>, usize), FontError> {
        self.collect_family(query, limits, control, remaining_coverage, false)
    }

    pub(super) fn lazy_family(
        &self,
        query: &FamilyQuery,
        limits: &FontLimits,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FamilyFace>, FontError> {
        Ok(self.collect_family(query, limits, control, &mut 0, true)?.0)
    }

    fn collect_family(
        &self,
        query: &FamilyQuery,
        limits: &FontLimits,
        control: &dyn Checkpoint,
        remaining_coverage: &mut usize,
        lazy: bool,
    ) -> Result<(Vec<FamilyFace>, usize), FontError> {
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        let (_, alias_metadata_bytes) = self.family_faces(
            &query.name,
            FaceStyle {
                weight: query.weight,
                stretch: query.stretch,
                style: query.style,
            },
            &query.preferred_axes,
            None,
            limits.max_metadata_bytes,
            true,
            false,
            lazy,
            control,
            |native, path, face| {
                if seen.insert((path.clone(), face.index, variation_key(&face.variations))) {
                    candidates.push(FamilyFace {
                        candidate: face.into_file(path),
                        coverage: FamilyCoverage::read(native, remaining_coverage),
                    });
                }
                Ok(None::<()>)
            },
        )?;
        Ok((candidates, alias_metadata_bytes))
    }

    pub(super) fn post_script_candidates(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FamilyFace>, FontError> {
        self.post_script_faces(post_script_name, control, false)
    }

    pub(super) fn post_script_faces(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
        lazy: bool,
    ) -> Result<Vec<FamilyFace>, FontError> {
        control.check(Stage::Query)?;
        if post_script_name.is_empty() || post_script_name.contains('\0') {
            return Ok(Vec::new());
        }
        // Pin the operation's collection baseline so `post_script_candidates` stays strictly
        // generation-aligned with `snapshot.collection` and `refresh_platform()` always has a
        // baseline even when only PostScript queries have run in this operation.
        let snapshot = self.snapshot()?;
        // Prefer the `IDWriteFontSet` backing `snapshot.collection` (matching Chromium's
        // `DWriteFontProxyImpl::MatchUniqueFont`), falling back to `GetSystemFontSet` only when
        // `IDWriteFontCollection1` is unavailable.
        // SAFETY: `GetSystemFontSet` / `GetMatchingFonts2` borrow live COM interfaces and
        // NUL-terminated UTF-16 property strings for the duration of each call.
        let font_set: Option<IDWriteFontSet> = if let Some(set) = snapshot.active_font_set() {
            Some(set.clone())
        } else if let Some(factory) = &self.factory {
            unsafe {
                if let Ok(factory6) = factory.cast::<IDWriteFactory6>() {
                    match factory6.GetSystemFontSet(false) {
                        Ok(set) => Some(set.into()),
                        Err(error) if optional_api_unavailable(&error) => None,
                        Err(error) => return Err(failed("opening the system font set", error)),
                    }
                } else if let Ok(factory3) = factory.cast::<IDWriteFactory3>() {
                    match factory3.GetSystemFontSet() {
                        Ok(set) => Some(set),
                        Err(error) if optional_api_unavailable(&error) => None,
                        Err(error) => return Err(failed("opening the system font set", error)),
                    }
                } else {
                    None
                }
            }
        } else {
            None
        };
        let Some(font_set) = font_set else {
            return Ok(Vec::new());
        };
        let wide: Vec<u16> = post_script_name.encode_utf16().chain([0]).collect();
        let property = DWRITE_FONT_PROPERTY {
            propertyId: DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
            propertyValue: PCWSTR::from_raw(wide.as_ptr()),
            localeName: PCWSTR::null(),
        };
        let matched = unsafe { font_set.GetMatchingFonts2(&[property]) }
            .map_err(|error| failed("matching PostScript font name", error))?;
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        let count = unsafe { matched.GetFontCount() };
        for index in 0..count {
            control.check(Stage::Query)?;
            let Some(reference) = candidate_result(
                unsafe { matched.GetFontFaceReference(index) },
                "reading a matched PostScript font reference",
            )?
            else {
                continue;
            };
            if unsafe { reference.GetLocality() } != DWRITE_LOCALITY_LOCAL {
                continue;
            }
            let face = if let Ok(reference1) = reference.cast::<IDWriteFontFaceReference1>() {
                unsafe { reference1.CreateFontFace() }.map(MatchedFace::AxisMatched)
            } else {
                unsafe { reference.CreateFontFace() }.map(|face| MatchedFace::Classic(face.into()))
            };
            let Some(face) = candidate_result(face, "opening a matched PostScript font face")?
            else {
                continue;
            };
            let Some((path, platform_face)) = file_face(&face, 1.0, None, None, lazy) else {
                continue;
            };
            let exact = platform_face.post_script_name.as_deref() == Some(post_script_name)
                || FontTable::read(face.native(), b"name").is_some_and(|table| {
                    crate::names::has_post_script_name(table.bytes(), post_script_name)
                });
            if !exact {
                continue;
            }
            if seen.insert((
                path.clone(),
                platform_face.index,
                variation_key(&platform_face.variations),
            )) {
                candidates.push(FamilyFace {
                    candidate: platform_face.into_file(path),
                    coverage: None,
                });
            }
        }
        Ok(candidates)
    }

    pub(super) fn family_face_infos(
        &self,
        family: &str,
        limits: &crate::budget::FontLimits,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, FontError> {
        let mut seen = HashSet::new();
        let mut infos = Vec::new();
        let mut metadata_used = 0usize;
        self.family_faces(
            family,
            FaceStyle {
                weight: Weight::NORMAL,
                stretch: Stretch::Normal,
                style: Style::Normal,
            },
            &[],
            None,
            limits.max_metadata_bytes,
            true,
            true,
            false,
            control,
            |native, path, face| {
                if seen.insert((path.clone(), face.index, variation_key(&face.variations))) {
                    let (weight, width, style) = rendered_style(native, &face.variations);
                    let mut families = match FontTable::read(native, b"name").and_then(|table| {
                        Records::parse(table.bytes()).map(|records| {
                            records.localized_families_bounded(
                                metadata_used,
                                limits.max_metadata_bytes,
                                Some(control),
                                Stage::Query,
                            )
                        })
                    }) {
                        Some(result) => result?.0,
                        None => Vec::new(),
                    };
                    if families.is_empty() {
                        families.push(LocalizedFamilyName {
                            name: face.family.clone(),
                            language: None,
                            kind: FamilyNameKind::Legacy,
                        });
                    }
                    let info = PlatformFaceInfo {
                        family: face.family,
                        families,
                        post_script_name: face.post_script_name,
                        path: Some(path),
                        face_index: Some(face.index),
                        weight: Weight(weight.round().clamp(1.0, 1000.0) as u16),
                        stretch: stretch_from_percentage(width),
                        style,
                        variation_axes: fvar_axis_tags(native),
                    };
                    metadata_used = metadata_used.saturating_add(info.owned_metadata_bytes());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        metadata_used,
                        limits.max_metadata_bytes,
                    )?;
                    infos.push(info);
                }
                Ok(None::<()>)
            },
        )?;
        Ok(infos)
    }

    /// Enumerates lightweight metadata for both local and downloadable (remote/partial) faces
    /// under `family` without calling `CreateFontFace()` or triggering on-demand downloads.
    pub(super) fn family_faces_with_availability(
        &self,
        family: &str,
        limits: &crate::budget::FontLimits,
        control: &dyn Checkpoint,
    ) -> Result<Vec<AvailablePlatformFace>, FontError> {
        control.check(Stage::Query)?;
        if family.is_empty() || family.contains('\0') {
            return Ok(Vec::new());
        }
        let local_infos = self.family_face_infos(family, limits, control)?;
        let mut metadata_used = 0usize;
        let mut faces = Vec::with_capacity(local_infos.len());
        let mut seen_ps: HashSet<String> = HashSet::new();
        let mut seen_styles: HashSet<(Weight, Stretch, Style, Option<u32>)> = HashSet::new();
        for info in local_infos {
            metadata_used = metadata_used.saturating_add(info.owned_metadata_bytes());
            if let Some(ps) = &info.post_script_name {
                seen_ps.insert(ps.clone());
            }
            seen_styles.insert((info.weight, info.stretch, info.style, info.face_index));
            faces.push(AvailablePlatformFace {
                info,
                availability: FaceAvailability::Local,
            });
        }

        // Open a metadata-only system collection that includes downloadable cloud fonts without
        // downloading bytes or calling `CreateFontFace`.
        let Some(factory) = &self.factory else {
            return Ok(faces);
        };
        let Ok(factory3) = factory.cast::<IDWriteFactory3>() else {
            return Ok(faces);
        };
        let mut downloadable_col = None;
        // SAFETY: `factory3` is live and `downloadable_col` is writable.
        let col_result =
            unsafe { factory3.GetSystemFontCollection(true, &mut downloadable_col, false) };
        let Ok(()) = col_result else {
            return Ok(faces);
        };
        let Some(downloadable_col) = downloadable_col else {
            return Ok(faces);
        };
        let collection: IDWriteFontCollection = downloadable_col.into();
        let name_utf16: Vec<u16> = family.encode_utf16().chain([0]).collect();
        let mut index = 0;
        let mut exists = Default::default();
        // SAFETY: `name_utf16` is NUL-terminated and output slots are writable.
        if unsafe {
            collection.FindFamilyName(
                PCWSTR::from_raw(name_utf16.as_ptr()),
                &mut index,
                &mut exists,
            )
        }
        .is_err()
            || !exists.as_bool()
        {
            return Ok(faces);
        }
        // SAFETY: `index` came from `FindFamilyName` on `collection`.
        let Some(dw_family) = candidate_result(
            unsafe { collection.GetFontFamily(index) },
            "opening a downloadable font family",
        )?
        else {
            return Ok(faces);
        };
        let Ok(dw_family1) = dw_family.cast::<IDWriteFontFamily1>() else {
            return Ok(faces);
        };
        let localized_family_names = unsafe { dw_family.GetFamilyNames() }
            .ok()
            .map(|strings| {
                read_localized_family_names(&strings, metadata_used, limits.max_metadata_bytes)
            })
            .transpose()?
            .unwrap_or_default();
        let primary_family = localized_family_names
            .first()
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| family.to_owned());
        // SAFETY: `dw_family` is live.
        let count = unsafe { dw_family.GetFontCount() };
        for i in 0..count {
            control.check(Stage::Query)?;
            // SAFETY: `i < count` on `dw_family1`.
            if unsafe { dw_family1.GetFontLocality(i) } == DWRITE_LOCALITY_LOCAL {
                continue;
            }
            // NEVER call `CreateFontFace()` on non-local fonts. Read catalog descriptor
            // attributes from `IDWriteFont` and `IDWriteFontFaceReference` only.
            let Some(dw_font) = candidate_result(
                unsafe { dw_family.GetFont(i) },
                "reading a downloadable font descriptor",
            )?
            else {
                continue;
            };
            // SAFETY: `dw_font` is a live metadata handle.
            let weight = Weight((unsafe { dw_font.GetWeight() }.0.clamp(1, 1000)) as u16);
            let stretch = dwrite_stretch_to_css(unsafe { dw_font.GetStretch() });
            let style = dwrite_style_to_css(unsafe { dw_font.GetStyle() });
            let face_index = unsafe { dw_family1.GetFontFaceReference(i) }
                .ok()
                .map(|reference| unsafe { reference.GetFontFaceIndex() });
            let post_script_name =
                read_informational_string(&dw_font, DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME);
            if let Some(ps) = &post_script_name
                && !seen_ps.insert(ps.clone())
            {
                continue;
            }
            if post_script_name.is_none()
                && !seen_styles.insert((weight, stretch, style, face_index))
            {
                continue;
            }
            let families = if localized_family_names.is_empty() {
                vec![LocalizedFamilyName {
                    name: primary_family.clone(),
                    language: None,
                    kind: FamilyNameKind::Legacy,
                }]
            } else {
                localized_family_names.clone()
            };
            let info = PlatformFaceInfo {
                family: primary_family.clone(),
                families,
                post_script_name,
                path: None,
                face_index,
                weight,
                stretch,
                style,
                variation_axes: Vec::new(),
            };
            metadata_used = metadata_used.saturating_add(info.owned_metadata_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                metadata_used,
                limits.max_metadata_bytes,
            )?;
            faces.push(AvailablePlatformFace {
                info,
                availability: FaceAvailability::Downloadable,
            });
        }
        Ok(faces)
    }

    #[allow(clippy::too_many_arguments)]
    fn family_faces<T>(
        &self,
        name: &str,
        style: FaceStyle,
        preferred_axes: &[[u8; 4]],
        request: Option<GlyphFallback<'_>>,
        max_metadata_bytes: usize,
        allow_localized_aliases: bool,
        enumerate_all: bool,
        lazy: bool,
        control: &dyn Checkpoint,
        mut visit: impl FnMut(&IDWriteFontFace, PathBuf, PlatformFace) -> Result<Option<T>, FontError>,
    ) -> Result<(Option<T>, usize), FontError> {
        let stage = if request.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        };
        control.check(stage)?;
        if name.is_empty() || name.contains('\0') {
            return Ok((None, 0));
        }
        let snapshot = self.snapshot()?;
        let collection = &snapshot.collection;
        let name_utf16: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut index = 0;
        let mut exists = Default::default();
        let mut candidates = Vec::new();
        // Always try DirectWrite's O(log N) in-memory `FindFamilyName` FIRST so a cached miss
        // under a different non-ASCII spelling can never shadow an installed primary family.
        // SAFETY: The name is NUL terminated, output slots are writable, and the family/list
        // interfaces stay live while iterating indices within their reported counts.
        let (family_indices, via_alias, alias_metadata_bytes) = unsafe {
            collection
                .FindFamilyName(
                    PCWSTR::from_raw(name_utf16.as_ptr()),
                    &mut index,
                    &mut exists,
                )
                .map_err(|error| failed("finding a font family", error))?;
            control.check(stage)?;
            if exists.as_bool() {
                (vec![index], false, 0)
            } else if allow_localized_aliases {
                let miss_key = ascii_or_exact_key(name);
                if snapshot.active_font_set().is_some() {
                    let known_font_set_missing = snapshot
                        .font_set_missing_families
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .contains(&miss_key);
                    if known_font_set_missing {
                        return Ok((None, 0));
                    }
                }
                let known_legacy_missing = snapshot
                    .legacy_missing_families
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains(&miss_key);
                if known_legacy_missing {
                    let alias_metadata_bytes = snapshot
                        .localized_aliases
                        .get()
                        .map_or(0, |aliases| aliases.metadata_bytes);
                    check_limit(
                        ResourceKind::MetadataBytes,
                        alias_metadata_bytes,
                        max_metadata_bytes,
                    )?;
                    return Ok((None, alias_metadata_bytes));
                }
                let lookup_key = UniCase::new(name.to_owned());
                let (indices, alias_bytes, from_font_set) = self.localized_family_indices(
                    &snapshot,
                    &name_utf16,
                    &lookup_key,
                    max_metadata_bytes,
                    control,
                    stage,
                )?;
                if indices.is_empty() {
                    if from_font_set {
                        snapshot
                            .font_set_missing_families
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(miss_key);
                    } else {
                        snapshot
                            .legacy_missing_families
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(miss_key);
                    }
                }
                (indices, true, alias_bytes)
            } else {
                (Vec::new(), false, 0)
            }
        };
        if family_indices.is_empty() {
            return Ok((None, alias_metadata_bytes));
        }
        let required_alias = via_alias.then_some(name);
        let mut add_checked = |matched: MatchedFace| {
            control.check(stage)?;
            if let Some((path, face)) = file_face(&matched, 1.0, request, required_alias, lazy) {
                let (weight, width, slant) = rendered_style(matched.native(), &face.variations);
                let axis_tags = if preferred_axes.is_empty() {
                    Vec::new()
                } else {
                    fvar_axis_tags(matched.native())
                };
                candidates.push(((matched, path, face, axis_tags), weight, width, slant));
            }
            Ok::<_, FontError>(())
        };
        // SAFETY: Each index came from `FindFamilyName` or `0..GetFontFamilyCount()` on this
        // live immutable `IDWriteFontCollection`.
        unsafe {
            for index in family_indices {
                control.check(stage)?;
                let family = collection
                    .GetFontFamily(index)
                    .map_err(|error| failed("opening a font family", error))?;
                let modern = if enumerate_all {
                    None
                } else {
                    match family.cast::<IDWriteFontFamily2>() {
                        Ok(family) => match family.GetMatchingFonts(&style.axes()) {
                            Ok(list) => Some(list),
                            Err(error) if optional_api_unavailable(&error) => None,
                            Err(error) => return Err(failed("matching family axes", error)),
                        },
                        Err(_) => None,
                    }
                };
                if let Some(list) = modern {
                    // Keep the precise instances and use their native order to break CSS ties.
                    for index in 0..list.GetFontCount() {
                        control.check(stage)?;
                        if list.GetFontLocality(index) != DWRITE_LOCALITY_LOCAL {
                            continue;
                        }
                        let Some(reference) = candidate_result(
                            list.GetFontFaceReference(index),
                            "reading a matched font reference",
                        )?
                        else {
                            continue;
                        };
                        let face =
                            if let Ok(reference) = reference.cast::<IDWriteFontFaceReference1>() {
                                reference.CreateFontFace().map(MatchedFace::AxisMatched)
                            } else {
                                reference
                                    .CreateFontFace()
                                    .map(|face| MatchedFace::Classic(face.into()))
                            };
                        if let Some(face) =
                            candidate_result(face, "opening a matched font instance")?
                        {
                            add_checked(face)?;
                        }
                    }
                } else if enumerate_all && let Ok(family1) = family.cast::<IDWriteFontFamily1>() {
                    // Enumerate every named instance in the family (e.g. all 15 Bahnschrift
                    // variable instances) instead of collapsing to one style-matched instance.
                    for index in 0..family.GetFontCount() {
                        control.check(stage)?;
                        if family1.GetFontLocality(index) != DWRITE_LOCALITY_LOCAL {
                            continue;
                        }
                        let Some(reference) = candidate_result(
                            family1.GetFontFaceReference(index),
                            "reading a family font reference",
                        )?
                        else {
                            continue;
                        };
                        let face =
                            if let Ok(reference) = reference.cast::<IDWriteFontFaceReference1>() {
                                reference.CreateFontFace().map(MatchedFace::AxisMatched)
                            } else {
                                reference
                                    .CreateFontFace()
                                    .map(|face| MatchedFace::Classic(face.into()))
                            };
                        if let Some(face) =
                            candidate_result(face, "opening a family font instance")?
                        {
                            add_checked(face)?;
                        }
                    }
                } else {
                    let locality = family.cast::<IDWriteFontFamily1>().ok();
                    for index in 0..family.GetFontCount() {
                        control.check(stage)?;
                        if locality.as_ref().is_some_and(|family| {
                            family.GetFontLocality(index) != DWRITE_LOCALITY_LOCAL
                        }) {
                            continue;
                        }
                        let Some(font) =
                            candidate_result(family.GetFont(index), "reading a family member")?
                        else {
                            continue;
                        };
                        if let Some(face) = local_font_face(&font)? {
                            add_checked(MatchedFace::Classic(face))?;
                        }
                    }
                }
            }
        }
        let ordered: Vec<_> = if preferred_axes.is_empty() {
            ranked_axis_faces(
                candidates,
                f32::from(style.weight.0),
                css_width(style.stretch),
                style.style,
            )
        } else {
            let requested_weight = f32::from(style.weight.0);
            let requested_width = css_width(style.stretch);
            candidates.sort_by_key(|((_, _, _, axis_tags), weight, width, slant)| {
                let rank = style_rank(
                    requested_weight,
                    requested_width,
                    style.style,
                    *weight,
                    *width,
                    *slant,
                );
                let missing = missing_preferred_axes(preferred_axes, axis_tags);
                (rank.2 > 0, missing, rank)
            });
            candidates.into_iter().map(|(item, ..)| item).collect()
        };
        for (matched, path, face, _) in ordered {
            control.check(stage)?;
            if let Some(selection) = visit(matched.native(), path, face)? {
                return Ok((Some(selection), alias_metadata_bytes));
            }
        }
        control.check(stage)?;
        Ok((None, alias_metadata_bytes))
    }

    #[cfg(test)]
    pub(super) fn fallback(
        &self,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        hant_region: Option<&str>,
        display_density: DisplayDensity,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_>,
    ) -> Result<Option<crate::query::FontMatch>, FontError> {
        self.fallback_with_mode(
            false,
            request,
            base,
            hant_region,
            display_density,
            control,
            accept,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fallback_with_mode<T>(
        &self,
        lazy: bool,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        hant_region: Option<&str>,
        display_density: DisplayDensity,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_, T>,
    ) -> Result<Option<T>, FontError> {
        control.check(Stage::Fallback)?;
        let text: Vec<_> = request.text.encode_utf16().collect();
        let Ok(len @ 1..) = u32::try_from(text.len()) else {
            return Ok(None);
        };
        let locale: Vec<_> = request
            .language
            .unwrap_or_default()
            .encode_utf16()
            .chain([0])
            .collect();
        let source: IDWriteTextAnalysisSource = TextSource {
            text,
            locale,
            rtl: request.rtl,
        }
        .into();
        let snapshot = self.snapshot()?;
        let inferred_family = if base.and_then(FaceMetadata::family).is_none() {
            requested_generic(request.font).and_then(|generic| {
                let collection = &snapshot.collection;
                family_names(
                    &FamilyName::Generic(generic),
                    request.language,
                    hant_region,
                    display_density,
                )
                .into_iter()
                .find(|candidate| {
                    let wide: Vec<_> = candidate.encode_utf16().chain([0]).collect();
                    let mut index = 0;
                    let mut exists = Default::default();
                    // SAFETY: `wide` is NUL-terminated and output slots are writable.
                    unsafe {
                        collection
                            .FindFamilyName(
                                PCWSTR::from_raw(wide.as_ptr()),
                                &mut index,
                                &mut exists,
                            )
                            .is_ok()
                            && exists.as_bool()
                    }
                })
                .map(str::to_owned)
            })
        } else {
            None
        };
        let family = base
            .and_then(FaceMetadata::family)
            .or(inferred_family.as_deref())
            .filter(|name| !name.is_empty() && !name.contains('\0'))
            .map(|name| name.encode_utf16().chain([0]).collect::<Vec<_>>());
        let base_family = family.as_ref().map(|name| PCWSTR::from_raw(name.as_ptr()));
        let (weight, stretch, style) = request.style(base);
        let style = FaceStyle {
            weight,
            stretch,
            style,
        };
        let emoji = emoji_presentation(request.text);
        let mut seen = HashSet::new();
        let mut prepare = |native_face: &IDWriteFontFace, path: PathBuf, face: PlatformFace| {
            let emoji_family = face.family.to_ascii_lowercase().contains("emoji");
            let stamp = face
                .dwrite_identity
                .map(|id| id.last_write_time)
                .or_else(|| face.location_identity.as_ref().map(|id| id.last_write_time));
            let pathless_ptr = face.pathless.as_ref().map(|f| f.as_raw() as usize);
            let key = if pathless_ptr.is_some() || path.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                snapshot.canonical_path(&path, stamp)
            };
            control.check(Stage::Fallback)?;
            if !seen.insert((
                key,
                pathless_ptr,
                face.index,
                variation_key(&face.variations),
                face.fallback_scale.to_bits(),
            )) {
                return Ok(None);
            }
            let presents_emoji = emoji_family
                || (emoji
                    && native_face.cast::<IDWriteFontFace2>().is_ok_and(|face| {
                        // SAFETY: The color-font query only borrows the live face.
                        unsafe { face.IsColorFont().as_bool() }
                    }));
            Ok::<_, FontError>(Some((face.into_file(path), presents_emoji)))
        };
        let mut deferred = Vec::new();
        let mut probe = |family, text: Range<u32>| {
            control.check(Stage::Fallback)?;
            let mapped = self.map(&source, text, family, style)?;
            control.check(Stage::Fallback)?;
            // A partial mapping still proposes a face. Preflight and acceptance use the
            // entire original request, not just the range passed to DirectWrite.
            if let Some(native) = mapped.face
                && let Some((path, face)) =
                    file_face(&native, mapped.scale, Some(request), None, lazy)
                && let Some((candidate, presents_emoji)) = prepare(native.native(), path, face)?
            {
                if emoji != presents_emoji {
                    // Keep the native map eligible after the preferred presentation has been tried.
                    deferred.push(candidate);
                } else {
                    control.check(Stage::Admission)?;
                    return Ok((mapped.len, accept(candidate)?));
                }
            }
            Ok::<_, FontError>((mapped.len, None))
        };

        let no_family = PCWSTR::null();
        let mut probes = Vec::with_capacity(4);
        for family in base_family.into_iter().chain([no_family]) {
            let (mapped, selection) = probe(family, 0..len)?;
            if selection.is_some() {
                return Ok(selection);
            }
            if let Some(suffix) = unmapped_suffix(request.text, mapped, len)
                && !probes.contains(&suffix)
            {
                probes.push(suffix);
            }
        }
        let mut scalars = request
            .text
            .chars()
            .scan(0, |position, ch| {
                let start = *position;
                *position += ch.len_utf16() as u32;
                Some((ch, start..*position))
            })
            .filter(|(ch, range)| {
                !cluster::is_default_ignorable(*ch) && range.end - range.start < len
            });
        if let Some((_, first)) = scalars.next()
            && !probes.contains(&first)
        {
            probes.push(first);
        }
        if let Some((_, last)) = scalars.last()
            && !probes.contains(&last)
        {
            probes.push(last);
        }
        for range in probes {
            if let (_, Some(selection)) = probe(no_family, range)? {
                return Ok(Some(selection));
            }
        }

        let mut supplemental = |family, accept: &mut AcceptFallback<'_, T>| {
            self.family_faces(
                family,
                style,
                &[],
                Some(request),
                FontLimits::default().max_metadata_bytes,
                false,
                false,
                lazy,
                control,
                |native, path, face| match prepare(native, path, face)? {
                    Some((candidate, _)) => {
                        control.check(Stage::Admission)?;
                        accept(candidate)
                    }
                    None => Ok(None),
                },
            )
            .map(|(selection, _)| selection)
        };
        if emoji && let Some(selection) = supplemental("Segoe UI Emoji", accept)? {
            return Ok(Some(selection));
        }
        let mut supplemental_text = |accept: &mut AcceptFallback<'_, T>| {
            for family in ["Segoe UI Symbol", "Segoe UI", "Arial", "Cambria Math"] {
                if let Some(selection) = supplemental(family, accept)? {
                    return Ok(Some(selection));
                }
            }
            Ok(None)
        };
        if !emoji && let Some(selection) = supplemental_text(accept)? {
            return Ok(Some(selection));
        }
        for candidate in deferred {
            control.check(Stage::Admission)?;
            if let Some(selection) = accept(candidate)? {
                return Ok(Some(selection));
            }
        }
        if emoji {
            return supplemental_text(accept);
        }
        control.check(Stage::Fallback)?;
        Ok(None)
    }

    fn map(
        &self,
        source: &IDWriteTextAnalysisSource,
        range: Range<u32>,
        family: PCWSTR,
        style: FaceStyle,
    ) -> Result<MappedRun, FontError> {
        let snapshot = self.snapshot()?;
        let collection = &snapshot.collection;
        let fallback_handles = snapshot.fallback_handles(self.factory.as_ref())?;
        let len = range.end - range.start;
        let mut mapped_len = 0;
        let mut scale = 1.0;
        // SAFETY: The range is on scalar boundaries in the live analysis source. The optional
        // family is NUL terminated and all output slots are writable through the call.
        unsafe {
            if let Some(fallback) = &fallback_handles.modern {
                let mut face = None;
                match fallback.MapCharacters(
                    source,
                    range.start,
                    len,
                    collection,
                    family,
                    &style.axes(),
                    &mut mapped_len,
                    &mut scale,
                    &mut face,
                ) {
                    Ok(()) => {
                        let face = face.filter(|face| {
                            face.GetFontFaceReference().is_ok_and(|reference| {
                                reference.GetLocality() == DWRITE_LOCALITY_LOCAL
                            })
                        });
                        return Ok(MappedRun {
                            len: mapped_len,
                            face: face.map(MatchedFace::AxisMatched),
                            scale,
                        });
                    }
                    Err(error) if optional_api_unavailable(&error) => {}
                    Err(error) => {
                        candidate_result::<()>(Err(error), "mapping cluster axes")?;
                        return Ok(MappedRun {
                            len: mapped_len,
                            face: None,
                            scale,
                        });
                    }
                }
            }
            let mut font = None;
            mapped_len = 0;
            scale = 1.0;
            if candidate_result(
                fallback_handles.fallback.MapCharacters(
                    source,
                    range.start,
                    len,
                    collection,
                    family,
                    style.classic_weight(),
                    style.classic_style(),
                    DWRITE_FONT_STRETCH(i32::from(style.stretch.to_number())),
                    &mut mapped_len,
                    &mut font,
                    &mut scale,
                ),
                "mapping a cluster",
            )?
            .is_none()
            {
                return Ok(MappedRun {
                    len: mapped_len,
                    face: None,
                    scale,
                });
            }
            let face = match font {
                Some(font) => local_font_face(&font)?.map(MatchedFace::Classic),
                None => None,
            };
            Ok(MappedRun {
                len: mapped_len,
                face,
                scale,
            })
        }
    }
}

fn collection_inventory_fingerprint(
    collection: &IDWriteFontCollection,
    family_count: u32,
    control: Option<&dyn Checkpoint>,
) -> Result<Option<[u8; 32]>, FontError> {
    const IDENTITY_PROPERTIES: [DWRITE_FONT_PROPERTY_ID; 4] = [
        DWRITE_FONT_PROPERTY_ID_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_TYPOGRAPHIC_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
    ];
    type InventoryEntry = (Vec<u16>, u32, u64, u64, i32, [u8; 32]);
    // SAFETY: `collection`, `font_set`, and per-face references/strings stay live for this scan.
    unsafe {
        let Ok(col1) = collection.cast::<IDWriteFontCollection1>() else {
            return Ok(None);
        };
        let Ok(set) = col1.GetFontSet() else {
            return Ok(None);
        };
        let count = set.GetFontCount();
        let mut entries: Vec<InventoryEntry> = Vec::with_capacity(count as usize);
        let mut path_buf: Vec<u16> = Vec::new();
        let mut locale_buf: Vec<u16> = Vec::new();
        let mut value_buf: Vec<u16> = Vec::new();
        for index in 0..count {
            if index % 32 == 0
                && let Some(control) = control
            {
                control.check(Stage::Admission)?;
            }
            let Ok(reference) = set.GetFontFaceReference(index) else {
                return Ok(None);
            };
            let locality = reference.GetLocality();
            let face_index = reference.GetFontFaceIndex();
            let file_size = reference.GetFileSize();
            let (wide_path, last_write_time) = if locality == DWRITE_LOCALITY_LOCAL {
                let Ok(file) = reference.GetFontFile() else {
                    return Ok(None);
                };
                let Ok(loader) = file
                    .GetLoader()
                    .and_then(|loader| loader.cast::<IDWriteLocalFontFileLoader>())
                else {
                    return Ok(None);
                };
                let mut key = ptr::null_mut();
                let mut key_len = 0;
                if file.GetReferenceKey(&mut key, &mut key_len).is_err()
                    || key.is_null()
                    || key_len == 0
                {
                    return Ok(None);
                }
                let Ok(len) = loader.GetFilePathLengthFromKey(key, key_len) else {
                    return Ok(None);
                };
                let Some(buf_len) = (len as usize).checked_add(1) else {
                    return Ok(None);
                };
                path_buf.clear();
                path_buf.resize(buf_len, 0);
                if loader
                    .GetFilePathFromKey(key, key_len, &mut path_buf)
                    .is_err()
                {
                    return Ok(None);
                }
                path_buf.pop();
                let Ok(ft) = loader.GetLastWriteTimeFromKey(key, key_len) else {
                    return Ok(None);
                };
                let ts = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
                (path_buf.clone(), ts)
            } else {
                (Vec::new(), 0)
            };
            // Also hash DirectWrite's in-memory family/PostScript properties so an in-place
            // same-size/same-timestamp replacement that alters searchable names is never
            // mistaken for an unchanged inventory.
            let mut prop_hasher = Sha256::new();
            for prop_id in IDENTITY_PROPERTIES {
                prop_hasher.update(prop_id.0.to_le_bytes());
                let mut exists = Default::default();
                let mut values: Option<IDWriteLocalizedStrings> = None;
                if set
                    .GetPropertyValues3(index, prop_id, &mut exists, &mut values)
                    .is_err()
                {
                    return Ok(None);
                }
                if !exists.as_bool() {
                    prop_hasher.update(0u32.to_le_bytes());
                    continue;
                }
                let Some(values) = values else {
                    return Ok(None);
                };
                let str_count = values.GetCount();
                let mut pairs: Vec<(Vec<u16>, Vec<u16>)> = Vec::with_capacity(str_count as usize);
                for k in 0..str_count {
                    let Ok(loc_len) = values.GetLocaleNameLength(k) else {
                        return Ok(None);
                    };
                    let Some(loc_buf_len) = (loc_len as usize).checked_add(1) else {
                        return Ok(None);
                    };
                    locale_buf.clear();
                    locale_buf.resize(loc_buf_len, 0);
                    if values.GetLocaleName(k, &mut locale_buf).is_err() {
                        return Ok(None);
                    }
                    locale_buf.pop();
                    let Ok(val_len) = values.GetStringLength(k) else {
                        return Ok(None);
                    };
                    let Some(val_buf_len) = (val_len as usize).checked_add(1) else {
                        return Ok(None);
                    };
                    value_buf.clear();
                    value_buf.resize(val_buf_len, 0);
                    if values.GetString(k, &mut value_buf).is_err() {
                        return Ok(None);
                    }
                    value_buf.pop();
                    pairs.push((locale_buf.clone(), value_buf.clone()));
                }
                pairs.sort_unstable();
                prop_hasher.update((pairs.len() as u32).to_le_bytes());
                for (loc, val) in pairs {
                    prop_hasher.update((loc.len() as u64).to_le_bytes());
                    for unit in loc {
                        prop_hasher.update(unit.to_le_bytes());
                    }
                    prop_hasher.update((val.len() as u64).to_le_bytes());
                    for unit in val {
                        prop_hasher.update(unit.to_le_bytes());
                    }
                }
            }
            let props_digest: [u8; 32] = prop_hasher.finalize().into();
            entries.push((
                wide_path,
                face_index,
                file_size,
                last_write_time,
                locality.0,
                props_digest,
            ));
        }
        if let Some(control) = control {
            control.check(Stage::Admission)?;
        }
        entries.sort_unstable();
        let mut hasher = Sha256::new();
        hasher.update(b"fonttide-dwrite-inventory-v3\0");
        hasher.update(family_count.to_le_bytes());
        hasher.update(count.to_le_bytes());
        for (wide_path, face_index, file_size, last_write_time, locality, props_digest) in entries {
            hasher.update((wide_path.len() as u64).to_le_bytes());
            for unit in wide_path {
                hasher.update(unit.to_le_bytes());
            }
            hasher.update(face_index.to_le_bytes());
            hasher.update(file_size.to_le_bytes());
            hasher.update(last_write_time.to_le_bytes());
            hasher.update(locality.to_le_bytes());
            hasher.update(props_digest);
        }
        Ok(Some(hasher.finalize().into()))
    }
}

enum FontSetLookup {
    Complete(Vec<u32>),
    Incomplete,
}

fn font_set_family_indices(
    collection: &IDWriteFontCollection,
    font_set: &IDWriteFontSet,
    name_utf16: &[u16],
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<FontSetLookup, FontError> {
    const ALIAS_PROPERTIES: [DWRITE_FONT_PROPERTY_ID; 3] = [
        DWRITE_FONT_PROPERTY_ID_TYPOGRAPHIC_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_WEIGHT_STRETCH_STYLE_FAMILY_NAME,
    ];
    const COLLECTION_NAME_PROPERTIES: [DWRITE_FONT_PROPERTY_ID; 3] = [
        DWRITE_FONT_PROPERTY_ID_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_TYPOGRAPHIC_FAMILY_NAME,
        DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME,
    ];

    let mut seen = HashSet::new();
    let mut indices = Vec::new();
    let mut buf: Vec<u16> = Vec::new();
    let mut incomplete = false;
    for property_id in ALIAS_PROPERTIES {
        control.check(stage)?;
        let property = DWRITE_FONT_PROPERTY {
            propertyId: property_id,
            propertyValue: PCWSTR::from_raw(name_utf16.as_ptr()),
            // Empty/NULL locale matches across all installed locales in DirectWrite's in-memory
            // font-set property index without opening any font face or file on disk.
            localeName: PCWSTR::null(),
        };
        // SAFETY: `font_set` is live and `name_utf16` is NUL-terminated.
        let matched = match unsafe { font_set.GetMatchingFonts2(&[property]) } {
            Ok(set) => set,
            Err(error) if optional_api_unavailable(&error) => {
                incomplete = true;
                continue;
            }
            Err(error) => return Err(failed("matching localized font family", error)),
        };
        // SAFETY: `matched` is a live `IDWriteFontSet`.
        let matched_count = unsafe { matched.GetFontCount() };
        for i in 0..matched_count {
            if i % 16 == 0 {
                control.check(stage)?;
            }
            let Some(reference) = candidate_result(
                unsafe { matched.GetFontFaceReference(i) },
                "reading a matched localized font reference",
            )?
            else {
                incomplete = true;
                continue;
            };
            if unsafe { reference.GetLocality() } != DWRITE_LOCALITY_LOCAL {
                continue;
            }
            let mut resolved_face = false;
            'resolve_family: for col_prop in COLLECTION_NAME_PROPERTIES {
                let mut exists = Default::default();
                let mut values: Option<IDWriteLocalizedStrings> = None;
                // SAFETY: `i < matched_count` and output slots are writable.
                let Some(()) = candidate_result(
                    unsafe { matched.GetPropertyValues3(i, col_prop, &mut exists, &mut values) },
                    "reading localized font family properties",
                )?
                else {
                    incomplete = true;
                    continue;
                };
                if !exists.as_bool() {
                    continue;
                }
                let Some(values) = values else {
                    incomplete = true;
                    continue;
                };
                let str_count = unsafe { values.GetCount() };
                for k in 0..str_count {
                    let Some(len) = candidate_result(
                        unsafe { values.GetStringLength(k) },
                        "reading localized family string length",
                    )?
                    else {
                        incomplete = true;
                        continue;
                    };
                    let Some(buf_len) = (len as usize).checked_add(1) else {
                        incomplete = true;
                        continue;
                    };
                    buf.clear();
                    buf.resize(buf_len, 0);
                    let Some(()) = candidate_result(
                        unsafe { values.GetString(k, &mut buf) },
                        "reading localized family string",
                    )?
                    else {
                        incomplete = true;
                        continue;
                    };
                    let mut fam_index = 0;
                    let mut fam_exists = Default::default();
                    // SAFETY: `buf` is NUL-terminated by `GetString` and out slots are writable.
                    let Some(()) = candidate_result(
                        unsafe {
                            collection.FindFamilyName(
                                PCWSTR::from_raw(buf.as_ptr()),
                                &mut fam_index,
                                &mut fam_exists,
                            )
                        },
                        "resolving localized family in collection",
                    )?
                    else {
                        incomplete = true;
                        continue;
                    };
                    if fam_exists.as_bool() {
                        if seen.insert(fam_index) {
                            indices.push(fam_index);
                        }
                        resolved_face = true;
                        break 'resolve_family;
                    }
                }
            }
            if !resolved_face {
                incomplete = true;
            }
        }
    }
    if incomplete {
        Ok(FontSetLookup::Incomplete)
    } else {
        Ok(FontSetLookup::Complete(indices))
    }
}

fn build_localized_alias_index(
    collection: &IDWriteFontCollection,
    limit: usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<BoundedAliasIndex, FontError> {
    let mut metadata_used = 0usize;
    let mut map: HashMap<UniCase<String>, Vec<u32>> = HashMap::new();
    // SAFETY: The collection is immutable and every family/font handle stays scoped to its loop.
    let family_count = unsafe { collection.GetFontFamilyCount() };
    for family_index in 0..family_count {
        if family_index % 16 == 0 {
            control.check(stage)?;
        }
        // SAFETY: `family_index < family_count`.
        let Some(family) = candidate_result(
            unsafe { collection.GetFontFamily(family_index) },
            "opening a font family while indexing localized aliases",
        )?
        else {
            continue;
        };
        let locality = family.cast::<IDWriteFontFamily1>().ok();
        // SAFETY: `family` is live.
        let font_count = unsafe { family.GetFontCount() };
        // Inspect every local member so aliases present only on secondary weights/styles are indexed.
        for member in 0..font_count {
            if member % 16 == 0 {
                control.check(stage)?;
            }
            if locality
                .as_ref()
                .is_some_and(|fam| unsafe { fam.GetFontLocality(member) } != DWRITE_LOCALITY_LOCAL)
            {
                continue;
            }
            // SAFETY: `member < font_count`.
            let Some(font) = candidate_result(
                unsafe { family.GetFont(member) },
                "reading a family member while indexing localized aliases",
            )?
            else {
                continue;
            };
            let Some(face) = local_font_face(&font)? else {
                continue;
            };
            let Some(table) = candidate_result(
                FontTable::try_read(&face, b"name"),
                "reading a name table while indexing localized aliases",
            )?
            .flatten() else {
                continue;
            };
            if let Some(records) = Records::parse(table.bytes()) {
                let (localized_names, _) =
                    records.localized_families_bounded(0, limit, Some(control), stage)?;
                for localized in localized_names {
                    if localized.name.is_empty() {
                        continue;
                    }
                    let alias_key = UniCase::new(localized.name);
                    let is_new_key = !map.contains_key(&alias_key);
                    let already_present = map
                        .get(&alias_key)
                        .is_some_and(|indices| indices.last().copied() == Some(family_index));
                    if already_present {
                        continue;
                    }
                    let added = if is_new_key {
                        size_of::<UniCase<String>>()
                            .saturating_add(size_of::<Vec<u32>>())
                            .saturating_add(alias_key.as_ref().len())
                            .saturating_add(size_of::<u32>())
                    } else {
                        size_of::<u32>()
                    };
                    metadata_used = metadata_used.saturating_add(added);
                    check_limit(ResourceKind::MetadataBytes, metadata_used, limit)?;
                    map.entry(alias_key).or_default().push(family_index);
                }
            }
        }
    }
    Ok(BoundedAliasIndex {
        aliases: map,
        metadata_bytes: metadata_used,
    })
}

#[derive(Clone, Copy)]
struct FaceStyle {
    weight: Weight,
    stretch: Stretch,
    style: Style,
}

fn variation_key(variations: &[FontVariation]) -> Vec<([u8; 4], u32)> {
    variations
        .iter()
        .map(|axis| (axis.tag, axis.value.to_bits()))
        .collect()
}

fn fvar_axis_tags(face: &IDWriteFontFace) -> Vec<crate::face::VariationAxis> {
    let Some(table) = FontTable::read(face, b"fvar") else {
        return Vec::new();
    };
    let Some(parsed) = FvarTable::parse(table.bytes()) else {
        return Vec::new();
    };
    crate::face::parse_fvar_table_axes(parsed)
}

fn dwrite_stretch_to_css(stretch: DWRITE_FONT_STRETCH) -> Stretch {
    match stretch.0 {
        1 => Stretch::UltraCondensed,
        2 => Stretch::ExtraCondensed,
        3 => Stretch::Condensed,
        4 => Stretch::SemiCondensed,
        6 => Stretch::SemiExpanded,
        7 => Stretch::Expanded,
        8 => Stretch::ExtraExpanded,
        9 => Stretch::UltraExpanded,
        _ => Stretch::Normal,
    }
}

fn dwrite_style_to_css(style: DWRITE_FONT_STYLE) -> Style {
    match style {
        DWRITE_FONT_STYLE_ITALIC => Style::Italic,
        DWRITE_FONT_STYLE_OBLIQUE => Style::Oblique,
        _ => Style::Normal,
    }
}

fn read_localized_string_at(strings: &IDWriteLocalizedStrings, index: u32) -> Option<String> {
    // SAFETY: `strings` is live and `index < GetCount()`.
    let len = unsafe { strings.GetStringLength(index) }.ok()? as usize;
    let buf_len = len.checked_add(1)?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(buf_len).ok()?;
    buf.resize(buf_len, 0);
    unsafe { strings.GetString(index, &mut buf) }.ok()?;
    String::from_utf16(&buf[..len]).ok()
}

fn read_locale_name_at(strings: &IDWriteLocalizedStrings, index: u32) -> Option<String> {
    // SAFETY: `strings` is live and `index < GetCount()`.
    let len = unsafe { strings.GetLocaleNameLength(index) }.ok()? as usize;
    if len == 0 {
        return None;
    }
    let buf_len = len.checked_add(1)?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(buf_len).ok()?;
    buf.resize(buf_len, 0);
    unsafe { strings.GetLocaleName(index, &mut buf) }.ok()?;
    String::from_utf16(&buf[..len])
        .ok()
        .filter(|locale| !locale.is_empty())
}

fn read_localized_family_names(
    strings: &IDWriteLocalizedStrings,
    base_bytes: usize,
    max_metadata_bytes: usize,
) -> Result<Vec<LocalizedFamilyName>, FontError> {
    let count = unsafe { strings.GetCount() };
    let mut out = Vec::new();
    let mut used = base_bytes;
    for i in 0..count {
        let Some(name) = read_localized_string_at(strings, i).filter(|s| !s.is_empty()) else {
            continue;
        };
        let language = read_locale_name_at(strings, i);
        used = used
            .saturating_add(size_of::<LocalizedFamilyName>())
            .saturating_add(name.len())
            .saturating_add(language.as_deref().map_or(0, str::len));
        check_limit(ResourceKind::MetadataBytes, used, max_metadata_bytes)?;
        out.push(LocalizedFamilyName {
            name,
            language,
            kind: FamilyNameKind::Legacy,
        });
    }
    Ok(out)
}

fn read_informational_string(
    font: &IDWriteFont,
    id: windows::Win32::Graphics::DirectWrite::DWRITE_INFORMATIONAL_STRING_ID,
) -> Option<String> {
    let mut strings = None;
    let mut exists = Default::default();
    // SAFETY: `font` is live and output pointers are writable.
    unsafe { font.GetInformationalStrings(id, &mut strings, &mut exists) }.ok()?;
    if !exists.as_bool() {
        return None;
    }
    let strings = strings?;
    if unsafe { strings.GetCount() } == 0 {
        return None;
    }
    read_localized_string_at(&strings, 0).filter(|s| !s.is_empty())
}

fn rendered_style(face: &IDWriteFontFace, variations: &[FontVariation]) -> (f32, f32, Style) {
    // Rank the physical outlines using OS/2, post, and explicit variation axes.
    // DirectWrite can report simulated attributes that differ from those outlines.
    let os2 = FontTable::read(face, b"OS/2");
    let os2 = os2
        .as_ref()
        .and_then(|table| sfnt::parse_os2(table.bytes()));
    let mut style = match os2.map(|table| table.style) {
        Some(Style::Italic) => Style::Italic,
        Some(Style::Oblique) => Style::Oblique,
        _ if FontTable::read(face, b"post")
            .is_some_and(|table| table.bytes().get(4..8).is_some_and(|angle| angle != [0; 4])) =>
        {
            Style::Italic
        }
        _ => Style::Normal,
    };
    let coordinate = |tag| {
        variations
            .iter()
            .find(|axis| axis.tag == tag)
            .map(|axis| axis.value)
    };
    if let Some(italic) = coordinate(*b"ital") {
        style = if italic >= 0.5 {
            Style::Italic
        } else {
            Style::Normal
        };
    }
    if style != Style::Italic
        && let Some(slant) = coordinate(*b"slnt")
    {
        style = if slant == 0.0 {
            Style::Normal
        } else {
            Style::Oblique
        };
    }
    let weight = coordinate(*b"wght")
        .unwrap_or_else(|| os2.map_or(400.0, |table| f32::from(table.weight.0)));
    let width = coordinate(*b"wdth")
        .unwrap_or_else(|| css_width(os2.map_or(Stretch::Normal, |table| table.width)));
    (weight, width, style)
}

impl FaceStyle {
    fn classic_weight(self) -> DWRITE_FONT_WEIGHT {
        DWRITE_FONT_WEIGHT(i32::from(self.weight.0.clamp(1, 999)))
    }

    fn classic_style(self) -> DWRITE_FONT_STYLE {
        match self.style {
            Style::Normal => DWRITE_FONT_STYLE_NORMAL,
            Style::Italic => DWRITE_FONT_STYLE_ITALIC,
            Style::Oblique => DWRITE_FONT_STYLE_OBLIQUE,
        }
    }

    fn axes(self) -> [DWRITE_FONT_AXIS_VALUE; 4] {
        // OpenType wdth uses percentages and slnt uses counterclockwise degrees.
        [
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                value: self.weight.0.clamp(1, 1000).into(),
            },
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_WIDTH,
                value: css_width(self.stretch),
            },
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_ITALIC,
                value: if self.style == Style::Italic {
                    1.0
                } else {
                    0.0
                },
            },
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_SLANT,
                value: if self.style == Style::Oblique {
                    -12.0
                } else {
                    0.0
                },
            },
        ]
    }
}

fn system_fallback(factory: &IDWriteFactory) -> Result<FallbackHandles, FontError> {
    let unavailable = || FontError::PlatformDiscoveryUnavailable {
        service: "DirectWrite",
    };
    // SAFETY: The shared factory is live and returns an owned fallback interface.
    unsafe {
        let fallback_factory = factory.cast::<IDWriteFactory2>().map_err(|error| {
            if error.code() == E_NOINTERFACE {
                unavailable()
            } else {
                failed("querying the fallback interface", error)
            }
        })?;
        let fallback = fallback_factory.GetSystemFontFallback().map_err(|error| {
            if optional_api_unavailable(&error) {
                unavailable()
            } else {
                failed("opening system fallback", error)
            }
        })?;
        let modern = fallback.cast().ok();
        Ok(FallbackHandles { fallback, modern })
    }
}

fn system_collection(
    factory: &IDWriteFactory,
    check_for_updates: bool,
) -> Result<IDWriteFontCollection, FontError> {
    // SAFETY: The factory is live and the out slot is writable. Prefer IDWriteFactory3 so
    // `check_for_updates` is always honored and COM object identity stays consistent across
    // refresh checks (IDWriteFactory6::GetSystemFontCollection omits `checkForUpdates`).
    unsafe {
        if let Ok(factory) = factory.cast::<IDWriteFactory3>() {
            let mut collection = None;
            factory
                .GetSystemFontCollection(false, &mut collection, check_for_updates)
                .map_err(|error| failed("opening the local system collection", error))?;
            collection.map(Into::into).ok_or_else(no_collection)
        } else {
            let mut collection = None;
            factory
                .GetSystemFontCollection(&mut collection, check_for_updates)
                .map_err(|error| failed("opening the system collection", error))?;
            collection.ok_or_else(no_collection)
        }
    }
}

fn no_collection() -> FontError {
    FontError::Platform("DirectWrite returned no system font collection".to_owned())
}

fn failed(action: &str, error: WinError) -> FontError {
    FontError::Platform(format!("DirectWrite failed while {action}: {error}"))
}

fn optional_api_unavailable(error: &WinError) -> bool {
    matches!(error.code(), E_NOTIMPL | DWRITE_E_UNSUPPORTEDOPERATION)
}

fn candidate_result<T>(result: WinResult<T>, action: &str) -> Result<Option<T>, FontError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.code(),
                DWRITE_E_NOFONT | DWRITE_E_REMOTEFONT | DWRITE_E_FILEFORMAT
            ) || optional_api_unavailable(&error) =>
        {
            Ok(None)
        }
        Err(error) => Err(failed(action, error)),
    }
}

fn local_font_face(font: &IDWriteFont) -> Result<Option<IDWriteFontFace>, FontError> {
    // SAFETY: The font is live and the newer locality getter has no additional inputs.
    unsafe {
        if let Ok(font3) = font.cast::<IDWriteFont3>()
            && font3.GetLocality() != DWRITE_LOCALITY_LOCAL
        {
            return Ok(None);
        }
        candidate_result(font.CreateFontFace(), "opening a local font face")
    }
}

fn unmapped_suffix(text: &str, position: u32, len: u32) -> Option<Range<u32>> {
    if !(1..len).contains(&position) {
        return None;
    }
    let mut offset = 0;
    for ch in text.chars() {
        offset += ch.len_utf16() as u32;
        if offset >= position {
            return (offset == position).then_some(position..len);
        }
    }
    None
}

fn file_face(
    matched: &MatchedFace,
    fallback_scale: f32,
    request: Option<GlyphFallback<'_>>,
    required_alias: Option<&str>,
    lazy: bool,
) -> Option<(PathBuf, PlatformFace)> {
    if !fallback_scale.is_finite() || fallback_scale <= 0.0 {
        return None;
    }
    let face = matched.native();
    let (path, last_write_time, pathless) = match local_file_reference(face) {
        Some((path, time)) => (path, time, None),
        None if lazy => (PathBuf::new(), 0, Some(face.clone())),
        None => return None,
    };
    // A simulated match still references a real file member. Names and variation axes
    // come from that physical face. The renderer never receives synthetic style flags.
    let names = FontTable::read(face, b"name")?;
    let names = Records::parse(names.bytes())?;
    if required_alias.is_some_and(|alias| !names.has_family_name(alias)) {
        return None;
    }
    if request.is_some_and(|request| !covers_cluster(face, request)) {
        return None;
    }
    let physical_name = |id| names.find_name(id, true, |_| true);
    let family =
        physical_name(name_id::TYPOGRAPHIC_FAMILY).or_else(|| physical_name(name_id::FAMILY))?;
    // SAFETY: The face is live and GetIndex identifies its member of the local file.
    let index = unsafe { face.GetIndex() };
    let hmtx = FontTable::read(face, b"hmtx")?;
    let hmtx = hmtx.bytes();
    // There are at most u16::MAX glyphs, each with at most four bytes of hmtx data.
    if hmtx.is_empty() || hmtx.len() > 4 * usize::from(u16::MAX) {
        return None;
    }
    let hvar = FontTable::try_read(face, b"HVAR").ok()?;
    let hvar = hvar.as_ref().map(FontTable::bytes);
    let avar = FontTable::try_read(face, b"avar").ok()?;
    let avar = avar.as_ref().map(FontTable::bytes);
    let dwrite_identity = (!lazy).then(|| DwriteFileIdentity {
        last_write_time,
        hmtx_len: hmtx.len(),
        hvar_len: hvar.map(<[u8]>::len),
        avar_len: avar.map(<[u8]>::len),
        metrics_digest: Sha256::new()
            .chain_update(hmtx)
            .chain_update(hvar.unwrap_or_default())
            .chain_update(avar.unwrap_or_default())
            .finalize()
            .into(),
    });
    let (variations, fvar_digest) = variations(matched)?;
    let location_identity = lazy.then(|| {
        let digest = |data: &[u8]| (data.len(), Sha256::digest(data).into());
        Arc::new(super::DwriteLocationIdentity {
            last_write_time,
            metrics: [Some(digest(hmtx)), hvar.map(digest), avar.map(digest)],
            fvar: fvar_digest,
        })
    });
    Some((
        path,
        PlatformFace {
            location_metadata: if lazy {
                let (weight, width, style) = rendered_style(face, &variations);
                let families = names
                    .localized_families_bounded(
                        0,
                        FontLimits::default().max_metadata_bytes,
                        None,
                        Stage::Query,
                    )
                    .ok()?
                    .0;
                let monospaced = FontTable::read(face, b"post")
                    .and_then(|post| sfnt::parse_post_header(post.bytes()))
                    .is_some_and(|(_, mono)| mono);
                let head = FontTable::read(face, b"head");
                let os2 = FontTable::read(face, b"OS/2");
                Some(Arc::new(FaceMetadata {
                    families,
                    post_script_name: physical_name(name_id::POST_SCRIPT_NAME),
                    weight: Weight(weight.round().clamp(1.0, 1000.0) as u16),
                    stretch: stretch_from_percentage(width),
                    style,
                    monospaced,
                    classification: crate::coverage::classify_lightweight(
                        head.as_ref().map(FontTable::bytes),
                        os2.as_ref().map(FontTable::bytes),
                        monospaced,
                    ),
                    color_tables: color_table_flags(face),
                    variation_axes: fvar_axis_tags(face),
                }))
            } else {
                None
            },
            pathless,
            location_identity,
            index,
            family,
            post_script_name: physical_name(name_id::POST_SCRIPT_NAME),
            other_families: Vec::new(),
            variations,
            fallback_scale,
            dwrite_identity,
            fvar_digest,
        },
    ))
}

fn local_file_reference(face: &IDWriteFontFace) -> Option<(PathBuf, u64)> {
    // SAFETY: The face owns the output file, the file owns the reference key, and the
    // path buffer includes a NUL slot.
    unsafe {
        if !matches!(
            face.GetType(),
            DWRITE_FONT_FACE_TYPE_TRUETYPE
                | DWRITE_FONT_FACE_TYPE_CFF
                | DWRITE_FONT_FACE_TYPE_OPENTYPE_COLLECTION
        ) {
            return None;
        }
        let mut count = 0;
        face.GetFiles(&mut count, None).ok()?;
        if count != 1 {
            return None;
        }
        let mut file = None;
        face.GetFiles(&mut count, Some(&mut file)).ok()?;
        let file = file?;
        let loader = file
            .GetLoader()
            .ok()?
            .cast::<IDWriteLocalFontFileLoader>()
            .ok()?;
        let mut key = ptr::null_mut();
        let mut key_len = 0;
        file.GetReferenceKey(&mut key, &mut key_len).ok()?;
        if key.is_null() || key_len == 0 {
            return None;
        }
        let len = loader.GetFilePathLengthFromKey(key, key_len).ok()? as usize;
        let mut path = vec![0; len.checked_add(1)?];
        loader.GetFilePathFromKey(key, key_len, &mut path).ok()?;
        let path = PathBuf::from(OsString::from_wide(&path[..len]));
        if !path.is_absolute() {
            return None;
        }
        // This timestamp belongs to the selected reference, even if the path is replaced.
        let time = loader.GetLastWriteTimeFromKey(key, key_len).ok()?;
        let last_write_time =
            (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Some((path, last_write_time))
    }
}

fn variations(matched: &MatchedFace) -> Option<(Vec<FontVariation>, Option<[u8; 32]>)> {
    let classic;
    let (instance, axis_matched) = match matched {
        MatchedFace::AxisMatched(face) => (Some(face), true),
        MatchedFace::Classic(face) => {
            classic = face.cast::<IDWriteFontFace5>().ok();
            (classic.as_ref(), false)
        }
    };
    let table = FontTable::read(matched.native(), b"fvar");
    let Some((data, table)) = table
        .as_ref()
        .map(FontTable::bytes)
        .and_then(|data| Some((data, FvarTable::parse(data)?)))
    else {
        return instance
            // SAFETY: The query only borrows the live face.
            .is_none_or(|instance| !unsafe { instance.HasVariations().as_bool() })
            .then(|| (Vec::new(), None));
    };
    if data.len() > MAX_FVAR_TABLE_BYTES {
        return None;
    }
    let mut values = if let Some(instance) = instance {
        // SAFETY: The face reports the required size before receiving the writable slice.
        let count = unsafe { instance.GetFontAxisValueCount() } as usize;
        let mut values = Vec::new();
        values.try_reserve_exact(count).ok()?;
        values.resize(count, DWRITE_FONT_AXIS_VALUE::default());
        unsafe { instance.GetFontAxisValues(&mut values) }.ok()?;
        Some(values)
    } else {
        None
    };
    let coordinates = physical_variations(table, values.as_deref_mut(), axis_matched)?;
    // A classic selection can leave coordinates to CSS while still binding the
    // admitted file to the variable resource selected by DirectWrite.
    Some((coordinates, Some(Sha256::digest(data).into())))
}

fn physical_variations(
    table: FvarTable<'_>,
    values: Option<&mut [DWRITE_FONT_AXIS_VALUE]>,
    axis_matched: bool,
) -> Option<Vec<FontVariation>> {
    let mut axes: Vec<_> = table.iter().collect();
    axes.sort_unstable_by_key(|axis| axis.tag);
    if axes.windows(2).any(|pair| pair[0].tag == pair[1].tag) {
        return None;
    }
    let Some(values) = values else {
        // Older DirectWrite can open a variable font's default without exposing its coordinates.
        return Some(Vec::new());
    };
    let mut instantiated = axis_matched;
    let mut variations = Vec::with_capacity(axes.len());
    values.sort_unstable_by_key(|value| value.axisTag.0);
    // DirectWrite also reports synthetic CSS axes. Only the physical fvar axes can
    // be instantiated by the renderer.
    for axis in axes {
        let tag = axis.tag;
        let value =
            match values.binary_search_by_key(&u32::from_le_bytes(tag), |value| value.axisTag.0) {
                Ok(index) => values[index].value,
                Err(_) if axis.min_value == axis.max_value => axis.default_value,
                Err(_) => return None,
            };
        if !value.is_finite() {
            return None;
        }
        let value = value.clamp(axis.min_value, axis.max_value);
        instantiated |= value != axis.default_value;
        variations.push(FontVariation {
            tag,
            value: value + 0.0,
        });
    }
    // The classic default lets the renderer derive weight from CSS. A matched instance
    // may deliberately choose the same design value, so keep its explicit coordinate.
    if !instantiated {
        variations.clear();
    }
    Some(variations)
}

fn emoji_presentation(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match chars.peek() {
            Some('\u{fe0e}') => {
                chars.next();
            }
            Some('\u{fe0f}') => return true,
            _ if ch == '\u{20e3}' || default_emoji_presentation(ch) => return true,
            _ => {}
        }
    }
    false
}

fn default_emoji_presentation(ch: char) -> bool {
    // Emoji_Presentation from Unicode emoji-data.txt, excluding text-default symbols.
    // https://www.unicode.org/Public/18.0.0/ucd/emoji/emoji-data.txt
    matches!(ch,
        '\u{231a}'..='\u{231b}'
        | '\u{23e9}'..='\u{23ec}'
        | '\u{23f0}'
        | '\u{23f3}'
        | '\u{25fd}'..='\u{25fe}'
        | '\u{2614}'..='\u{2615}'
        | '\u{2648}'..='\u{2653}'
        | '\u{267f}'
        | '\u{2693}'
        | '\u{26a1}'
        | '\u{26aa}'..='\u{26ab}'
        | '\u{26bd}'..='\u{26be}'
        | '\u{26c4}'..='\u{26c5}'
        | '\u{26ce}'
        | '\u{26d4}'
        | '\u{26ea}'
        | '\u{26f2}'..='\u{26f3}'
        | '\u{26f5}'
        | '\u{26fa}'
        | '\u{26fd}'
        | '\u{2705}'
        | '\u{270a}'..='\u{270b}'
        | '\u{2728}'
        | '\u{274c}'
        | '\u{274e}'
        | '\u{2753}'..='\u{2755}'
        | '\u{2757}'
        | '\u{2795}'..='\u{2797}'
        | '\u{27b0}'
        | '\u{27bf}'
        | '\u{2b1b}'..='\u{2b1c}'
        | '\u{2b50}'
        | '\u{2b55}'
        | '\u{1f004}'
        | '\u{1f0cf}'
        | '\u{1f18e}'
        | '\u{1f191}'..='\u{1f19a}'
        | '\u{1f1e6}'..='\u{1f1ff}'
        | '\u{1f201}'
        | '\u{1f21a}'
        | '\u{1f22f}'
        | '\u{1f232}'..='\u{1f236}'
        | '\u{1f238}'..='\u{1f23a}'
        | '\u{1f250}'..='\u{1f251}'
        | '\u{1f300}'..='\u{1f320}'
        | '\u{1f32d}'..='\u{1f335}'
        | '\u{1f337}'..='\u{1f37c}'
        | '\u{1f37e}'..='\u{1f393}'
        | '\u{1f3a0}'..='\u{1f3ca}'
        | '\u{1f3cf}'..='\u{1f3d3}'
        | '\u{1f3e0}'..='\u{1f3f0}'
        | '\u{1f3f4}'
        | '\u{1f3f8}'..='\u{1f43e}'
        | '\u{1f440}'
        | '\u{1f442}'..='\u{1f4fc}'
        | '\u{1f4ff}'..='\u{1f53d}'
        | '\u{1f54b}'..='\u{1f54e}'
        | '\u{1f550}'..='\u{1f567}'
        | '\u{1f57a}'
        | '\u{1f595}'..='\u{1f596}'
        | '\u{1f5a4}'
        | '\u{1f5fb}'..='\u{1f64f}'
        | '\u{1f680}'..='\u{1f6c5}'
        | '\u{1f6cc}'
        | '\u{1f6d0}'..='\u{1f6d2}'
        | '\u{1f6d5}'..='\u{1f6d9}'
        | '\u{1f6dc}'..='\u{1f6df}'
        | '\u{1f6eb}'..='\u{1f6ec}'
        | '\u{1f6f4}'..='\u{1f6fc}'
        | '\u{1f7e0}'..='\u{1f7eb}'
        | '\u{1f7f0}'
        | '\u{1f90c}'..='\u{1f93a}'
        | '\u{1f93c}'..='\u{1f945}'
        | '\u{1f947}'..='\u{1f9ff}'
        | '\u{1fa70}'..='\u{1fa7c}'
        | '\u{1fa80}'..='\u{1fac6}'
        | '\u{1fac8}'
        | '\u{1facc}'..='\u{1fadd}'
        | '\u{1fadf}'..='\u{1faeb}'
        | '\u{1faef}'..='\u{1fafa}')
}

pub(super) struct FamilyCoverage {
    cmap: Box<[u8]>,
    glyph_count: u16,
}

impl FamilyCoverage {
    fn read(face: &IDWriteFontFace, remaining: &mut usize) -> Option<Self> {
        if *remaining == 0 {
            return None;
        }
        let cmap = FontTable::read(face, b"cmap")?;
        let bytes = cmap.bytes();
        let left = remaining.checked_sub(bytes.len())?;
        sfnt::parse_cmap(bytes)?;
        let maxp = FontTable::read(face, b"maxp")?;
        let glyph_count = sfnt::parse_maxp_glyph_count(maxp.bytes())?.get();
        *remaining = left;
        // A small owned table avoids retaining DirectWrite face handles or re-reading the file.
        Some(Self {
            cmap: bytes.into(),
            glyph_count,
        })
    }

    pub(super) fn may_cover(&self, text: &str, rtl: bool, require_exact_variation: bool) -> bool {
        cluster::cmap_may_cover(
            &self.cmap,
            self.glyph_count,
            text,
            rtl,
            require_exact_variation,
        )
    }
}

fn covers_cluster(face: &IDWriteFontFace, request: GlyphFallback<'_>) -> bool {
    let [Some(head), Some(cmap), Some(maxp), os2] =
        [b"head", b"cmap", b"maxp", b"OS/2"].map(|tag| FontTable::read(face, tag))
    else {
        return false;
    };
    let os2 = os2.as_ref().map(FontTable::bytes);
    if !allows_font_tables(
        head.bytes(),
        os2,
        cmap.bytes(),
        maxp.bytes(),
        Some((request.text, request.rtl)),
    ) {
        return false;
    }
    sfnt::parse_maxp_glyph_count(maxp.bytes()).is_some_and(|maxp| {
        cluster::cmap_may_cover_with_os2(
            cmap.bytes(),
            os2,
            maxp.get(),
            request.text,
            request.rtl,
            request.require_exact_variation,
        )
    })
}

/// Access a pathless face through its loader solely to discover table ranges.
pub(crate) struct DirectoryStream(windows::Win32::Graphics::DirectWrite::IDWriteFontFileStream);

impl DirectoryStream {
    pub(crate) fn open(face: &IDWriteFontFace) -> Result<(Self, u64), FontError> {
        let error = |err| failed("opening the DirectWrite font stream", err);
        // SAFETY: the face owns the single file and the reference key lives through stream creation.
        unsafe {
            let mut count = 0;
            face.GetFiles(&mut count, None).map_err(error)?;
            if count != 1 {
                return Err(FontError::Platform("expected one SFNT stream".into()));
            }
            let mut file = None;
            face.GetFiles(&mut count, Some(&mut file)).map_err(error)?;
            let file =
                file.ok_or_else(|| FontError::Platform("missing DirectWrite file".into()))?;
            let mut key = ptr::null_mut();
            let mut len = 0;
            file.GetReferenceKey(&mut key, &mut len).map_err(error)?;
            let stream = file
                .GetLoader()
                .map_err(error)?
                .CreateStreamFromKey(key, len)
                .map_err(error)?;
            let size = stream.GetFileSize().map_err(error)?;
            Ok((Self(stream), size))
        }
    }

    pub(crate) fn read(&self, offset: u64, dest: &mut [u8]) -> Result<(), FontError> {
        if dest.is_empty() {
            return Ok(());
        }
        let mut data = ptr::null_mut();
        let mut context = ptr::null_mut();
        // SAFETY: a successful lease covers the requested range until ReleaseFileFragment.
        unsafe {
            self.0
                .ReadFileFragment(&mut data, offset, dest.len() as u64, &mut context)
                .map_err(|err| failed("reading the DirectWrite directory", err))?;
            if !data.is_null() {
                ptr::copy_nonoverlapping(data.cast::<u8>(), dest.as_mut_ptr(), dest.len());
            }
            self.0.ReleaseFileFragment(context);
        }
        if data.is_null() {
            return Err(FontError::Platform("missing DirectWrite fragment".into()));
        }
        Ok(())
    }
}

pub(crate) fn read_range(
    face: &IDWriteFontFace,
    tag: &[u8; 4],
    start: usize,
    dest: &mut [u8],
) -> Result<(), FontError> {
    let table = FontTable::try_read(face, tag)
        .map_err(|err| failed("reading a DirectWrite table", err))?
        .ok_or_else(|| FontError::Platform("missing DirectWrite table".into()))?;
    let range = start
        .checked_add(dest.len())
        .and_then(|end| table.bytes().get(start..end))
        .ok_or_else(|| FontError::Platform("truncated DirectWrite table".into()))?;
    dest.copy_from_slice(range);
    Ok(())
}

fn color_table_flags(face: &IDWriteFontFace) -> crate::face::ColorTableFlags {
    let mut flags = crate::face::ColorTableFlags::NONE;
    for tag in [*b"COLR", *b"CPAL", *b"sbix", *b"CBDT", *b"SVG "] {
        if FontTable::try_read(face, &tag).ok().flatten().is_some() {
            flags |= crate::face::ColorTableFlags::from_tag(tag);
        }
    }
    flags
}

struct FontTable<'a> {
    face: &'a IDWriteFontFace,
    context: *mut c_void,
    data: *const u8,
    size: usize,
}

impl Drop for FontTable<'_> {
    fn drop(&mut self) {
        // SAFETY: This face returned the context for an existing table, possibly NULL.
        unsafe { self.face.ReleaseFontTable(self.context) };
    }
}

impl<'a> FontTable<'a> {
    fn read(face: &'a IDWriteFontFace, tag: &[u8; 4]) -> Option<Self> {
        Self::try_read(face, tag).ok().flatten()
    }

    fn try_read(face: &'a IDWriteFontFace, tag: &[u8; 4]) -> WinResult<Option<Self>> {
        let mut data = ptr::null_mut();
        let mut size = 0;
        let mut context = ptr::null_mut();
        let mut exists = Default::default();
        // SAFETY: The output slots are writable and the resulting lease retains the face.
        unsafe {
            face.TryGetFontTable(
                u32::from_le_bytes(*tag),
                &mut data,
                &mut size,
                &mut context,
                &mut exists,
            )?;
        }
        if !exists.as_bool() {
            return Ok(None);
        }
        let table = Self {
            face,
            context,
            data: data.cast(),
            size: size as usize,
        };
        if table.data.is_null() || table.size > isize::MAX as usize {
            return Err(WinError::from_hresult(DWRITE_E_FILEFORMAT));
        }
        Ok(Some(table))
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: DirectWrite keeps the bounds-checked table live until the lease is dropped.
        unsafe { std::slice::from_raw_parts(self.data, self.size) }
    }
}

#[implement(IDWriteTextAnalysisSource)]
struct TextSource {
    text: Vec<u16>,
    locale: Vec<u16>,
    rtl: bool,
}

impl IDWriteTextAnalysisSource_Impl for TextSource_Impl {
    fn GetTextAtPosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        len: *mut u32,
    ) -> WinResult<()> {
        report_text(
            self.text.get(position as usize..).unwrap_or_default(),
            text,
            len,
        )
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        len: *mut u32,
    ) -> WinResult<()> {
        report_text(
            self.text.get(..position as usize).unwrap_or_default(),
            text,
            len,
        )
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        if self.rtl {
            DWRITE_READING_DIRECTION_RIGHT_TO_LEFT
        } else {
            DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
        }
    }

    fn GetLocaleName(&self, position: u32, len: *mut u32, locale: *mut *mut u16) -> WinResult<()> {
        if len.is_null() || locale.is_null() {
            return Err(WinError::from_hresult(E_POINTER));
        }
        // SAFETY: COM supplies writable output pointers. The source owns the NUL-terminated locale.
        unsafe {
            len.write((self.text.len() as u32).saturating_sub(position));
            locale.write(self.locale.as_ptr().cast_mut());
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        len: *mut u32,
        substitution: OutRef<'_, IDWriteNumberSubstitution>,
    ) -> WinResult<()> {
        if len.is_null() {
            return Err(WinError::from_hresult(E_POINTER));
        }
        substitution.write(None)?;
        // SAFETY: COM supplies a writable output pointer.
        unsafe { len.write((self.text.len() as u32).saturating_sub(position)) };
        Ok(())
    }
}

fn report_text(run: &[u16], text: *mut *mut u16, len: *mut u32) -> WinResult<()> {
    if text.is_null() || len.is_null() {
        return Err(WinError::from_hresult(E_POINTER));
    }
    let start = if run.is_empty() {
        ptr::null_mut()
    } else {
        run.as_ptr().cast_mut()
    };
    // SAFETY: COM supplies writable output pointers. DirectWrite reads the run while
    // the analysis source is live and never writes through the returned text pointer.
    unsafe {
        text.write(start);
        len.write(run.len() as u32);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod v051_tests {
    use super::*;
    use crate::control::NoopCheckpoint;
    use crate::query::FontQuery;
    use crate::test_font::{TempDir, font};
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FONT_FAMILY_MODEL_WEIGHT_STRETCH_STYLE,
        DWRITE_UNICODE_RANGE, IDWriteFactory5,
    };
    use windows_core::HSTRING;

    #[test]
    fn root_catalog_refresh_family_executes_pending_update_check_while_ops_stay_pinned() {
        let root = Catalog::new().unwrap();
        let limits = FontLimits::default();
        let req = FontQuery::default();
        let missing = "FonttideRootRefreshFamilyMissing-051";

        // Warm negative cache on root catalog, and pin a concurrent operation snapshot.
        let pinned_op = root.for_operation();
        let op_snap_before = pinned_op.snapshot().unwrap();
        assert!(
            root.family_candidates(
                &FamilyQuery::new(missing, &req, None),
                &limits,
                &NoopCheckpoint,
                &mut 0,
            )
            .unwrap()
            .0
            .is_empty()
        );
        assert!(!root.has_pending_update_check());

        // `refresh_family` on root must schedule an update check that a direct root query honors
        // and clears (no longer bypassed by an eagerly populated `pinned_snapshot`).
        root.refresh_family(missing, &NoopCheckpoint).unwrap();
        assert!(root.has_pending_update_check());

        // An already-pinned `for_operation()` child must stay on its stable snapshot without
        // clearing the root's pending update check.
        assert!(Arc::ptr_eq(&pinned_op.snapshot().unwrap(), &op_snap_before));
        assert!(root.has_pending_update_check());

        // A direct query on root executes the update check and clears it back to O(1) fast path.
        assert!(
            root.family_face_infos(missing, &limits, &NoopCheckpoint)
                .unwrap()
                .is_empty()
        );
        assert!(!root.has_pending_update_check());
    }

    #[test]
    fn lazy_fallback_uses_location_identity_timestamp_for_canonical_path_cache() {
        // SAFETY: Isolated DirectWrite factory returns an owned interface.
        let Ok(factory) =
            (unsafe { DWriteCreateFactory::<IDWriteFactory5>(DWRITE_FACTORY_TYPE_ISOLATED) })
        else {
            return;
        };
        let temp = TempDir::new();
        let path = temp.path().join("lazy-stamp.ttf");
        let family = "Fonttide Lazy Stamp";
        std::fs::write(&path, font(family, 400, &[('A', 1)])).unwrap();
        // SAFETY: Isolated DirectWrite factory and live COM handles stay scoped to this test.
        let catalog = unsafe {
            let builder = factory.CreateFontSetBuilder().unwrap();
            let wide_path = HSTRING::from(path.as_path());
            let file = factory.CreateFontFileReference(&wide_path, None).unwrap();
            builder.AddFontFile(&file).unwrap();
            let set = builder.CreateFontSet().unwrap();
            let collection: IDWriteFontCollection =
                if let Ok(f6) = factory.cast::<IDWriteFactory6>() {
                    f6.CreateFontCollectionFromFontSet(
                        &set,
                        DWRITE_FONT_FAMILY_MODEL_WEIGHT_STRETCH_STYLE,
                    )
                    .unwrap()
                    .into()
                } else {
                    factory
                        .CreateFontCollectionFromFontSet(&set)
                        .unwrap()
                        .into()
                };
            let fb_builder = factory.CreateFontFallbackBuilder().unwrap();
            let range = DWRITE_UNICODE_RANGE {
                first: u32::from('A'),
                last: u32::from('A'),
            };
            let fam_h = HSTRING::from(family);
            fb_builder
                .AddMapping(&[range], &[fam_h.as_ptr()], &collection, None, None, 1.0)
                .unwrap();
            Catalog::from_interfaces(None, collection, fb_builder.CreateFontFallback().unwrap())
        };

        let mut seen_lazy = 0usize;
        catalog
            .fallback_with_mode(
                true,
                "A".into(),
                None,
                None,
                DisplayDensity::Standard,
                &NoopCheckpoint,
                &mut |candidate| {
                    if let crate::platform::FontCandidate::File { expected, .. } = candidate {
                        assert!(expected.dwrite_identity.is_none());
                        assert!(expected.location_identity.is_some());
                    }
                    seen_lazy += 1;
                    Ok(None::<()>)
                },
            )
            .unwrap();
        assert_eq!(seen_lazy, 1);

        let mut seen_eager = 0usize;
        catalog
            .fallback_with_mode(
                false,
                "A".into(),
                None,
                None,
                DisplayDensity::Standard,
                &NoopCheckpoint,
                &mut |_| {
                    seen_eager += 1;
                    Ok(None::<()>)
                },
            )
            .unwrap();
        assert_eq!(seen_eager, 1);
        assert_eq!(
            catalog.canonicalize_call_count(),
            1,
            "lazy and eager fallback must share the same last_write_time canonical path cache key"
        );
    }

    #[test]
    fn family_face_infos_preserves_multi_instance_variable_faces_when_bahnschrift_installed() {
        let catalog = Catalog::new().unwrap();
        let infos = catalog
            .family_face_infos("Bahnschrift", &FontLimits::default(), &NoopCheckpoint)
            .unwrap();
        if infos.is_empty() {
            return;
        }
        assert!(
            infos.len() > 1,
            "multi-instance variable family Bahnschrift must not collapse into 1 face"
        );
    }
}
