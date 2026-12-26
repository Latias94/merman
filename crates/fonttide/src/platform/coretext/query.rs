//! Per-family Core Text matching; generic family resolution belongs to the caller.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex, RwLock},
};

use objc2_core_foundation::{
    CFArray, CFBoolean, CFComparisonResult, CFDictionary, CFMutableDictionary, CFNumber,
    CFRetained, CFString, CFStringCompareFlags, CFType,
};
#[cfg(target_os = "macos")]
use objc2_core_text::kCTFontCollectionDisallowAutoActivationOption;
use objc2_core_text::{
    CTFont, CTFontCollection, CTFontDescriptor, CTFontSymbolicTraits, CTFontUIFontType,
    kCTFontDownloadableAttribute, kCTFontDownloadedAttribute, kCTFontFamilyNameAttribute,
    kCTFontNameAttribute, kCTFontSymbolicTrait, kCTFontTraitsAttribute, kCTFontURLAttribute,
    kCTFontWeightTrait, kCTFontWidthTrait,
};
use unicase::UniCase;

use crate::budget::{FontByteBudget, FontLimits, ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{
    FamilyNameKind, FontStretch as Stretch, FontStyle as Style, FontWeight as Weight,
    LocalizedFamilyName,
};
use crate::names::{Records, has_post_script_name};
use crate::platform::{
    AvailablePlatformFace, FaceAvailability, PlatformFaceInfo,
    cache::{NegativeFamilyCache, SingleFlightCache},
    css_width, ranked_axis_faces, ranked_faces,
};
use crate::query::{missing_preferred_axes, style_rank};

use super::variations::MatchingAxes;
use super::{
    LOCAL_FONT_OPTIONS, NAME, NativeFace, checkpoint, font_path, is_admittable_font,
    is_last_resort, read_table, table_bytes,
};

pub(in crate::platform) struct SharedCollection {
    collection: CFRetained<CTFontCollection>,
    /// Exact `(PostScript name, POSIX file path)` membership of every available descriptor
    /// captured when this collection snapshot was opened (`Some(...)` for every pinned
    /// `CoreTextGeneration`, `None` only for transient live reappearance probes). Enforces
    /// generation-pinned membership across all Apple targets (macOS, iOS, iPadOS, watchOS,
    /// tvOS, visionOS) without relying on macOS-only family APIs.
    members: Option<HashSet<(String, String)>>,
    file_stamps: HashMap<String, crate::source::FileStampProbe>,
}

// SAFETY: `CTFontCollection` created by `CTFontCollectionCreateFromAvailableFonts` is an
// immutable Core Text snapshot; `matching_font_descriptors` and
// `matching_font_descriptors_for_family` are read-only queries and `CFRetain`/`CFRelease` are
// thread safe. No mutable AppKit/NSFontCollection alias is ever exposed.
unsafe impl Send for SharedCollection {}
unsafe impl Sync for SharedCollection {}

#[cfg(target_os = "macos")]
fn disallow_auto_activation_options() -> CFRetained<CFDictionary<CFString, CFNumber>> {
    // SAFETY: Immutable Core Text CFString constant on macOS.
    let local_only_key = unsafe { kCTFontCollectionDisallowAutoActivationOption };
    let enabled = CFNumber::new_i32(1);
    CFDictionary::from_slices(&[local_only_key], &[&*enabled])
}

impl SharedCollection {
    /// Opens an unpinned live available-fonts collection for lightweight reappearance probes.
    pub(in crate::platform) fn open() -> Self {
        #[cfg(target_os = "macos")]
        let collection = {
            let options = disallow_auto_activation_options();
            // SAFETY: Options dictionary holds live retained CF objects.
            unsafe { CTFontCollection::from_available_fonts(Some(options.as_opaque())) }
        };
        #[cfg(not(target_os = "macos"))]
        let collection = {
            // SAFETY: Available-fonts collection has no caller-owned borrows.
            unsafe { CTFontCollection::from_available_fonts(None) }
        };
        Self {
            collection,
            members: None,
            file_stamps: HashMap::new(),
        }
    }

    fn open_with_stamp(
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<(Self, u64), Error> {
        checkpoint(control, stage)?;
        let mut base = Self::open();
        let descriptors = base.matching_descriptors();
        let (stamp, members) = inventory_stamp_and_members(
            descriptors.as_deref(),
            &mut base.file_stamps,
            control,
            stage,
        )?;
        Ok((
            Self {
                collection: base.collection,
                file_stamps: base.file_stamps,
                members: Some(members),
            },
            stamp,
        ))
    }

    fn matching_descriptors(&self) -> Option<CFRetained<CFArray<CTFontDescriptor>>> {
        // SAFETY: `self.collection` is a live immutable CTFontCollection.
        let descriptors = unsafe { self.collection.matching_font_descriptors() }?;
        // SAFETY: Core Text returns an immutable CFArray of retained CTFontDescriptor objects.
        Some(unsafe { CFRetained::cast_unchecked(descriptors) })
    }

    fn contains_descriptor(&self, descriptor: &CTFontDescriptor) -> bool {
        let Some(members) = &self.members else {
            return true;
        };
        // SAFETY: The descriptor and Core Text attribute keys are live immutable CF objects.
        let family = unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|value| value.to_string())
            .unwrap_or_default();
        // Hidden `.`-prefixed system UI fonts are intentionally omitted from
        // `CTFontCollectionCreateFromAvailableFonts` and are immutable OS fonts.
        if family.starts_with('.') {
            return true;
        }
        // SAFETY: The descriptor and attribute key are live immutable CF objects.
        let Some(name) = (unsafe { descriptor.attribute(kCTFontNameAttribute) })
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|value| value.to_string())
        else {
            return false;
        };
        if name.is_empty() {
            return false;
        }
        let url = descriptor_posix_path(descriptor);
        members.contains(&(name, url))
    }

    fn family_descriptors(&self, family: &str) -> Vec<CFRetained<CTFontDescriptor>> {
        if family.is_empty() {
            return Vec::new();
        }
        #[cfg(target_os = "macos")]
        {
            let family_name = CFString::from_str(family);
            let options = disallow_auto_activation_options();
            // SAFETY: `self.collection`, `family_name`, and `options` are live CF objects.
            let Some(descriptors) = (unsafe {
                self.collection
                    .matching_font_descriptors_for_family(&family_name, Some(options.as_opaque()))
            }) else {
                return Vec::new();
            };
            // SAFETY: Core Text returns an immutable CFArray of retained CTFontDescriptor objects.
            let typed: CFRetained<CFArray<CTFontDescriptor>> =
                unsafe { CFRetained::cast_unchecked(descriptors) };
            typed.iter().collect()
        }
        #[cfg(not(target_os = "macos"))]
        {
            // `CTFontCollectionCreateMatchingFontDescriptorsForFamily` is macOS-only
            // (`CT_UNAVAILABLE(ios, watchos, tvos)`), so non-macOS Apple platforms query via
            // `CTFontCollection::with_font_descriptors` and filter by this snapshot's captured
            // descriptor membership to remain pinned to the active generation.
            family_descriptors(family)
                .into_iter()
                .flatten()
                .filter(|descriptor| self.contains_descriptor(descriptor))
                .collect()
        }
    }

    #[cfg(test)]
    fn without_member_for_test(&self, post_script_name: &str) -> Self {
        let mut members = self.members.clone().unwrap_or_default();
        members.retain(|(name, _)| name != post_script_name);
        Self {
            collection: self.collection.clone(),
            file_stamps: self.file_stamps.clone(),
            members: Some(members),
        }
    }
}

/// Immutable Core Text generation binding the retained available-fonts collection, its exact
/// inventory stamp, and the single-flight localized alias index built from that collection.
///
/// Pairing all three fields into a single generation object ensures `refresh()` checks and
/// transitions happen under one synchronization boundary, preventing a builder started on an
/// older collection from publishing aliases into a newer generation and detecting post-invalidation
/// generation drift even when historical `PlatformCatalog::inventory_stamp` happens to match.
struct CoreTextGeneration {
    collection: Arc<SharedCollection>,
    stamp: u64,
    aliases: Arc<SingleFlightCache<BoundedCoreTextAliases>>,
}

struct BoundedCoreTextAliases {
    aliases: HashMap<UniCase<String>, Vec<String>>,
    metadata_bytes: usize,
    built_stamp: u64,
}

#[derive(Default)]
struct MissingFamiliesState {
    generation: u64,
    cache: NegativeFamilyCache,
}

#[derive(Default)]
pub(in crate::platform) struct LocalizedAliasIndex {
    generation: Arc<RwLock<Option<Arc<CoreTextGeneration>>>>,
    missing_families: Mutex<MissingFamiliesState>,
    #[cfg(test)]
    alias_builds: Arc<std::sync::atomic::AtomicUsize>,
}

impl LocalizedAliasIndex {
    pub(in crate::platform) fn with_snapshot(
        collection: Arc<SharedCollection>,
        stamp: u64,
    ) -> Self {
        let generation = Arc::new(CoreTextGeneration {
            collection,
            stamp,
            aliases: Arc::new(SingleFlightCache::new()),
        });
        Self {
            generation: Arc::new(RwLock::new(Some(generation))),
            missing_families: Mutex::new(MissingFamiliesState::default()),
            #[cfg(test)]
            alias_builds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    pub(in crate::platform) fn recorded_stamp(
        &self,
        path: &Path,
        control: &dyn Checkpoint,
    ) -> Result<Option<crate::source::FileStamp>, Error> {
        let generation = self.current_generation(Some(control), Stage::Query)?;
        Ok(generation
            .collection
            .file_stamps
            .get(path.to_string_lossy().as_ref())
            .copied()
            .and_then(crate::source::FileStampProbe::stamp))
    }

    fn current_generation(
        &self,
        control: Option<&dyn Checkpoint>,
        stage: Stage,
    ) -> Result<Arc<CoreTextGeneration>, Error> {
        let existing = {
            let guard = self
                .generation
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.clone()
        };
        if let Some(generation) = existing {
            return Ok(generation);
        }
        let (collection, stamp) = SharedCollection::open_with_stamp(control, stage)?;
        let collection = Arc::new(collection);
        let mut guard = self
            .generation
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = guard.get_or_insert_with(|| {
            Arc::new(CoreTextGeneration {
                collection,
                stamp,
                aliases: Arc::new(SingleFlightCache::new()),
            })
        });
        Ok(Arc::clone(generation))
    }

    fn ready_aliases(&self) -> Option<Arc<BoundedCoreTextAliases>> {
        let generation = {
            let guard = self
                .generation
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.clone()
        };
        generation.and_then(|active| active.aliases.get())
    }

    /// Atomically verifies that any active generation matches `fresh_stamp` and advances to
    /// `fresh_collection` under a single lock boundary while preserving warm aliases for the
    /// same stamp. Returns `true` when the active generation differed from `fresh_stamp`
    /// (signaling callers to allocate an isolated new `CoreTextGeneration` without interrupting
    /// in-flight builders pinned to the old generation).
    pub(in crate::platform) fn reconcile_refresh(
        &self,
        fresh_collection: Arc<SharedCollection>,
        fresh_stamp: u64,
    ) -> bool {
        let mut guard = self
            .generation
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_ref() {
            Some(active) => {
                if active.stamp != fresh_stamp {
                    return true;
                }
                if active.collection.members != fresh_collection.members {
                    return true;
                }
                if let Some(built) = active.aliases.get()
                    && built.built_stamp != fresh_stamp
                {
                    return true;
                }
                let preserved_aliases = Arc::clone(&active.aliases);
                *guard = Some(Arc::new(CoreTextGeneration {
                    collection: fresh_collection,
                    stamp: fresh_stamp,
                    aliases: preserved_aliases,
                }));
                false
            }
            None => {
                *guard = Some(Arc::new(CoreTextGeneration {
                    collection: fresh_collection,
                    stamp: fresh_stamp,
                    aliases: Arc::new(SingleFlightCache::new()),
                }));
                false
            }
        }
    }

    /// Shares the retained Core Text generation (collection snapshot, stamp, and localized alias
    /// table) across operations while keeping the negative family miss cache operation-local so a
    /// font that was temporarily unregistered and later re-registered with the same inventory
    /// stamp is never hidden by a stale miss from an earlier operation.
    pub(in crate::platform) fn for_operation(&self) -> Self {
        Self {
            generation: Arc::clone(&self.generation),
            missing_families: Mutex::new(MissingFamiliesState::default()),
            #[cfg(test)]
            alias_builds: Arc::clone(&self.alias_builds),
        }
    }

    #[cfg(test)]
    pub(in crate::platform) fn alias_build_count(&self) -> usize {
        self.alias_builds.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(in crate::platform) fn has_generation(&self) -> bool {
        self.generation
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    #[cfg(test)]
    pub(in crate::platform) fn replace_generation_stamp_for_test(&self, stamp: u64) {
        let mut guard = self
            .generation
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let collection = guard
            .as_ref()
            .map(|active| Arc::clone(&active.collection))
            .unwrap_or_else(|| {
                Arc::new(
                    SharedCollection::open_with_stamp(None, Stage::Admission)
                        .expect("open Core Text snapshot")
                        .0,
                )
            });
        *guard = Some(Arc::new(CoreTextGeneration {
            collection,
            stamp,
            aliases: Arc::new(SingleFlightCache::new()),
        }));
    }

    #[cfg(test)]
    pub(in crate::platform) fn remove_member_for_test(&self, post_script_name: &str) {
        let mut guard = self
            .generation
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(active) = guard.as_ref() {
            let trimmed = Arc::new(active.collection.without_member_for_test(post_script_name));
            *guard = Some(Arc::new(CoreTextGeneration {
                collection: trimmed,
                stamp: active.stamp,
                aliases: Arc::clone(&active.aliases),
            }));
        }
    }

    pub(in crate::platform) fn clear_missing_families(&self) {
        let evicted = {
            let mut guard = self
                .missing_families
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.generation = guard.generation.wrapping_add(1);
            std::mem::take(&mut guard.cache)
        };
        drop(evicted);
    }

    pub(in crate::platform) fn remove_missing_family(&self, family: &str) {
        let mut guard = self
            .missing_families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.cache.remove_family(family) {
            guard.generation = guard.generation.wrapping_add(1);
        }
    }

    pub(in crate::platform) fn install_fresh_snapshot(
        &self,
        fresh_collection: Arc<SharedCollection>,
        fresh_stamp: u64,
    ) {
        let old = {
            let mut guard = self
                .generation
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.replace(Arc::new(CoreTextGeneration {
                collection: fresh_collection,
                stamp: fresh_stamp,
                aliases: Arc::new(SingleFlightCache::new()),
            }))
        };
        drop(old);
    }

    pub(in crate::platform) fn trim_caches(&self, aggressive: bool) {
        self.clear_missing_families();
        if aggressive {
            let active = {
                self.generation
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            };
            if let Some(active) = active {
                active.aliases.clear();
            }
        }
    }

    pub(in crate::platform) fn missing_family_names(&self) -> Vec<String> {
        self.missing_families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cache
            .names()
    }
}

fn has_instantiable_family_face(
    descriptors: &[CFRetained<CTFontDescriptor>],
    via_alias: Option<&str>,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    for descriptor in descriptors {
        control.check(Stage::Admission)?;
        let Some(font) = font_from_descriptor(descriptor, Some(control), Stage::Admission)? else {
            continue;
        };
        if let Some(alias) = via_alias {
            let matches_alias = read_table(&font, NAME, Some(control), Stage::Admission)?
                .as_deref()
                .map(table_bytes)
                .and_then(Records::parse)
                .is_some_and(|records| records.has_family_name(alias));
            if !matches_alias {
                continue;
            }
        }
        if NativeFace::from_font(
            font,
            Some(descriptor),
            MatchingAxes::default(),
            Some(control),
            Stage::Admission,
        )?
        .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn family_is_present(
    family: &str,
    live_collection: Option<&SharedCollection>,
    aliases: Option<&LocalizedAliasIndex>,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    control.check(Stage::Admission)?;
    if family.is_empty() {
        return Ok(false);
    }
    let lookup = |name: &str| -> Vec<CFRetained<CTFontDescriptor>> {
        match live_collection {
            Some(collection) => collection.family_descriptors(name),
            None => family_descriptors(name)
                .map(|descriptors| descriptors.iter().collect())
                .unwrap_or_default(),
        }
    };
    let descriptors = lookup(family);
    if !descriptors.is_empty() && has_instantiable_family_face(&descriptors, None, control)? {
        return Ok(true);
    }
    if let Some(built) = aliases.and_then(LocalizedAliasIndex::ready_aliases)
        && let Some(canonicals) = built.aliases.get(&UniCase::new(family.to_owned()))
    {
        for canonical in canonicals {
            control.check(Stage::Admission)?;
            let descriptors = lookup(canonical);
            if !descriptors.is_empty()
                && has_instantiable_family_face(&descriptors, Some(family), control)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn post_script_is_present(
    post_script_name: &str,
    control: &dyn Checkpoint,
) -> Result<bool, Error> {
    control.check(Stage::Admission)?;
    if post_script_name.is_empty() {
        return Ok(false);
    }
    Ok(match_post_script_name(
        post_script_name,
        None,
        Some(control),
        Stage::Admission,
        false,
    )?
    .is_some())
}

type CssStyle = (Weight, Stretch, Style);
type NativeStyle = (Option<Weight>, Stretch, Style);

#[derive(Clone)]
struct FaceAttributes {
    table: Option<CssStyle>,
    native: NativeStyle,
    axes: MatchingAxes,
    axis_tags: Vec<crate::face::VariationAxis>,
}

/// Offers the local family in CSS order, stopping when the caller accepts a face.
#[allow(clippy::too_many_arguments)]
pub(super) fn match_family<T>(
    lazy: bool,
    family: &str,
    style: CssStyle,
    preferred_axes: &[[u8; 4]],
    aliases: Option<&LocalizedAliasIndex>,
    max_metadata_bytes: usize,
    alias_metadata_bytes: &mut usize,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
    mut accept: impl FnMut(NativeFace) -> Result<Option<T>, Error>,
) -> Result<Option<T>, Error> {
    checkpoint(control, stage)?;
    let (descriptors, via_alias, index_meta) =
        resolve_family_descriptors(family, aliases, max_metadata_bytes, control, stage)?;
    *alias_metadata_bytes = (*alias_metadata_bytes).max(index_meta);
    checkpoint(control, stage)?;
    if descriptors.is_empty() {
        return Ok(None);
    }
    let mut candidates = Vec::new();
    for descriptor in descriptors {
        checkpoint(control, stage)?;
        let Some(font) = font_from_descriptor(&descriptor, control, stage)? else {
            continue;
        };
        if via_alias {
            let matches_alias = read_table(&font, NAME, control, stage)?
                .as_deref()
                .map(table_bytes)
                .and_then(Records::parse)
                .is_some_and(|records| records.has_family_name(family));
            if !matches_alias {
                continue;
            }
        }
        let native = descriptor_attributes(&descriptor).unwrap_or_else(|| native_attributes(&font));
        let table = table_attributes(&font, native.1, native.2, control, stage)?;
        candidates.push((
            (font, descriptor),
            FaceAttributes {
                table,
                native,
                axes: MatchingAxes::default(),
                axis_tags: Vec::new(),
            },
        ));
    }
    let (weight, stretch, _) = style;
    let width = css_width(stretch);
    for ((font, descriptor), attributes) in &mut candidates {
        let (axes, axis_tags) =
            MatchingAxes::for_font(font, descriptor, weight.0.into(), width, control, stage)?;
        attributes.axes = axes;
        attributes.axis_tags = axis_tags;
    }
    rank_family(
        candidates
            .into_iter()
            .map(|((font, descriptor), attributes)| {
                ((font, descriptor, attributes.axes), attributes)
            })
            .collect(),
        style,
        preferred_axes,
        |(font, descriptor, axes)| match NativeFace::from_font_with_coverage(
            font,
            Some(&descriptor),
            axes,
            control,
            stage,
            !lazy,
        )? {
            Some(face) => accept(face),
            None => Ok(None),
        },
    )
}

/// Matches a single installed face by exact PostScript name (`kCTFontNameAttribute`)
/// without auto-activation or directory scanning.
pub(super) fn match_post_script_name(
    post_script_name: &str,
    aliases: Option<&LocalizedAliasIndex>,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
    lazy: bool,
) -> Result<Option<NativeFace>, Error> {
    checkpoint(control, stage)?;
    // Pin the active `CoreTextGeneration` (recording its live inventory stamp) so PostScript-only
    // queries after explicit invalidation stay generation-aligned and detect drift on `refresh()`.
    let generation = match aliases {
        Some(aliases) => Some(aliases.current_generation(control, stage)?),
        None => None,
    };
    let Some(descriptors) = post_script_descriptors(post_script_name) else {
        return Ok(None);
    };
    checkpoint(control, stage)?;
    for descriptor in descriptors.iter() {
        checkpoint(control, stage)?;
        if let Some(active) = generation.as_ref()
            && !active.collection.contains_descriptor(&descriptor)
        {
            continue;
        }
        let Some(font) = font_from_descriptor(&descriptor, control, stage)? else {
            continue;
        };
        // Verify the physical `name` table carries the exact requested PostScript name ID 6
        // rather than accepting a Core Text named-instance synthesis whose physical ID 6 differs.
        let exact = read_table(&font, NAME, control, stage)?
            .as_deref()
            .map(table_bytes)
            .is_some_and(|names| has_post_script_name(names, post_script_name));
        if !exact {
            continue;
        }
        if let Some(face) = NativeFace::from_font_with_coverage(
            font,
            Some(&descriptor),
            MatchingAxes::default(),
            control,
            stage,
            !lazy,
        )? {
            return Ok(Some(face));
        }
    }
    Ok(None)
}

/// Opens an immutable Core Text available-fonts collection and computes its lightweight
/// inventory digest and descriptor membership without auto-activating or opening font files.
pub(super) fn open_snapshot(
    control: &dyn Checkpoint,
) -> Result<(Arc<SharedCollection>, u64), Error> {
    let (collection, stamp) = SharedCollection::open_with_stamp(Some(control), Stage::Admission)?;
    Ok((Arc::new(collection), stamp))
}

fn descriptor_posix_path(descriptor: &CTFontDescriptor) -> String {
    // SAFETY: The descriptor and Core Text attribute key are live immutable CF objects.
    unsafe { descriptor.attribute(kCTFontURLAttribute) }
        .and_then(|value| value.downcast::<objc2_core_foundation::CFURL>().ok())
        .and_then(|url| {
            url.file_system_path(objc2_core_foundation::CFURLPathStyle::CFURLPOSIXPathStyle)
        })
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn inventory_stamp_and_members(
    descriptors: Option<&CFArray<CTFontDescriptor>>,
    file_stamps: &mut HashMap<String, crate::source::FileStampProbe>,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<(u64, HashSet<(String, String)>), Error> {
    use crate::source::FileStampProbe;

    checkpoint(control, stage)?;
    let mut hash: u64 = 0xcbf29ce484222325;
    let mix = |hash: &mut u64, bytes: &[u8]| {
        for &byte in bytes {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(0x100000001b3);
        }
        *hash ^= 0xff;
        *hash = hash.wrapping_mul(0x100000001b3);
    };
    let Some(descriptors) = descriptors else {
        return Ok((hash, HashSet::new()));
    };
    mix(&mut hash, &(descriptors.len() as u64).to_le_bytes());
    let mut entries: Vec<(String, String, String, FileStampProbe)> =
        Vec::with_capacity(descriptors.len());
    let mut members: HashSet<(String, String)> = HashSet::with_capacity(descriptors.len());

    for (index, descriptor) in descriptors.iter().enumerate() {
        if index.is_multiple_of(64) {
            checkpoint(control, stage)?;
        }
        if !descriptor_is_available(&descriptor) {
            continue;
        }
        // SAFETY: The descriptor and Core Text attribute keys are immutable live CF objects.
        let name = unsafe { descriptor.attribute(kCTFontNameAttribute) }
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|value| value.to_string())
            .unwrap_or_default();
        // SAFETY: The descriptor and Core Text attribute key are live.
        let family = unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|value| value.to_string())
            .unwrap_or_default();
        let url = descriptor_posix_path(&descriptor);
        if !name.is_empty() {
            members.insert((name.clone(), url.clone()));
        }
        let stamp = if url.is_empty() {
            FileStampProbe::Other
        } else if let Some(&cached) = file_stamps.get(&url) {
            cached
        } else {
            let computed = crate::source::FileStamp::probe(Path::new(&url));
            file_stamps.insert(url.clone(), computed);
            computed
        };
        entries.push((name, family, url, stamp));
    }
    entries.sort_unstable_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    for (name, family, url, stamp) in entries {
        mix(&mut hash, name.as_bytes());
        mix(&mut hash, family.as_bytes());
        mix(&mut hash, url.as_bytes());
        match stamp {
            FileStampProbe::Present(stamp) => {
                mix(&mut hash, &[1u8]);
                mix(&mut hash, &stamp.len.to_le_bytes());
                mix(&mut hash, &stamp.dev.to_le_bytes());
                mix(&mut hash, &stamp.ino.to_le_bytes());
                mix(&mut hash, &stamp.ctime.to_le_bytes());
                mix(&mut hash, &stamp.ctime_nsec.to_le_bytes());
                if let Some(modified) = stamp.modified
                    && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
                {
                    mix(&mut hash, &dur.as_secs().to_le_bytes());
                    mix(&mut hash, &dur.subsec_nanos().to_le_bytes());
                }
            }
            // Sandboxed environments (e.g. iOS App Extensions) can consistently deny stat(2) on
            // Core Text font URLs while CTFontCopyTable remains valid. Hash a dedicated tag so
            // repeated refreshes yield an identical inventory stamp and keep warm caches intact.
            FileStampProbe::PermissionDenied => mix(&mut hash, &[2u8]),
            FileStampProbe::Missing => mix(&mut hash, &[3u8]),
            FileStampProbe::Other => mix(&mut hash, &[0u8]),
        }
    }
    checkpoint(control, stage)?;
    Ok((hash, members))
}

fn collect_availability_query_families(
    requested: &str,
    local_infos: &[PlatformFaceInfo],
    alias_canonicals: Option<&[String]>,
) -> Vec<String> {
    let mut queries = Vec::new();
    let mut push_unique = |name: &str| {
        if !name.is_empty()
            && !queries
                .iter()
                .any(|existing: &String| unicase::eq(existing.as_str(), name))
        {
            queries.push(name.to_owned());
        }
    };
    push_unique(requested);
    for info in local_infos {
        push_unique(&info.family);
    }
    if let Some(canonicals) = alias_canonicals {
        for canonical in canonicals {
            push_unique(canonical);
        }
    }
    queries
}

/// Enumerates lightweight metadata for local and downloadable faces in `family` without
/// auto-activating or downloading non-local assets.
pub(super) fn family_faces_with_availability(
    family: &str,
    aliases: Option<&LocalizedAliasIndex>,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Vec<AvailablePlatformFace>, Error> {
    let stage = Stage::Query;
    control.check(stage)?;
    let local_infos = family_face_infos(family, aliases, limits, preflight_bytes, control)?;
    let alias_canonicals = aliases
        .and_then(LocalizedAliasIndex::ready_aliases)
        .and_then(|built| built.aliases.get(&UniCase::new(family.to_owned())).cloned());
    let descriptor_queries =
        collect_availability_query_families(family, &local_infos, alias_canonicals.as_deref());
    let mut metadata_used = 0usize;
    let mut seen_ps: HashSet<String> = HashSet::new();
    let mut seen_nameless: HashSet<(UniCase<String>, Weight, Stretch, Style)> = HashSet::new();
    let mut faces = Vec::with_capacity(local_infos.len());
    for info in local_infos {
        metadata_used = metadata_used.saturating_add(info.owned_metadata_bytes());
        if let Some(ps) = &info.post_script_name {
            seen_ps.insert(ps.clone());
        }
        faces.push(AvailablePlatformFace {
            info,
            availability: FaceAvailability::Local,
        });
    }
    // Inspect non-local descriptors via descriptor attributes ONLY — never instantiate CTFont
    // so zero auto-activation or on-demand download can occur. Query both `family` and any
    // canonical families discovered via `LocalizedAliasIndex` / `local_infos` so localized
    // alias queries also surface downloadable weights.
    for query_family in &descriptor_queries {
        control.check(stage)?;
        let Some(descriptors) = family_descriptors(query_family) else {
            continue;
        };
        for descriptor in descriptors.iter() {
            control.check(stage)?;
            if descriptor_is_available(&descriptor) {
                continue;
            }
            // SAFETY: The descriptor and Core Text attribute keys are live immutable CF objects.
            let desc_family = unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }
                .and_then(|value| value.downcast::<CFString>().ok())
                .map(|value| value.to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| query_family.clone());
            if desc_family.is_empty() || is_last_resort(&desc_family) {
                continue;
            }
            // SAFETY: The descriptor and attribute key are live immutable CF objects.
            let post_script_name = unsafe { descriptor.attribute(kCTFontNameAttribute) }
                .and_then(|value| value.downcast::<CFString>().ok())
                .map(|value| value.to_string())
                .filter(|name| !name.is_empty() && !is_last_resort(name));
            if let Some(ps) = &post_script_name
                && !seen_ps.insert(ps.clone())
            {
                continue;
            }
            let (weight, stretch, style) = descriptor_attributes(&descriptor)
                .map(|(w, s, st)| (w.unwrap_or(Weight::NORMAL), s, st))
                .unwrap_or((Weight::NORMAL, Stretch::Normal, Style::Normal));
            if post_script_name.is_none()
                && !seen_nameless.insert((
                    UniCase::new(desc_family.clone()),
                    weight,
                    stretch,
                    style,
                ))
            {
                continue;
            }
            let info = PlatformFaceInfo {
                family: desc_family.clone(),
                families: vec![LocalizedFamilyName {
                    name: desc_family,
                    language: None,
                    kind: FamilyNameKind::Legacy,
                }],
                post_script_name,
                path: None,
                face_index: None,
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
    }
    Ok(faces)
}

/// Enumerates lightweight metadata for every admittable local face in `family` without
/// snapshotting full font tables.
pub(super) fn family_face_infos(
    family: &str,
    aliases: Option<&LocalizedAliasIndex>,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Vec<PlatformFaceInfo>, Error> {
    let stage = Stage::Query;
    control.check(stage)?;
    let (descriptors, via_alias, _) = resolve_family_descriptors(
        family,
        aliases,
        limits.max_metadata_bytes,
        Some(control),
        stage,
    )?;
    if descriptors.is_empty() {
        return Ok(Vec::new());
    }
    control.check(stage)?;
    let mut ttc_cache: HashMap<PathBuf, CachedFileIndex> = HashMap::new();
    let mut infos = Vec::new();
    let mut metadata_used = 0usize;
    for descriptor in descriptors {
        control.check(stage)?;
        let Some(font) = font_from_descriptor(&descriptor, Some(control), stage)? else {
            continue;
        };
        if !is_admittable_font(&font, Some(control), stage)? {
            continue;
        }
        // SAFETY: The font is live and both accessors return owned CFString values.
        let (native_family, native_ps_name) = unsafe {
            (
                font.family_name().to_string(),
                font.post_script_name().to_string(),
            )
        };
        if native_family.is_empty()
            || native_ps_name.is_empty()
            || is_last_resort(&native_family)
            || is_last_resort(&native_ps_name)
        {
            continue;
        }
        let name_data = read_table(&font, NAME, Some(control), stage)?;
        let Some(name_bytes) = name_data.as_deref().map(table_bytes) else {
            continue;
        };
        let Some(records) = Records::parse(name_bytes) else {
            continue;
        };
        if via_alias && !records.has_family_name(family) {
            continue;
        }
        // Mirror `NativeFace::from_font`: report the physical `name` ID 6 PostScript name
        // instead of a Core Text variable-instance synthesized name.
        let Some(post_script_name) =
            records.find_name(crate::sfnt::name_id::POST_SCRIPT_NAME, false, |name| {
                !is_last_resort(name)
            })
        else {
            continue;
        };
        let resolved_family = if records.has_family_name(&native_family) {
            native_family
        } else {
            records
                .find_name(crate::sfnt::name_id::TYPOGRAPHIC_FAMILY, false, |name| {
                    !is_last_resort(name)
                })
                .or_else(|| {
                    records.find_name(crate::sfnt::name_id::FAMILY, false, |name| {
                        !is_last_resort(name)
                    })
                })
                .unwrap_or(native_family)
        };
        let native = descriptor_attributes(&descriptor).unwrap_or_else(|| native_attributes(&font));
        let (table_weight, stretch, style) =
            table_attributes(&font, native.1, native.2, Some(control), stage)?.unwrap_or((
                native.0.unwrap_or(Weight::NORMAL),
                native.1,
                native.2,
            ));
        let (matching_axes, variation_axes) = MatchingAxes::for_font(
            &font,
            &descriptor,
            f32::from(table_weight.0),
            css_width(stretch),
            Some(control),
            stage,
        )?;
        let weight = matching_axes
            .weight
            .map(|value| Weight(value.round().clamp(1.0, 1000.0) as u16))
            .or(native.0.filter(|_| !variation_axes.is_empty()))
            .unwrap_or(table_weight);
        let (mut families, _) = records.localized_families_bounded(
            metadata_used,
            limits.max_metadata_bytes,
            Some(control),
            stage,
        )?;
        if families.is_empty() {
            families.push(LocalizedFamilyName {
                name: resolved_family.clone(),
                language: None,
                kind: FamilyNameKind::Legacy,
            });
        }
        let path = font_path(&font);
        let face_index = resolve_macos_face_index(
            path.as_deref(),
            Some(name_bytes),
            &post_script_name,
            limits,
            preflight_bytes,
            control,
            &mut ttc_cache,
        )?;
        let info = PlatformFaceInfo {
            family: resolved_family,
            families,
            post_script_name: Some(post_script_name),
            path,
            face_index,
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
        infos.push(info);
    }
    Ok(infos)
}

enum CachedFileIndex {
    SingleFace,
    Collection(Vec<(u32, Arc<[u8]>)>),
    Unreadable,
}

fn resolve_macos_face_index(
    path: Option<&Path>,
    live_name_table: Option<&[u8]>,
    post_script_name: &str,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
    cache: &mut HashMap<PathBuf, CachedFileIndex>,
) -> Result<Option<u32>, Error> {
    let Some(path) = path else {
        return Ok(None);
    };
    if !cache.contains_key(path) {
        let probed = probe_file_index(path, limits, preflight_bytes, control)?;
        cache.insert(path.to_path_buf(), probed);
    }
    let entry = cache.get(path).expect("inserted above");
    match entry {
        CachedFileIndex::SingleFace => Ok(Some(0)),
        CachedFileIndex::Unreadable => Ok(None),
        CachedFileIndex::Collection(members) => {
            if let Some(live) = live_name_table {
                let mut matches = members.iter().filter(|(_, bytes)| {
                    bytes.as_ref() == live
                        && (post_script_name.is_empty()
                            || has_post_script_name(bytes, post_script_name))
                });
                if let Some((index, _)) = matches.next() {
                    if matches.next().is_none() {
                        return Ok(Some(*index));
                    }
                    return Ok(None);
                }
            }
            if !post_script_name.is_empty() {
                let mut matches = members
                    .iter()
                    .filter(|(_, bytes)| has_post_script_name(bytes, post_script_name));
                if let Some((index, _)) = matches.next() {
                    if matches.next().is_none() {
                        return Ok(Some(*index));
                    }
                    return Ok(None);
                }
            }
            Ok(None)
        }
    }
}

fn probe_file_index(
    path: &Path,
    limits: &FontLimits,
    preflight_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<CachedFileIndex, Error> {
    const MAX_TTC_FACES: u32 = 512;
    const MAX_NAME_TABLE_BYTES: usize = 1024 * 1024;
    const CHUNK: usize = 64 * 1024;

    control.check(Stage::Query)?;
    let Ok(mut file) = fs::File::open(path) else {
        return Ok(CachedFileIndex::Unreadable);
    };
    let Ok(file_len) = file.metadata().map(|meta| meta.len()) else {
        return Ok(CachedFileIndex::Unreadable);
    };
    if file_len < 12 {
        return Ok(CachedFileIndex::Unreadable);
    }
    let reserve_and_read = |file: &mut fs::File,
                            offset: u64,
                            buf: &mut [u8],
                            preflight_bytes: &mut usize|
     -> Result<bool, Error> {
        control.check(Stage::Query)?;
        FontByteBudget::new(
            ResourceKind::SystemDiscoveryBytes,
            *preflight_bytes,
            limits.max_system_scan_bytes,
        )
        .check(buf.len() as u64)?;
        *preflight_bytes = preflight_bytes.saturating_add(buf.len());
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return Ok(false);
        }
        for chunk in buf.chunks_mut(CHUNK) {
            control.check(Stage::Query)?;
            if file.read_exact(chunk).is_err() {
                return Ok(false);
            }
        }
        Ok(true)
    };

    let mut header = [0u8; 12];
    if !reserve_and_read(&mut file, 0, &mut header, preflight_bytes)? {
        return Ok(CachedFileIndex::Unreadable);
    }
    if crate::sfnt::is_sfnt_version(&header[..4]) {
        return Ok(CachedFileIndex::SingleFace);
    }
    if &header[..4] != b"ttcf" {
        return Ok(CachedFileIndex::Unreadable);
    }
    let info = match crate::sfnt::read_ttc_directory_header(&header, file_len, |pos| {
        let mut word = [0u8; 4];
        match reserve_and_read(&mut file, pos, &mut word, preflight_bytes) {
            Ok(true) => Ok(u32::from_be_bytes(word)),
            Ok(false) => Err(None),
            Err(err) => Err(Some(err)),
        }
    }) {
        Ok(info) => info,
        Err(crate::sfnt::TtcError::Invalid(_) | crate::sfnt::TtcError::Reader(None)) => {
            return Ok(CachedFileIndex::Unreadable);
        }
        Err(crate::sfnt::TtcError::Reader(Some(err))) => return Err(err),
    };
    let count = info.count;
    if count == 0 || count > MAX_TTC_FACES || info.offsets_end().is_none_or(|end| end > file_len) {
        return Ok(CachedFileIndex::Unreadable);
    }
    let offsets_len = (count as usize).saturating_mul(4);
    let mut offset_bytes = Vec::new();
    if offset_bytes.try_reserve_exact(offsets_len).is_err() {
        return Ok(CachedFileIndex::Unreadable);
    }
    offset_bytes.resize(offsets_len, 0);
    if !reserve_and_read(
        &mut file,
        info.offsets_start,
        &mut offset_bytes,
        preflight_bytes,
    )? {
        return Ok(CachedFileIndex::Unreadable);
    }
    let mut members = Vec::new();
    if members.try_reserve_exact(count as usize).is_err() {
        return Ok(CachedFileIndex::Unreadable);
    }
    let mut shared_names: HashMap<(u64, usize), Arc<[u8]>> = HashMap::new();
    for (idx, chunk) in offset_bytes.as_chunks::<4>().0.iter().enumerate() {
        control.check(Stage::Query)?;
        let face_offset = u64::from(u32::from_be_bytes(*chunk));
        if face_offset.saturating_add(12) > file_len {
            continue;
        }
        let mut sfnt_header = [0u8; 12];
        if !reserve_and_read(&mut file, face_offset, &mut sfnt_header, preflight_bytes)? {
            continue;
        }
        if !crate::sfnt::is_sfnt_version(&sfnt_header[..4]) {
            continue;
        }
        let num_tables = usize::from(u16::from_be_bytes([sfnt_header[4], sfnt_header[5]]));
        let dir_bytes = num_tables.saturating_mul(16);
        if face_offset
            .saturating_add(12)
            .saturating_add(dir_bytes as u64)
            > file_len
        {
            continue;
        }
        let mut dir = Vec::new();
        if dir.try_reserve_exact(dir_bytes).is_err() {
            continue;
        }
        dir.resize(dir_bytes, 0);
        if !reserve_and_read(&mut file, face_offset + 12, &mut dir, preflight_bytes)? {
            continue;
        }
        let Some(record) = dir
            .as_chunks::<16>()
            .0
            .iter()
            .find(|rec| &rec[..4] == b"name")
        else {
            continue;
        };
        let table_offset = u64::from(u32::from_be_bytes(record[8..12].try_into().expect("u32")));
        let table_len = u32::from_be_bytes(record[12..16].try_into().expect("u32")) as usize;
        if table_len == 0
            || table_len > MAX_NAME_TABLE_BYTES
            || table_offset.saturating_add(table_len as u64) > file_len
        {
            continue;
        }
        let name_table = if let Some(cached) = shared_names.get(&(table_offset, table_len)) {
            Arc::clone(cached)
        } else {
            let mut buf = Vec::new();
            if buf.try_reserve_exact(table_len).is_err() {
                continue;
            }
            buf.resize(table_len, 0);
            if !reserve_and_read(&mut file, table_offset, &mut buf, preflight_bytes)? {
                continue;
            }
            let shared: Arc<[u8]> = Arc::from(buf);
            shared_names.insert((table_offset, table_len), Arc::clone(&shared));
            shared
        };
        members.push((idx as u32, name_table));
    }
    Ok(CachedFileIndex::Collection(members))
}

fn resolve_family_descriptors(
    family: &str,
    aliases: Option<&LocalizedAliasIndex>,
    max_metadata_bytes: usize,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<(Vec<CFRetained<CTFontDescriptor>>, bool, usize), Error> {
    checkpoint(control, stage)?;
    if family.is_empty() {
        return Ok((Vec::new(), false, 0));
    }
    // Always try the direct native Core Text family lookup FIRST so a temporarily unregistered
    // and re-registered font is discovered immediately and never shadowed by a stale miss entry.
    // When a `LocalizedAliasIndex` is provided, reuse its pinned `CoreTextGeneration` across the
    // entire query so direct matching, alias building, and canonical resolution stay aligned.
    let generation = match aliases {
        Some(cache) => Some(cache.current_generation(control, stage)?),
        None => None,
    };
    let direct = match generation.as_ref() {
        Some(active) => active.collection.family_descriptors(family),
        None => family_descriptors(family)
            .map(|descriptors| descriptors.iter().collect())
            .unwrap_or_default(),
    };
    if !direct.is_empty() {
        return Ok((direct, false, 0));
    }
    let (Some(aliases), Some(active)) = (aliases, generation) else {
        return Ok((Vec::new(), false, 0));
    };
    let key = UniCase::new(family.to_owned());
    let miss_gen = {
        let guard = aliases
            .missing_families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.cache.contains(&key) {
            drop(guard);
            let meta = if let Some(built) = active.aliases.get() {
                check_limit(
                    ResourceKind::MetadataBytes,
                    built.metadata_bytes,
                    max_metadata_bytes,
                )?;
                built.metadata_bytes
            } else {
                0
            };
            return Ok((Vec::new(), false, meta));
        }
        guard.generation
    };
    let (canonicals, meta_bytes) =
        lookup_localized_aliases(aliases, &active, &key, max_metadata_bytes, control, stage)?;
    if canonicals.is_empty() {
        let mut guard = aliases
            .missing_families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.generation == miss_gen {
            guard.cache.insert(key);
        }
        return Ok((Vec::new(), true, meta_bytes));
    }
    let mut resolved = Vec::new();
    for canonical in canonicals {
        checkpoint(control, stage)?;
        resolved.extend(active.collection.family_descriptors(&canonical));
    }
    Ok((resolved, true, meta_bytes))
}

fn lookup_localized_aliases(
    _cache: &LocalizedAliasIndex,
    generation: &CoreTextGeneration,
    key: &UniCase<String>,
    max_metadata_bytes: usize,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<(Vec<String>, usize), Error> {
    let built = generation.aliases.get_or_try_init(control, stage, || {
        #[cfg(test)]
        _cache
            .alias_builds
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        build_localized_alias_map(
            &generation.collection,
            generation.stamp,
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
    ))
}

fn build_localized_alias_map(
    collection: &SharedCollection,
    built_stamp: u64,
    limit: usize,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<BoundedCoreTextAliases, Error> {
    let mut map: HashMap<UniCase<String>, Vec<String>> = HashMap::new();
    let Some(descriptors) = collection.matching_descriptors() else {
        return Err(Error::Platform(
            "Core Text returned no available font descriptors".into(),
        ));
    };
    let mut metadata_used = 0usize;
    let mut seen_members: HashSet<(String, String)> = HashSet::new();
    for (index, descriptor) in descriptors.iter().enumerate() {
        if index.is_multiple_of(16) {
            checkpoint(control, stage)?;
        }
        if !descriptor_is_available(&descriptor) {
            continue;
        }
        // SAFETY: The descriptor and Core Text attribute keys are live immutable CF objects.
        let Some(canonical) = (unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) })
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|value| value.to_string())
        else {
            continue;
        };
        if canonical.is_empty() || canonical.starts_with('.') || is_last_resort(&canonical) {
            continue;
        }
        // Inspect every distinct local member (not only the first face per family) so aliases
        // carried only by Bold/Condensed/secondary members are still discovered.
        let ps_hint = unsafe { descriptor.attribute(kCTFontNameAttribute) }
            .and_then(|value| value.downcast::<CFString>().ok())
            .filter(|name| name.length() > 0);
        let Some(expected_name) = ps_hint else {
            continue;
        };
        let ps_hint_str = expected_name.to_string();
        if !seen_members.insert((canonical.clone(), ps_hint_str.clone())) {
            continue;
        }
        // Instantiate the local face directly and read only its `name` table; full admittability
        // (`head`/`hhea`/`maxp`/`cmap`) is enforced on the few faces matched by `match_family`,
        // `family_face_infos`, and `family_is_present`.
        // SAFETY: The matched descriptor is live; zero size and null matrix use its defaults.
        let font = unsafe {
            CTFont::with_font_descriptor_and_options(
                &descriptor,
                0.0,
                ptr::null(),
                LOCAL_FONT_OPTIONS,
            )
        };
        let Some(name_data) = read_table(&font, NAME, control, stage)? else {
            continue;
        };
        let name_bytes = table_bytes(&name_data);
        // Guard against silent Core Text substitution using the single `name` table read.
        // SAFETY: The font is live and the returned name is retained.
        let actual_name = unsafe { font.post_script_name() };
        if expected_name.compare(
            Some(&actual_name),
            CFStringCompareFlags::CompareCaseInsensitive,
        ) != CFComparisonResult::CompareEqualTo
            && !has_post_script_name(name_bytes, &ps_hint_str)
        {
            continue;
        }
        let Some(records) = Records::parse(name_bytes) else {
            continue;
        };
        let (localized_names, _) = records.localized_families_bounded(0, limit, control, stage)?;
        for localized in localized_names {
            if localized.name.is_empty()
                || is_last_resort(&localized.name)
                || unicase::eq(localized.name.as_str(), canonical.as_str())
            {
                continue;
            }
            let key = UniCase::new(localized.name);
            let is_new_key = !map.contains_key(&key);
            let already_has_canonical = map
                .get(&key)
                .is_some_and(|canonicals| canonicals.iter().any(|existing| existing == &canonical));
            if already_has_canonical {
                continue;
            }
            let added = if is_new_key {
                size_of::<UniCase<String>>()
                    .saturating_add(size_of::<Vec<String>>())
                    .saturating_add(size_of::<String>())
                    .saturating_add(key.as_ref().len())
                    .saturating_add(canonical.len())
            } else {
                size_of::<String>().saturating_add(canonical.len())
            };
            metadata_used = metadata_used.saturating_add(added);
            check_limit(ResourceKind::MetadataBytes, metadata_used, limit)?;
            map.entry(key).or_default().push(canonical.clone());
        }
    }
    Ok(BoundedCoreTextAliases {
        aliases: map,
        metadata_bytes: metadata_used,
        built_stamp,
    })
}

fn rank_family<T, R>(
    candidates: Vec<(T, FaceAttributes)>,
    (weight, stretch, style): CssStyle,
    preferred_axes: &[[u8; 4]],
    mut accept: impl FnMut(T) -> Result<Option<R>, Error>,
) -> Result<Option<R>, Error> {
    let mut weight_groups = HashMap::new();
    for (_, attributes) in &candidates {
        if let (Some(attributes), Some(weight)) = (attributes.table, attributes.native.0) {
            let (first, differs) = weight_groups.entry(attributes).or_insert((weight, false));
            *differs |= *first != weight;
        }
    }

    let has_axes = candidates
        .iter()
        .any(|(_, attributes)| attributes.axes.weight.is_some() || attributes.axes.width.is_some());
    let prepared: Vec<_> = candidates
        .into_iter()
        .map(|(candidate, attributes)| {
            let (native_weight, native_stretch, native_style) = attributes.native;
            let css = attributes.table.unwrap_or((
                native_weight.unwrap_or(Weight::NORMAL),
                native_stretch,
                native_style,
            ));
            let (mut face_weight, face_stretch, face_style) = css;
            // Kaiti's Regular, Bold and Black all report OS/2 weight 400. Keep exact
            // table weights unless Core Text distinguishes faces in the same class.
            if weight_groups.get(&css).is_some_and(|(_, differs)| *differs) {
                face_weight = native_weight.unwrap_or(face_weight);
            }
            let attainable_weight = attributes.axes.weight.unwrap_or(face_weight.0.into());
            let attainable_width = attributes
                .axes
                .width
                .unwrap_or_else(|| css_width(face_stretch));
            let missing_axes = missing_preferred_axes(preferred_axes, &attributes.axis_tags);
            (
                candidate,
                face_weight,
                face_stretch,
                face_style,
                attainable_weight,
                attainable_width,
                missing_axes,
            )
        })
        .collect();
    let ordered: Vec<T> = if preferred_axes.is_empty() {
        let candidates = prepared
            .into_iter()
            .map(
                |(
                    candidate,
                    face_weight,
                    face_stretch,
                    face_style,
                    attainable_weight,
                    attainable_width,
                    _,
                )| {
                    (
                        (candidate, attainable_weight, attainable_width, face_style),
                        face_weight,
                        face_stretch,
                        face_style,
                    )
                },
            )
            .collect();
        let ordered = ranked_faces(candidates, weight, stretch, style);
        // Prefer the existing exact style (including named instances) on a range tie.
        if has_axes {
            ranked_axis_faces(ordered, weight.0.into(), css_width(stretch), style)
        } else {
            ordered
                .into_iter()
                .map(|(candidate, ..)| candidate)
                .collect()
        }
    } else {
        let mut ranked = prepared;
        let requested_weight = f32::from(weight.0);
        let requested_width = css_width(stretch);
        ranked.sort_by_key(
            |&(
                _,
                face_weight,
                face_stretch,
                face_style,
                attainable_weight,
                attainable_width,
                missing_axes,
            )| {
                let attainable = style_rank(
                    requested_weight,
                    requested_width,
                    style,
                    attainable_weight,
                    attainable_width,
                    face_style,
                );
                let base = style_rank(
                    requested_weight,
                    requested_width,
                    style,
                    f32::from(face_weight.0),
                    css_width(face_stretch),
                    face_style,
                );
                // Preserve exact slant match first, then prefer faces exposing the requested custom
                // axes (for example `opsz`, `GRAD`) over static faces, then tie-break in CSS order.
                (attainable.2 > 0, missing_axes, attainable, base)
            },
        );
        ranked
            .into_iter()
            .map(|(candidate, ..)| candidate)
            .collect()
    };
    for candidate in ordered {
        if let Some(selected) = accept(candidate)? {
            return Ok(Some(selected));
        }
    }
    Ok(None)
}

/// A different CSS style may be available in the native choice's public family.
pub(super) fn fallback_family(font: &CTFont, style: CssStyle, unsupported: bool) -> Option<String> {
    let (weight, stretch, slant) = native_attributes(font);
    if !unsupported
        && weight.is_none_or(|weight| weight == style.0)
        && (stretch, slant) == (style.1, style.2)
    {
        return None;
    }
    // SAFETY: The retained font owns its family identity independently of the descriptor.
    let family = unsafe { font.family_name() }.to_string();
    (!family.is_empty() && !family.starts_with('.') && !is_last_resort(&family)).then_some(family)
}

/// Apple Core Text system UI font design styles corresponding to CSS Fonts 4 generic UI families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::platform) enum SystemUiDesign {
    /// `system-ui`, `-apple-system`, `ui-sans-serif` -> `kCTFontUIFontDesignDefault`.
    Default,
    /// `ui-serif` -> `kCTFontUIFontDesignSerif` (New York).
    Serif,
    /// `ui-rounded` -> `kCTFontUIFontDesignRounded` (SF Rounded).
    Rounded,
    /// `ui-monospace` -> `kCTFontUIFontDesignMonospaced` (SF Mono).
    Monospaced,
}

impl SystemUiDesign {
    pub(in crate::platform) fn from_family_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("system-ui")
            || name.eq_ignore_ascii_case("-apple-system")
            || name.eq_ignore_ascii_case("ui-sans-serif")
        {
            Some(Self::Default)
        } else if name.eq_ignore_ascii_case("ui-serif") {
            Some(Self::Serif)
        } else if name.eq_ignore_ascii_case("ui-rounded") {
            Some(Self::Rounded)
        } else if name.eq_ignore_ascii_case("ui-monospace") {
            Some(Self::Monospaced)
        } else {
            None
        }
    }

    /// Maps CSS Fonts 4 / Apple named UI families (`-apple-system`, `ui-sans-serif`, `ui-serif`,
    /// `ui-rounded`, `ui-monospace`) while keeping literal `FamilyName::Named("system-ui")`
    /// distinct from `GenericFamily::SystemUi`.
    pub(in crate::platform) fn from_named_ui_family(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("system-ui") {
            return None;
        }
        Self::from_family_name(name)
    }

    pub(in crate::platform) const fn canonical_name(self) -> &'static str {
        match self {
            Self::Default => "system-ui",
            Self::Serif => "ui-serif",
            Self::Rounded => "ui-rounded",
            Self::Monospaced => "ui-monospace",
        }
    }

    const fn coretext_design_name(self) -> &'static str {
        match self {
            Self::Default => "NSCTFontUIFontDesignDefault",
            Self::Serif => "NSCTFontUIFontDesignSerif",
            Self::Rounded => "NSCTFontUIFontDesignRounded",
            Self::Monospaced => "NSCTFontUIFontDesignMonospaced",
        }
    }
}

fn apply_ui_design(base: &CTFont, design: SystemUiDesign) -> Option<CFRetained<CTFont>> {
    if design == SystemUiDesign::Default {
        return None;
    }
    // SAFETY: `base` is a live retained CTFont; `font_descriptor` returns a retained descriptor.
    let base_desc = unsafe { base.font_descriptor() };
    let design_key = CFString::from_static_str("NSCTFontUIFontDesignTrait");
    let design_val = CFString::from_static_str(design.coretext_design_name());

    // Preserve existing traits (such as bold weight from EmphasizedSystem) while setting the
    // UI design trait so bold `ui-serif` / `ui-rounded` / `ui-monospace` resolve to bold faces.
    let merged_traits: Option<CFRetained<CFMutableDictionary>> =
        // SAFETY: `base_desc` and `kCTFontTraitsAttribute` are live immutable Core Foundation objects.
        if let Some(existing) = unsafe { base_desc.attribute(kCTFontTraitsAttribute) }
            && let Ok(dict) = existing.downcast::<CFDictionary>()
            // SAFETY: `dict` is a live Core Foundation dictionary with retain callbacks.
            && let Some(merged) = unsafe { CFMutableDictionary::new_copy(None, 0, Some(&dict)) }
        {
            // SAFETY: `merged` copies retain callbacks from `dict`; both CFString values are live.
            unsafe {
                CFMutableDictionary::set_value(
                    Some(&merged),
                    ptr::from_ref::<CFString>(&*design_key).cast(),
                    ptr::from_ref::<CFString>(&*design_val).cast(),
                );
            }
            Some(merged)
        } else {
            None
        };
    let fallback_traits = merged_traits
        .is_none()
        .then(|| CFDictionary::<CFString, CFString>::from_slices(&[&*design_key], &[&*design_val]));
    let traits_ref: &CFType = match (&merged_traits, &fallback_traits) {
        (Some(merged), _) => merged.as_ref(),
        (None, Some(fallback)) => fallback.as_ref(),
        (None, None) => unreachable!(),
    };
    // SAFETY: Immutable Core Text CFString constant.
    let traits_attr = unsafe { kCTFontTraitsAttribute };
    let attrs = CFDictionary::<CFString, CFType>::from_slices(&[traits_attr], &[traits_ref]);
    // SAFETY: `base_desc` and `attrs` are live retained CF objects.
    let designed_desc = unsafe { base_desc.copy_with_attributes(attrs.as_opaque()) };
    // SAFETY: `designed_desc` is live; null matrix preserves the descriptor's identity transform.
    let designed = unsafe {
        CTFont::with_font_descriptor_and_options(
            &designed_desc,
            0.0,
            ptr::null(),
            LOCAL_FONT_OPTIONS,
        )
    };
    Some(designed)
}

pub(super) fn system_ui(
    style: CssStyle,
    language: Option<&str>,
    control: Option<&dyn Checkpoint>,
) -> Result<Option<NativeFace>, Error> {
    system_ui_with_design(SystemUiDesign::Default, style, language, control)
}

pub(super) fn system_ui_with_design(
    design: SystemUiDesign,
    (weight, stretch, style): CssStyle,
    language: Option<&str>,
    control: Option<&dyn Checkpoint>,
) -> Result<Option<NativeFace>, Error> {
    let stage = Stage::Query;
    let ui_type = if weight.0 >= 600 {
        CTFontUIFontType::EmphasizedSystem
    } else {
        CTFontUIFontType::System
    };
    let language = language.map(CFString::from_str);
    checkpoint(control, stage)?;
    // SAFETY: The language string, when provided, is retained for the call.
    let base_font = unsafe { CTFont::new_ui_font_for_language(ui_type, 0.0, language.as_deref()) };
    checkpoint(control, stage)?;
    let Some(base_font) = base_font else {
        return Ok(None);
    };
    let designed_font = if design == SystemUiDesign::Default {
        None
    } else {
        checkpoint(control, stage)?;
        apply_ui_design(&base_font, design)
    };
    let mut traits = match stretch {
        Stretch::UltraCondensed
        | Stretch::ExtraCondensed
        | Stretch::Condensed
        | Stretch::SemiCondensed => CTFontSymbolicTraits::TraitCondensed,
        Stretch::SemiExpanded
        | Stretch::Expanded
        | Stretch::ExtraExpanded
        | Stretch::UltraExpanded => CTFontSymbolicTraits::TraitExpanded,
        Stretch::Normal => CTFontSymbolicTraits::empty(),
    };
    if style != Style::Normal {
        traits |= CTFontSymbolicTraits::TraitItalic;
    }
    let primary = designed_font.as_ref().unwrap_or(&base_font);
    let styled = if traits.is_empty() {
        None
    } else {
        checkpoint(control, stage)?;
        // SAFETY: The font is live and a null matrix preserves its transform. Core
        // Text looks within this localized UI font's family for the requested traits.
        unsafe { primary.copy_with_symbolic_traits(0.0, ptr::null(), traits, traits) }
    };
    let candidates = styled.into_iter().chain(designed_font).chain([base_font]);
    for font in candidates {
        let Some(face) = NativeFace::from_font(
            font,
            None,
            MatchingAxes {
                width: Some(css_width(stretch)),
                ..MatchingAxes::default()
            },
            control,
            stage,
        )?
        else {
            continue;
        };
        let eligible = if control.is_some() {
            face.check_eligibility_at(None, true, control, stage)?
        } else {
            face.implicit_eligible(None)
        };
        if eligible {
            return Ok(Some(face));
        }
    }
    Ok(None)
}

fn matching_descriptors(
    request: &CTFontDescriptor,
) -> Option<CFRetained<CFArray<CTFontDescriptor>>> {
    let requests = CFArray::from_objects(&[request]);
    #[cfg(target_os = "macos")]
    let descriptors = {
        // Match strictly against local installed fonts without auto-activation on macOS.
        let options = disallow_auto_activation_options();
        // SAFETY: The array contains retained descriptors and the option is a CFNumber.
        unsafe {
            let collection = CTFontCollection::with_font_descriptors(
                Some(requests.as_opaque()),
                Some(options.as_opaque()),
            );
            collection.matching_font_descriptors()
        }
    }?;
    #[cfg(not(target_os = "macos"))]
    let descriptors = {
        // iOS/iPadOS/watchOS/tvOS/visionOS CoreText does not export
        // `kCTFontCollectionDisallowAutoActivationOption`; local-only filtering is still
        // enforced by `descriptor_is_available` and `LOCAL_FONT_OPTIONS` on `CTFont` creation.
        // SAFETY: The array contains retained descriptors.
        unsafe {
            let collection =
                CTFontCollection::with_font_descriptors(Some(requests.as_opaque()), None);
            collection.matching_font_descriptors()
        }
    }?;
    // SAFETY: Core Text returns an immutable CFArray of retained CTFontDescriptor objects.
    Some(unsafe { CFRetained::cast_unchecked(descriptors) })
}

fn family_descriptors(family: &str) -> Option<CFRetained<CFArray<CTFontDescriptor>>> {
    if family.is_empty() {
        return None;
    }
    let family_name = CFString::from_str(family);
    // SAFETY: This is an immutable Core Text CFString constant.
    let family_key = unsafe { kCTFontFamilyNameAttribute };
    let attributes =
        CFDictionary::<CFString, CFString>::from_slices(&[family_key], &[&family_name]);
    // SAFETY: The key and its retained CFString value are valid descriptor attributes.
    let request = unsafe { CTFontDescriptor::with_attributes(attributes.as_opaque()) };
    matching_descriptors(&request)
}

fn post_script_descriptors(
    post_script_name: &str,
) -> Option<CFRetained<CFArray<CTFontDescriptor>>> {
    if post_script_name.is_empty() {
        return None;
    }
    let ps_name = CFString::from_str(post_script_name);
    // SAFETY: This is an immutable Core Text CFString constant.
    let name_key = unsafe { kCTFontNameAttribute };
    let attributes = CFDictionary::<CFString, CFString>::from_slices(&[name_key], &[&ps_name]);
    // SAFETY: The key and its retained CFString value are valid descriptor attributes.
    let request = unsafe { CTFontDescriptor::with_attributes(attributes.as_opaque()) };
    matching_descriptors(&request)
}

pub(super) fn descriptor_is_available(descriptor: &CTFontDescriptor) -> bool {
    let flag = |key| {
        // SAFETY: The descriptor and attribute key are live.
        unsafe { descriptor.attribute(key) }
            .and_then(|value| value.downcast::<CFBoolean>().ok())
            .is_some_and(|value| value.value())
    };
    // SAFETY: These keys are immutable Core Text constants.
    unsafe { !flag(kCTFontDownloadableAttribute) || flag(kCTFontDownloadedAttribute) }
}

pub(super) fn font_from_descriptor(
    descriptor: &CTFontDescriptor,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<Option<CFRetained<CTFont>>, Error> {
    checkpoint(control, stage)?;
    if !descriptor_is_available(descriptor) {
        return Ok(None);
    }

    // Compare the normalized descriptor's identity, not the input spelling:
    // Core Text owns case folding and recognition of localized names/aliases.
    // SAFETY: The descriptor is live; this accessor returns a retained CF object.
    let Some(expected_name) = (unsafe { descriptor.attribute(kCTFontNameAttribute) })
        .and_then(|name| name.downcast::<CFString>().ok())
        .filter(|name| name.length() > 0)
    else {
        return Ok(None);
    };
    // SAFETY: The matched descriptor is live; zero size and null matrix use its
    // defaults. The returned CTFont is retained independently of the descriptor.
    let font = unsafe {
        CTFont::with_font_descriptor_and_options(descriptor, 0.0, ptr::null(), LOCAL_FONT_OPTIONS)
    };
    checkpoint(control, stage)?;
    // SAFETY: The font is live and the returned name is retained.
    let actual_name = unsafe { font.post_script_name() };
    if expected_name.compare(
        Some(&actual_name),
        CFStringCompareFlags::CompareCaseInsensitive,
    ) != CFComparisonResult::CompareEqualTo
    {
        // A variation can change the reported name. Require the descriptor's
        // name in the physical SFNT to distinguish it from a substituted face.
        let name = read_table(&font, NAME, control, stage)?;
        if !name
            .as_deref()
            .map(table_bytes)
            .is_some_and(|names| has_post_script_name(names, &expected_name.to_string()))
        {
            return Ok(None);
        }
    }
    Ok(Some(font))
}

fn table_attributes(
    font: &CTFont,
    native_stretch: Stretch,
    native_style: Style,
    control: Option<&dyn Checkpoint>,
    stage: Stage,
) -> Result<Option<CssStyle>, Error> {
    let data = read_table(font, u32::from_be_bytes(*b"OS/2"), control, stage)?;
    let Some(table) = data
        .as_deref()
        .map(table_bytes)
        .and_then(crate::sfnt::parse_os2)
    else {
        return Ok(None);
    };
    // Some families mark every face as normal width in OS/2, including the
    // condensed Sukhumvit Set Thin. Preserve an explicit non-normal table width.
    let stretch = match table.width {
        Stretch::Normal => native_stretch,
        width => width,
    };
    let style = match table.style {
        // Some legacy fonts report italic only through native/post traits.
        Style::Normal => native_style,
        style => style,
    };
    Ok(Some((table.weight, stretch, style)))
}

fn descriptor_attributes(descriptor: &CTFontDescriptor) -> Option<NativeStyle> {
    // SAFETY: The descriptor is live and the attribute key is immutable.
    let traits = unsafe { descriptor.attribute(kCTFontTraitsAttribute) }?
        .downcast::<CFDictionary>()
        .ok()?;
    // SAFETY: A descriptor's traits use CFString keys and CF object values.
    let traits: CFRetained<CFDictionary<CFString, CFType>> =
        unsafe { CFRetained::cast_unchecked(traits) };
    // SAFETY: This is an immutable Core Text key for the symbolic trait bitset.
    let symbolic = traits
        .get(unsafe { kCTFontSymbolicTrait })?
        .downcast::<CFNumber>()
        .ok()?
        .as_i64()?;
    Some(trait_attributes(
        &traits,
        CTFontSymbolicTraits::from_bits_retain(symbolic as u32),
    ))
}

fn native_attributes(font: &CTFont) -> NativeStyle {
    // SAFETY: The font is retained and these accessors do not mutate it.
    let symbolic = unsafe { font.symbolic_traits() };
    // SAFETY: Core Text's immutable traits dictionary has CFString keys and CFType values.
    let traits: CFRetained<CFDictionary<CFString, CFType>> =
        unsafe { CFRetained::cast_unchecked(font.traits()) };
    trait_attributes(&traits, symbolic)
}

fn trait_attributes(
    traits: &CFDictionary<CFString, CFType>,
    symbolic: CTFontSymbolicTraits,
) -> NativeStyle {
    let style = if symbolic.contains(CTFontSymbolicTraits::TraitItalic) {
        Style::Italic
    } else {
        Style::Normal
    };
    let number = |key| {
        traits
            .get(key)?
            .downcast::<CFNumber>()
            .ok()?
            .as_f64()
            .filter(|value| value.is_finite())
    };
    // SAFETY: These are immutable Core Text trait keys.
    let (weight, width) = unsafe { (number(kCTFontWeightTrait), number(kCTFontWidthTrait)) };
    // Invert SkTypeface_mac_ct.cpp::SkCTFontCTWidthForCSSWidth's OS/2 class scale.
    let width = (width.unwrap_or(0.0) * 10.0 + 5.0).round().clamp(1.0, 9.0) as u16;
    (
        weight.map(css_weight),
        stretch_from_width_class(width),
        style,
    )
}

fn stretch_from_width_class(width: u16) -> Stretch {
    match width {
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

fn css_weight(weight: f64) -> Weight {
    // Skia 026cef465735b4dfb51bfd64b748017e902d2a67:
    // Invert SkCTFontGetNSFontWeightMapping's defaults for missing or ambiguous
    // OS/2 weights. CSS ranking consumes the converted weights.
    const WEIGHTS: [f64; 11] = [
        -1.00, -0.80, -0.60, -0.40, 0.00, 0.23, 0.30, 0.40, 0.56, 0.62, 1.00,
    ];
    for (index, pair) in WEIGHTS.windows(2).enumerate() {
        if weight <= pair[1] {
            let fraction = ((weight - pair[0]) / (pair[1] - pair[0])).clamp(0.0, 1.0);
            return Weight(((index as f64 + fraction) * 100.0).round().max(1.0) as u16);
        }
    }
    Weight(1000)
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString};
    use objc2_core_text::{
        CTFont, CTFontUIFontType, kCTFontDownloadableAttribute, kCTFontDownloadedAttribute,
    };

    use crate::control::{NoopCheckpoint, Stage};
    use crate::face::{FontStretch as Stretch, FontStyle as Style, FontWeight as Weight};
    use crate::platform::css_width;

    use super::super::named;
    use super::super::tests::fvar_table;
    use super::{
        CssStyle, FaceAttributes, MatchingAxes, NativeFace, css_weight, family_descriptors,
        font_from_descriptor, native_attributes, rank_family, system_ui,
    };

    #[test]
    fn system_ui_design_families_resolve_distinct_core_text_faces() {
        use super::{SystemUiDesign, system_ui_with_design};
        use crate::{Catalog, FontQuery, FontRegistry, NoopCheckpoint, PlatformCatalog};

        let regular = (Weight::NORMAL, Stretch::Normal, Style::Normal);
        let default_face = system_ui_with_design(SystemUiDesign::Default, regular, None, None)
            .unwrap()
            .expect("system-ui default face should resolve");
        let serif_face = system_ui_with_design(SystemUiDesign::Serif, regular, None, None)
            .unwrap()
            .expect("ui-serif face should resolve");
        let rounded_face = system_ui_with_design(SystemUiDesign::Rounded, regular, None, None)
            .unwrap()
            .expect("ui-rounded face should resolve");
        let mono_face = system_ui_with_design(SystemUiDesign::Monospaced, regular, None, None)
            .unwrap()
            .expect("ui-monospace face should resolve");

        assert_ne!(default_face.post_script_name, serif_face.post_script_name);
        assert_ne!(default_face.post_script_name, rounded_face.post_script_name);
        assert_ne!(default_face.post_script_name, mono_face.post_script_name);
        assert_ne!(serif_face.post_script_name, mono_face.post_script_name);

        // Bold weight must be preserved across UI design descriptors (either via a distinct
        // static bold PostScript face or a higher `wght` variation coordinate on variable UI fonts
        // such as New York).
        let bold = (Weight::BOLD, Stretch::Normal, Style::Normal);
        let bold_serif = system_ui_with_design(SystemUiDesign::Serif, bold, None, None)
            .unwrap()
            .expect("bold ui-serif face should resolve");
        assert!(
            bold_serif.post_script_name != serif_face.post_script_name
                || bold_serif.variations != serif_face.variations,
            "bold ui-serif must differ from regular ui-serif in face or variation coordinates: regular=({}, {:?}), bold=({}, {:?})",
            serif_face.post_script_name,
            serif_face.variations,
            bold_serif.post_script_name,
            bold_serif.variations,
        );

        // End-to-end FontRegistry::locate for CSS Fonts 4 UI family names.
        let platform = PlatformCatalog::open(&NoopCheckpoint).unwrap();
        let catalog = Catalog::builder()
            .with_platform(platform)
            .build(&NoopCheckpoint)
            .unwrap();
        let registry = FontRegistry::new(catalog);
        for name in [
            "-apple-system",
            "ui-sans-serif",
            "ui-serif",
            "ui-rounded",
            "ui-monospace",
        ] {
            let located = registry
                .locate(&FontQuery::new([name]), &NoopCheckpoint)
                .unwrap()
                .unwrap_or_else(|| panic!("Core Text UI design `{name}` should locate"));
            assert!(located.metadata().post_script_name.is_some());
        }
    }

    #[test]
    #[ignore = "requires the macOS system UI font catalog"]
    fn system_ui_matches_core_text_for_each_requested_language() {
        for tag in ["en", "zh-Hans", "zh-Hant", "ja", "ko"] {
            let language = CFString::from_str(tag);
            // SAFETY: The language is live and zero requests the system UI point size.
            let font = unsafe {
                CTFont::new_ui_font_for_language(CTFontUIFontType::System, 0.0, Some(&language))
            }
            .unwrap();
            let expected = NativeFace::from_font(
                font,
                None,
                MatchingAxes {
                    width: Some(css_width(Stretch::Normal)),
                    ..MatchingAxes::default()
                },
                None,
                Stage::Query,
            )
            .unwrap()
            .filter(|face| face.implicit_eligible(None));
            let actual = system_ui(
                (Weight::NORMAL, Stretch::Normal, Style::Normal),
                Some(tag),
                Some(&NoopCheckpoint),
            )
            .unwrap();
            assert_eq!(actual, expected, "{tag}");
            if tag == "en" {
                assert!(actual.unwrap().covers_cluster("A".into()));
            }
        }
    }

    #[test]
    #[ignore = "requires a registered macOS Arial face"]
    fn descriptor_matching_accepts_only_local_font_assets() {
        let face = named("Arial", Weight::NORMAL, Stretch::Normal, Style::Normal)
            .expect("registered Arial face");
        // SAFETY: The live font returns its retained descriptor.
        let descriptor = unsafe { face.font.font_descriptor() };
        assert!(
            font_from_descriptor(&descriptor, None, Stage::Query)
                .unwrap()
                .is_some()
        );
        // SAFETY: These keys are immutable Core Text constants.
        let keys = unsafe { [kCTFontDownloadableAttribute, kCTFontDownloadedAttribute] };
        for downloaded in [true, false] {
            let attributes = CFDictionary::from_slices(
                &keys,
                &[CFBoolean::new(true), CFBoolean::new(downloaded)],
            );
            // SAFETY: The descriptor and its new boolean attributes stay live through creation.
            let asset = unsafe { descriptor.copy_with_attributes(attributes.as_opaque()) };
            assert_eq!(
                font_from_descriptor(&asset, None, Stage::Query)
                    .unwrap()
                    .is_some(),
                downloaded,
                "asset downloaded: {downloaded}"
            );
        }
    }

    #[test]
    #[ignore = "requires macOS with registered Arial Regular, Bold, Italic and Bold Italic faces"]
    fn arial_missing_weights_follow_css_order_for_roman_and_italic() {
        for (style, regular, bold) in [
            (Style::Normal, "ArialMT", "Arial-BoldMT"),
            (Style::Italic, "Arial-ItalicMT", "Arial-BoldItalicMT"),
        ] {
            for (weight, expected) in [(400, regular), (500, regular), (600, bold), (700, bold)] {
                let font = named("Arial", Weight(weight), Stretch::Normal, style)
                    .expect("registered Arial family");
                assert_eq!(
                    font.post_script_name, expected,
                    "Arial CSS weight {weight}, style {style:?}"
                );
            }
        }

        let mixed_case = named("aRiAl", Weight::MEDIUM, Stretch::Normal, Style::Italic)
            .expect("family matching accepts case variants");
        assert_eq!(mixed_case.post_script_name, "Arial-ItalicMT");
    }

    #[test]
    fn unknown_family_does_not_select_a_substitute() {
        assert!(
            named(
                "FonttideMissingFamily-46da48fb3f884be4",
                Weight::NORMAL,
                Stretch::Normal,
                Style::Normal,
            )
            .is_none()
        );
    }

    #[test]
    #[ignore = "optional qualification with the system STIX Two Text variable fonts installed"]
    fn installed_stix_family_keeps_physical_identity_across_instances() {
        let root = std::path::Path::new("/System/Library/Fonts/Supplemental");
        for (style, file) in [
            (Style::Normal, "STIXTwoText.ttf"),
            (Style::Italic, "STIXTwoText-Italic.ttf"),
        ] {
            let path = root.join(file);
            if !path.is_file() {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let physical = crate::sfnt::ParsedFace::parse(&bytes, 0).unwrap();
            let Some(axis) = physical
                .table(b"fvar")
                .and_then(crate::sfnt::FvarTable::parse)
                .and_then(|table| table.iter().find(|axis| axis.tag == *b"wght"))
            else {
                continue;
            };
            let expected = physical
                .table(b"name")
                .and_then(crate::names::Records::parse)
                .and_then(|records| {
                    records.find_name(crate::sfnt::name_id::POST_SCRIPT_NAME, false, |_| true)
                })
                .expect("the physical STIX face has a PostScript name");
            for weight in [Weight::NORMAL, Weight::MEDIUM, Weight::BOLD] {
                let face = named("STIX Two Text", weight, Stretch::Normal, style)
                    .expect("the installed variable face is usable");
                assert_eq!(face.path.as_deref(), Some(path.as_path()));
                assert_eq!(face.post_script_name, expected, "{weight:?} {style:?}");
            }

            let base = named("STIX Two Text", Weight::NORMAL, Stretch::Normal, style).unwrap();
            let non_default = if axis.max_value > axis.default_value {
                axis.max_value
            } else {
                axis.min_value
            };
            let axis_id = CFNumber::new_i32(i32::from_be_bytes(*b"wght"));
            for value in [axis.default_value, non_default] {
                // SAFETY: The live descriptor and axis identifier describe this variable font.
                let descriptor = unsafe {
                    base.font
                        .font_descriptor()
                        .copy_with_variation(&axis_id, value.into())
                };
                let instance = font_from_descriptor(&descriptor, None, Stage::Query)
                    .unwrap()
                    .unwrap();
                let instance = NativeFace::from_font(
                    instance,
                    Some(&descriptor),
                    MatchingAxes::default(),
                    None,
                    Stage::Query,
                )
                .unwrap()
                .expect("the variable STIX instance is supported");
                assert!(instance.covers_cluster("A".into()));
                assert_eq!(instance.path.as_deref(), Some(path.as_path()));
                assert_eq!(instance.post_script_name, expected);
                // A descriptor copied from an installed font may omit a no-op axis change.
                // The effective coordinate then comes from the physical face's default.
                assert_eq!(
                    instance
                        .variations
                        .iter()
                        .find(|coord| coord.tag == *b"wght")
                        .map_or(axis.default_value, |coord| coord.value),
                    value
                );
                assert!(instance.matches_data(&bytes, 0, &NoopCheckpoint).unwrap());
            }
        }
    }

    #[test]
    fn ambiguous_table_weights_follow_native_traits() {
        let candidates =
            [("regular", 0.0), ("bold", 0.4), ("black", 0.62)].map(|(name, native_weight)| {
                let stretch = Stretch::Normal;
                let style = Style::Normal;
                let table = Some((Weight::NORMAL, stretch, style));
                let native = (Some(css_weight(native_weight)), stretch, style);
                (
                    name,
                    FaceAttributes {
                        table,
                        native,
                        axes: MatchingAxes::default(),
                        axis_tags: Vec::new(),
                    },
                )
            });

        for (weight, expected) in [
            (400, "regular"),
            (500, "regular"),
            (700, "bold"),
            (900, "black"),
        ] {
            assert_eq!(
                rank_family(
                    candidates.to_vec(),
                    (Weight(weight), Stretch::Normal, Style::Normal),
                    &[],
                    |candidate| Ok(Some(candidate)),
                )
                .unwrap(),
                Some(expected),
                "CSS weight {weight}"
            );
        }

        let mut tried = Vec::new();
        rank_family(
            candidates.to_vec(),
            (Weight::BOLD, Stretch::Normal, Style::Normal),
            &[],
            |candidate| {
                tried.push(candidate);
                Ok(None::<()>)
            },
        )
        .unwrap();
        assert_eq!(tried, ["bold", "black", "regular"]);
    }

    #[test]
    fn family_ranks_attainable_axes_without_overriding_style_or_named_instances() {
        let weight_table = fvar_table(&[(*b"wght", [100, 100, 900])]);
        let width_table = fvar_table(&[(*b"wdth", [100, 100, 200])]);
        let regular = (Weight(100), Stretch::Normal, Style::Normal);
        let bold = (Weight(700), Stretch::Normal, Style::Normal);
        let select =
            |table: &[u8], pinned, variable: CssStyle, fixed: CssStyle, request: CssStyle| {
                let (weight, stretch, _) = request;
                let axes = MatchingAxes::from_fvar(
                    crate::sfnt::FvarTable::parse(table).unwrap(),
                    weight.0.into(),
                    css_width(stretch),
                    |_| (pinned, None),
                );
                let attributes = |(weight, stretch, style), axes| FaceAttributes {
                    table: Some((weight, stretch, style)),
                    native: (Some(weight), stretch, style),
                    axes,
                    axis_tags: Vec::new(),
                };
                rank_family(
                    vec![
                        ("variable", attributes(variable, axes)),
                        ("static", attributes(fixed, MatchingAxes::default())),
                    ],
                    request,
                    &[],
                    |face| Ok(Some(face)),
                )
                .unwrap()
                .unwrap()
            };
        let semibold = (Weight(600), Stretch::Normal, Style::Normal);
        assert_eq!(
            select(&weight_table, None, regular, bold, semibold),
            "variable"
        );
        assert_eq!(select(&weight_table, None, regular, bold, bold), "static");
        assert_eq!(
            select(&weight_table, Some(200.0), regular, bold, semibold),
            "static"
        );
        let italic = (Weight(700), Stretch::Normal, Style::Italic);
        assert_eq!(
            select(
                &weight_table,
                None,
                regular,
                italic,
                (Weight(600), Stretch::Normal, Style::Italic)
            ),
            "static"
        );
        let expanded = (Weight(700), Stretch::ExtraExpanded, Style::Normal);
        assert_eq!(
            select(
                &width_table,
                None,
                regular,
                expanded,
                (Weight(700), Stretch::Expanded, Style::Normal)
            ),
            "variable"
        );
        // The width fixture starts at 100%; it cannot match a condensed request.
        let condensed = (Weight(700), Stretch::Condensed, Style::Normal);
        let semi_condensed = (Weight(700), Stretch::SemiCondensed, Style::Normal);
        assert_eq!(
            select(&width_table, None, regular, semi_condensed, condensed),
            "static"
        );
    }

    #[test]
    fn availability_queries_include_canonical_families_from_local_infos_and_aliases() {
        use super::collect_availability_query_families;
        use crate::platform::PlatformFaceInfo;

        let local = vec![PlatformFaceInfo {
            family: "Songti SC".to_owned(),
            families: Vec::new(),
            post_script_name: Some("STSongti-SC-Regular".to_owned()),
            path: None,
            face_index: None,
            weight: Weight::NORMAL,
            stretch: Stretch::Normal,
            style: Style::Normal,
            variation_axes: Vec::new(),
        }];
        let alias_targets = vec!["songti sc".to_owned(), "STSong".to_owned()];
        let queries = collect_availability_query_families("宋体-简", &local, Some(&alias_targets));
        assert_eq!(queries, vec!["宋体-简", "Songti SC", "STSong"]);
    }

    #[test]
    #[ignore = "optional qualification with the registered Sukhumvit Set collection"]
    fn condensed_native_face_is_ranked_by_width_before_weight() {
        let Some(descriptors) = family_descriptors("Sukhumvit Set") else {
            return;
        };
        if !descriptors
            .iter()
            .filter_map(|desc| font_from_descriptor(&desc, None, Stage::Query).unwrap())
            .any(|font| native_attributes(&font).1 == Stretch::Condensed)
        {
            return;
        }
        for (stretch, weight) in [
            (Stretch::Condensed, Weight::NORMAL),
            (Stretch::Normal, Weight(200)),
        ] {
            let face = named("Sukhumvit Set", weight, stretch, Style::Normal).unwrap();
            assert_eq!(
                native_attributes(&face.font).1,
                stretch,
                "{}",
                face.post_script_name
            );
        }
    }
}
