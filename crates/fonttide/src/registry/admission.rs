//! Validates a discovered source and prepares immutable bytes before publishing it.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{CandidateRequest, Pending, RegistryStats, ResidentEvictionPolicy, State};
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
use crate::platform::FontCandidate;
#[cfg(all(
    any(feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
use crate::source::{FileStamp, FileStampProbe};
use crate::{
    budget::{
        FontByteBudget, FontLimits, LimitExceeded, ResourceKind, check_limit, checked_cmap_bytes,
    },
    catalog::{Catalog, cmap_table, face_count},
    control::{Checkpoint, Stage},
    error::{Error, source_changed},
    face::{ContentDigest, FaceKey, FaceMetadata, FaceProvenance, FontData, ResolvedFace, digest},
    query::MatchSource,
};
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
use crate::{
    error::io_error,
    face::Variation,
    platform::PlatformFace,
    registry::platform_file::{self, OpenPlatformFont},
};
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    target_vendor = "apple"
))]
use crate::{
    platform::coretext::{self, NativeFace},
    query::FontQuery,
    registry::SelectionKey,
};
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
use crate::{
    scan::{ScannedDigest, ScannedFace, compute_probe_digest_from_bytes},
    source::{open_font_file, verify_font_file},
};

#[derive(Clone, Default)]
pub(super) struct Sources {
    pub(super) blobs: HashMap<ContentDigest, FontData>,
    aliases: HashMap<PathBuf, PathBuf>,
    files: HashMap<PathBuf, FileSnapshot>,
    path_faces: HashMap<(PathBuf, u32), PhysicalFace>,
    pub(super) snapshot_cache: super::location::SnapshotCache,
    pub(super) snapshot_charged_bytes: usize,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    native_faces: HashMap<(Option<PathBuf>, NativeFace), NativeEntry>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    registered: HashMap<FaceKey, Option<NativeFace>>,
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    target_vendor = "apple"
))]
#[derive(Clone)]
struct NativeEntry {
    face: ResolvedFace,
    /// `(cmap_bytes, charged_bytes)` when this entry owns a repackaged single-face admission.
    owned_repackaged: Option<(usize, usize)>,
    last_used: u64,
}

#[derive(Clone)]
enum FileSnapshot {
    Whole {
        data: FontData,
        #[cfg(feature = "platform-query")]
        stamp: Option<FileStamp>,
        last_used: u64,
    },
    Repackaged {
        stamp: FileStampProbe,
    },
}

impl FileSnapshot {
    #[cfg(feature = "platform-query")]
    fn whole(data: FontData, stamp: Option<FileStamp>) -> Self {
        Self::Whole {
            data,
            stamp,
            last_used: 0,
        }
    }

    #[cfg(not(feature = "platform-query"))]
    fn whole(data: FontData, _stamp: Option<FileStamp>) -> Self {
        Self::Whole { data, last_used: 0 }
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    fn repackaged(path: &Path) -> Self {
        Self::Repackaged {
            stamp: FileStamp::probe(path),
        }
    }

    fn repackaged_stamp(stamp: FileStampProbe) -> Self {
        Self::Repackaged { stamp }
    }

    #[cfg(any(feature = "platform-query", feature = "system-scan"))]
    fn stamp(&self) -> Option<FileStamp> {
        match self {
            #[cfg(feature = "platform-query")]
            Self::Whole { stamp, .. } => *stamp,
            #[cfg(not(feature = "platform-query"))]
            Self::Whole { .. } => None,
            Self::Repackaged { stamp } => stamp.stamp(),
        }
    }

    #[cfg(all(feature = "platform-query", not(target_family = "wasm")))]
    fn stamp_probe(&self) -> FileStampProbe {
        match self {
            Self::Whole { stamp, .. } => {
                stamp.map_or(FileStampProbe::Other, FileStampProbe::Present)
            }
            Self::Repackaged { stamp } => *stamp,
        }
    }

    fn as_whole(&self) -> Option<&FontData> {
        match self {
            Self::Whole { data, .. } => Some(data),
            Self::Repackaged { .. } => None,
        }
    }

    fn last_used(&self) -> Option<u64> {
        match self {
            Self::Whole { last_used, .. } => Some(*last_used),
            Self::Repackaged { .. } => None,
        }
    }

    fn touch(&mut self, tick: u64) {
        match self {
            Self::Whole { last_used, .. } => *last_used = tick,
            Self::Repackaged { .. } => {}
        }
    }
}

pub(super) struct EvictedSources {
    pub(super) paths: HashSet<PathBuf>,
    pub(super) faces: HashSet<FaceKey>,
    pub(super) dropped_blobs: Vec<FontData>,
    pub(super) dropped_snapshots: Vec<Arc<[u8]>>,
}

#[derive(Clone)]
struct PhysicalFace {
    data: FontData,
    index: u32,
    metadata: Arc<FaceMetadata>,
    cmap_bytes: usize,
    /// Non-zero when this face owns a repackaged/pruned standalone SFNT charge independent of a
    /// `FileSnapshot::Whole` file entry.
    owned_charged_bytes: usize,
    last_used: u64,
}

impl PhysicalFace {
    fn key(&self) -> FaceKey {
        FaceKey {
            content_digest: self.data.content_digest(),
            face_index: self.index,
        }
    }

    fn resolve(&self, provenance: FaceProvenance) -> ResolvedFace {
        ResolvedFace::new(
            self.data.clone(),
            self.index,
            Arc::clone(&self.metadata),
            provenance,
        )
    }
}

#[derive(Default)]
pub(super) struct EvictionPlan {
    pub(super) target_resident_bytes: Option<usize>,
    pub(super) freed_bytes: usize,
    pub(super) freed_files: usize,
    pub(super) freed_faces: usize,
    pub(super) freed_cmap_bytes: usize,
    pub(super) freed_metadata_bytes: usize,
    pub(super) evicted_paths: HashSet<PathBuf>,
    pub(super) evicted_faces: HashSet<FaceKey>,
}

#[derive(Default)]
pub(super) struct Admission {
    alias: Option<(PathBuf, PathBuf)>,
    new_file: Option<(PathBuf, FileSnapshot)>,
    new_blob: Option<FontData>,
    physical: Option<PhysicalFace>,
    physical_path: Option<(PathBuf, u32)>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    native: Option<((Option<PathBuf>, NativeFace), NativeEntry)>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    anonymous: bool,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    retained_probe_bytes: usize,
    charged_bytes: usize,
    metadata_bytes: usize,
    pub(super) eviction: Option<EvictionPlan>,
}

impl Sources {
    pub(super) fn commit(
        &mut self,
        admission: Admission,
        catalog: &Catalog,
        stats: &mut RegistryStats,
        tick: u64,
    ) {
        if let Some((alias, source)) = admission.alias {
            self.aliases.insert(alias, source);
        }
        if let Some((path, mut snapshot)) = admission.new_file {
            snapshot.touch(tick);
            if self.files.insert(path, snapshot).is_none() {
                stats.snapshot_files += 1;
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        if admission.anonymous {
            stats.snapshot_files += 1;
        }
        if let Some(data) = admission.new_blob {
            let digest = data.content_digest();
            if !catalog.0.blobs.contains_key(&digest) && !self.blobs.contains_key(&digest) {
                if !self
                    .snapshot_cache
                    .values()
                    .any(|entry| entry.digest == digest)
                {
                    stats.unique_resident_font_bytes += data.as_bytes().len();
                }
                self.blobs.insert(digest, data);
            }
        }
        if let Some(mut face) = admission.physical {
            let face_cmap_bytes = face.cmap_bytes;
            face.last_used = tick;
            let inserted = if let Some(key) = admission.physical_path {
                if let Some(snapshot) = self.files.get_mut(&key.0) {
                    snapshot.touch(tick);
                }
                self.path_faces.insert(key, face).is_none()
            } else {
                true
            };
            if inserted {
                stats.admitted_faces += 1;
                stats.snapshot_cmap_bytes =
                    stats.snapshot_cmap_bytes.saturating_add(face_cmap_bytes);
                stats.snapshot_metadata_bytes += admission.metadata_bytes;
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        if let Some((key, mut entry)) = admission.native {
            let face_key = entry.face.face_key();
            entry.last_used = tick;
            for existing in self.native_faces.values_mut() {
                if existing.face.face_key() == face_key {
                    existing.last_used = tick;
                }
            }
            self.native_faces.insert(key, entry);
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        {
            stats.preflight_bytes -= admission.retained_probe_bytes;
        }
        self.snapshot_charged_bytes = self
            .snapshot_charged_bytes
            .saturating_add(admission.charged_bytes);
        stats.resident_font_bytes += admission.charged_bytes;
    }

    pub(super) fn touch_face(&mut self, face: &ResolvedFace, tick: u64) {
        if let Some(path) = face.provenance().path() {
            let target = self.aliases.get(path).map(PathBuf::as_path).unwrap_or(path);
            if let Some(snapshot) = self.files.get_mut(target) {
                snapshot.touch(tick);
            }
            let face_key = face.face_key();
            for ((file_path, _), phys) in &mut self.path_faces {
                if file_path.as_path() == target
                    && phys.owned_charged_bytes > 0
                    && phys.key() == face_key
                {
                    phys.last_used = tick;
                }
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        {
            let face_key = face.face_key();
            for entry in self.native_faces.values_mut() {
                if entry.face.face_key() == face_key {
                    entry.last_used = tick;
                }
            }
        }
    }

    pub(super) fn take_cleared(&mut self, stats: &mut RegistryStats, catalog: &Catalog) -> Self {
        let evicted = std::mem::take(self);
        let catalog_stats = catalog.stats();
        stats.snapshot_files = 0;
        stats.admitted_faces = catalog_stats.initial_faces;
        stats.resident_font_bytes = catalog_stats.initial_resident_bytes;
        stats.unique_resident_font_bytes = catalog_stats.initial_resident_bytes;
        stats.snapshot_cmap_bytes = 0;
        stats.snapshot_metadata_bytes = 0;
        evicted
    }

    /// Computes a read-only preview of [`Self::evict_lru_to`] without mutating `self` or `stats`,
    /// so candidate admission can validate post-eviction budgets and commit eviction atomically
    /// only after the incoming face passes all validation, limit, and cancellation checks.
    pub(super) fn plan_evict_lru_to(
        &self,
        target_resident_bytes: usize,
        stats: &RegistryStats,
        catalog: &Catalog,
    ) -> EvictionPlan {
        let mut plan = EvictionPlan::default();
        let floor = catalog.stats().initial_resident_bytes;
        if stats.resident_font_bytes <= target_resident_bytes || stats.resident_font_bytes <= floor
        {
            return plan;
        }
        plan.target_resident_bytes = Some(target_resident_bytes);

        enum EvictUnit {
            Snapshot(super::location::SnapshotKey),
            File(PathBuf),
            PathFace((PathBuf, u32)),
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Native((Option<PathBuf>, NativeFace)),
        }

        let mut units: Vec<(u64, String, EvictUnit)> = self
            .snapshot_cache
            .iter()
            .map(|(key, snapshot)| {
                (
                    snapshot.last_used,
                    String::new(),
                    EvictUnit::Snapshot(key.clone()),
                )
            })
            .collect();
        for (path, snapshot) in &self.files {
            if let Some(last_used) = snapshot.last_used() {
                units.push((
                    last_used,
                    format!("f:{}", path.display()),
                    EvictUnit::File(path.clone()),
                ));
            }
        }
        for (key, face) in &self.path_faces {
            if face.owned_charged_bytes > 0 {
                units.push((
                    face.last_used,
                    format!("p:{}:{}", key.0.display(), key.1),
                    EvictUnit::PathFace(key.clone()),
                ));
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        for (key, entry) in &self.native_faces {
            if entry.owned_repackaged.is_some() {
                units.push((
                    entry.last_used,
                    format!(
                        "n:{}:{}",
                        key.0
                            .as_deref()
                            .map_or_else(String::new, |p| p.display().to_string()),
                        key.1.post_script_name
                    ),
                    EvictUnit::Native(key.clone()),
                ));
            }
        }
        units.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let mut simulated_charged = self.snapshot_charged_bytes;
        let mut simulated_resident = stats.resident_font_bytes;
        let mut removed_files: HashSet<PathBuf> = HashSet::new();
        let mut removed_path_faces: HashSet<(PathBuf, u32)> = HashSet::new();
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        let mut removed_native: HashSet<(Option<PathBuf>, NativeFace)> = HashSet::new();

        for (_, _, unit) in units {
            if simulated_resident <= target_resident_bytes {
                break;
            }
            match unit {
                EvictUnit::Snapshot(key) => {
                    let len = self.snapshot_cache[&key].bytes.len();
                    simulated_charged = simulated_charged.saturating_sub(len);
                    plan.freed_bytes = plan.freed_bytes.saturating_add(len);
                }
                EvictUnit::PathFace(key) => {
                    if !removed_path_faces.insert(key.clone()) {
                        continue;
                    }
                    let Some(face) = self.path_faces.get(&key) else {
                        continue;
                    };
                    plan.evicted_faces.insert(face.key());
                    plan.freed_faces = plan.freed_faces.saturating_add(1);
                    plan.freed_cmap_bytes = plan.freed_cmap_bytes.saturating_add(face.cmap_bytes);
                    plan.freed_metadata_bytes = plan.freed_metadata_bytes.saturating_add(
                        size_of::<FaceMetadata>().saturating_add(face.metadata.heap_bytes()),
                    );
                    simulated_charged = simulated_charged.saturating_sub(face.owned_charged_bytes);
                    plan.freed_bytes = plan.freed_bytes.saturating_add(face.owned_charged_bytes);
                    let path = &key.0;
                    let still_used = self
                        .path_faces
                        .keys()
                        .any(|k| k.0 == *path && !removed_path_faces.contains(k))
                        || {
                            #[cfg(all(
                                feature = "platform-query",
                                not(target_family = "wasm"),
                                target_vendor = "apple"
                            ))]
                            {
                                self.native_faces.keys().any(|other_key| {
                                    !removed_native.contains(other_key)
                                        && other_key.0.as_deref() == Some(path.as_path())
                                })
                            }
                            #[cfg(not(all(
                                feature = "platform-query",
                                not(target_family = "wasm"),
                                target_vendor = "apple"
                            )))]
                            {
                                false
                            }
                        };
                    if !still_used
                        && !removed_files.contains(path)
                        && matches!(self.files.get(path), Some(FileSnapshot::Repackaged { .. }))
                    {
                        removed_files.insert(path.clone());
                        plan.freed_files = plan.freed_files.saturating_add(1);
                        plan.evicted_paths.insert(path.clone());
                        for (alias, target) in &self.aliases {
                            if alias == path || target == path {
                                plan.evicted_paths.insert(alias.clone());
                            }
                        }
                    }
                }
                EvictUnit::File(path) => {
                    let Some(snapshot) = self.files.get(&path) else {
                        continue;
                    };
                    if !removed_files.insert(path.clone()) {
                        continue;
                    }
                    plan.freed_files = plan.freed_files.saturating_add(1);
                    if let Some(data) = snapshot.as_whole() {
                        let len = data.as_bytes().len();
                        simulated_charged = simulated_charged.saturating_sub(len);
                        plan.freed_bytes = plan.freed_bytes.saturating_add(len);
                    }
                    plan.evicted_paths.insert(path.clone());
                    for (alias, target) in &self.aliases {
                        if alias == &path || target == &path {
                            plan.evicted_paths.insert(alias.clone());
                        }
                    }
                    for (face_key, face) in &self.path_faces {
                        if face_key.0 == path && removed_path_faces.insert(face_key.clone()) {
                            plan.evicted_faces.insert(face.key());
                            plan.freed_faces = plan.freed_faces.saturating_add(1);
                            plan.freed_cmap_bytes =
                                plan.freed_cmap_bytes.saturating_add(face.cmap_bytes);
                            plan.freed_metadata_bytes = plan.freed_metadata_bytes.saturating_add(
                                size_of::<FaceMetadata>()
                                    .saturating_add(face.metadata.heap_bytes()),
                            );
                            if face.owned_charged_bytes > 0 {
                                simulated_charged =
                                    simulated_charged.saturating_sub(face.owned_charged_bytes);
                                plan.freed_bytes =
                                    plan.freed_bytes.saturating_add(face.owned_charged_bytes);
                            }
                        }
                    }
                    #[cfg(all(
                        feature = "platform-query",
                        not(target_family = "wasm"),
                        target_vendor = "apple"
                    ))]
                    {
                        let mut removed_repackaged_keys: HashSet<(Option<PathBuf>, FaceKey)> =
                            HashSet::new();
                        for (native_key, entry) in &self.native_faces {
                            if removed_native.contains(native_key) {
                                continue;
                            }
                            let (source_path, origin) = native_key;
                            let matches_path = source_path
                                .as_deref()
                                .is_some_and(|p| plan.evicted_paths.contains(p))
                                || origin
                                    .path
                                    .as_deref()
                                    .is_some_and(|p| plan.evicted_paths.contains(p));
                            if !matches_path {
                                continue;
                            }
                            removed_native.insert(native_key.clone());
                            let face_key = entry.face.face_key();
                            plan.evicted_faces.insert(face_key);
                            if let Some((cmap_bytes, charged_bytes)) = entry.owned_repackaged {
                                removed_repackaged_keys.insert((source_path.clone(), face_key));
                                plan.freed_faces = plan.freed_faces.saturating_add(1);
                                plan.freed_cmap_bytes =
                                    plan.freed_cmap_bytes.saturating_add(cmap_bytes);
                                plan.freed_metadata_bytes =
                                    plan.freed_metadata_bytes.saturating_add(
                                        size_of::<FaceMetadata>()
                                            .saturating_add(entry.face.metadata().heap_bytes()),
                                    );
                                simulated_charged = simulated_charged.saturating_sub(charged_bytes);
                                plan.freed_bytes = plan.freed_bytes.saturating_add(charged_bytes);
                            }
                        }
                        if !removed_repackaged_keys.is_empty() {
                            for (native_key, entry) in &self.native_faces {
                                if removed_repackaged_keys
                                    .contains(&(native_key.0.clone(), entry.face.face_key()))
                                {
                                    removed_native.insert(native_key.clone());
                                }
                            }
                        }
                    }
                }
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    target_vendor = "apple"
                ))]
                EvictUnit::Native(key) => {
                    if removed_native.contains(&key) {
                        continue;
                    }
                    let Some(entry) = self.native_faces.get(&key) else {
                        continue;
                    };
                    removed_native.insert(key.clone());
                    let face_key = entry.face.face_key();
                    plan.evicted_faces.insert(face_key);
                    let mut owned_removed = 0usize;
                    let mut account_owned = |owned: Option<(usize, usize)>, meta_bytes: usize| {
                        if let Some((cmap_bytes, charged_bytes)) = owned {
                            owned_removed += 1;
                            plan.freed_faces = plan.freed_faces.saturating_add(1);
                            plan.freed_cmap_bytes =
                                plan.freed_cmap_bytes.saturating_add(cmap_bytes);
                            plan.freed_metadata_bytes =
                                plan.freed_metadata_bytes.saturating_add(meta_bytes);
                            simulated_charged = simulated_charged.saturating_sub(charged_bytes);
                            plan.freed_bytes = plan.freed_bytes.saturating_add(charged_bytes);
                        }
                    };
                    account_owned(
                        entry.owned_repackaged,
                        size_of::<FaceMetadata>()
                            .saturating_add(entry.face.metadata().heap_bytes()),
                    );
                    for (sibling_key, sibling) in &self.native_faces {
                        if removed_native.contains(sibling_key) {
                            continue;
                        }
                        if sibling_key.0 == key.0 && sibling.face.face_key() == face_key {
                            removed_native.insert(sibling_key.clone());
                            account_owned(
                                sibling.owned_repackaged,
                                size_of::<FaceMetadata>()
                                    .saturating_add(sibling.face.metadata().heap_bytes()),
                            );
                        }
                    }
                    if let Some(path) = &key.0 {
                        let still_used = self.native_faces.keys().any(|other_key| {
                            !removed_native.contains(other_key)
                                && other_key.0.as_deref() == Some(path.as_path())
                        }) || self.path_faces.keys().any(|k| {
                            !removed_path_faces.contains(k)
                                && !removed_files.contains(&k.0)
                                && k.0 == *path
                        });
                        if !still_used
                            && !removed_files.contains(path)
                            && matches!(self.files.get(path), Some(FileSnapshot::Repackaged { .. }))
                        {
                            removed_files.insert(path.clone());
                            plan.freed_files = plan.freed_files.saturating_add(1);
                            plan.evicted_paths.insert(path.clone());
                            for (alias, target) in &self.aliases {
                                if alias == path || target == path {
                                    plan.evicted_paths.insert(alias.clone());
                                }
                            }
                        }
                    } else {
                        plan.freed_files = plan.freed_files.saturating_add(owned_removed);
                    }
                }
            }
            simulated_resident = floor.saturating_add(simulated_charged);
        }
        plan
    }

    pub(super) fn evict_lru_to(
        &mut self,
        target_resident_bytes: usize,
        stats: &mut RegistryStats,
        catalog: &Catalog,
    ) -> EvictedSources {
        let mut evicted = EvictedSources {
            paths: HashSet::new(),
            faces: HashSet::new(),
            dropped_blobs: Vec::new(),
            dropped_snapshots: Vec::new(),
        };
        let floor = catalog.stats().initial_resident_bytes;
        if stats.resident_font_bytes <= target_resident_bytes || stats.resident_font_bytes <= floor
        {
            return evicted;
        }

        enum EvictUnit {
            Snapshot(super::location::SnapshotKey),
            File(PathBuf),
            PathFace((PathBuf, u32)),
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Native((Option<PathBuf>, NativeFace)),
        }

        let mut units: Vec<(u64, String, EvictUnit)> = self
            .snapshot_cache
            .iter()
            .map(|(key, snapshot)| {
                (
                    snapshot.last_used,
                    String::new(),
                    EvictUnit::Snapshot(key.clone()),
                )
            })
            .collect();
        for (path, snapshot) in &self.files {
            if let Some(last_used) = snapshot.last_used() {
                units.push((
                    last_used,
                    format!("f:{}", path.display()),
                    EvictUnit::File(path.clone()),
                ));
            }
        }
        for (key, face) in &self.path_faces {
            if face.owned_charged_bytes > 0 {
                units.push((
                    face.last_used,
                    format!("p:{}:{}", key.0.display(), key.1),
                    EvictUnit::PathFace(key.clone()),
                ));
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        for (key, entry) in &self.native_faces {
            if entry.owned_repackaged.is_some() {
                units.push((
                    entry.last_used,
                    format!(
                        "n:{}:{}",
                        key.0
                            .as_deref()
                            .map_or_else(String::new, |p| p.display().to_string()),
                        key.1.post_script_name
                    ),
                    EvictUnit::Native(key.clone()),
                ));
            }
        }
        units.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, _, unit) in units {
            if stats.resident_font_bytes <= target_resident_bytes {
                break;
            }
            match unit {
                EvictUnit::Snapshot(key) => {
                    if let Some(snapshot) = self.snapshot_cache.remove(&key) {
                        self.snapshot_charged_bytes = self
                            .snapshot_charged_bytes
                            .saturating_sub(snapshot.bytes.len());
                        evicted.dropped_snapshots.push(snapshot.bytes);
                    }
                }
                EvictUnit::PathFace(key) => {
                    let Some(face) = self.path_faces.remove(&key) else {
                        continue;
                    };
                    evicted.faces.insert(face.key());
                    stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                    stats.snapshot_cmap_bytes =
                        stats.snapshot_cmap_bytes.saturating_sub(face.cmap_bytes);
                    stats.snapshot_metadata_bytes = stats.snapshot_metadata_bytes.saturating_sub(
                        size_of::<FaceMetadata>().saturating_add(face.metadata.heap_bytes()),
                    );
                    self.snapshot_charged_bytes = self
                        .snapshot_charged_bytes
                        .saturating_sub(face.owned_charged_bytes);
                    let path = &key.0;
                    let still_used = self.path_faces.keys().any(|(p, _)| p == path) || {
                        #[cfg(all(
                            feature = "platform-query",
                            not(target_family = "wasm"),
                            target_vendor = "apple"
                        ))]
                        {
                            self.native_faces
                                .keys()
                                .any(|(source, _)| source.as_deref() == Some(path.as_path()))
                        }
                        #[cfg(not(all(
                            feature = "platform-query",
                            not(target_family = "wasm"),
                            target_vendor = "apple"
                        )))]
                        {
                            false
                        }
                    };
                    if !still_used
                        && matches!(self.files.get(path), Some(FileSnapshot::Repackaged { .. }))
                    {
                        self.files.remove(path);
                        stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                        evicted.paths.insert(path.clone());
                        let alias_keys: Vec<PathBuf> = self
                            .aliases
                            .iter()
                            .filter(|(alias, target)| *alias == path || *target == path)
                            .map(|(alias, _)| alias.clone())
                            .collect();
                        for alias in alias_keys {
                            evicted.paths.insert(alias.clone());
                            self.aliases.remove(&alias);
                        }
                    }
                }
                EvictUnit::File(path) => {
                    let Some(snapshot) = self.files.remove(&path) else {
                        continue;
                    };
                    stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                    if let Some(data) = snapshot.as_whole() {
                        self.snapshot_charged_bytes = self
                            .snapshot_charged_bytes
                            .saturating_sub(data.as_bytes().len());
                        evicted.dropped_blobs.push(data.clone());
                    }
                    evicted.paths.insert(path.clone());
                    let alias_keys: Vec<PathBuf> = self
                        .aliases
                        .iter()
                        .filter(|(alias, target)| *alias == &path || *target == &path)
                        .map(|(alias, _)| alias.clone())
                        .collect();
                    for alias in alias_keys {
                        evicted.paths.insert(alias.clone());
                        self.aliases.remove(&alias);
                    }
                    let face_keys: Vec<(PathBuf, u32)> = self
                        .path_faces
                        .keys()
                        .filter(|(file_path, _)| file_path == &path)
                        .cloned()
                        .collect();
                    for face_key in face_keys {
                        if let Some(face) = self.path_faces.remove(&face_key) {
                            evicted.faces.insert(face.key());
                            stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                            stats.snapshot_cmap_bytes =
                                stats.snapshot_cmap_bytes.saturating_sub(face.cmap_bytes);
                            stats.snapshot_metadata_bytes =
                                stats.snapshot_metadata_bytes.saturating_sub(
                                    size_of::<FaceMetadata>()
                                        .saturating_add(face.metadata.heap_bytes()),
                                );
                            self.snapshot_charged_bytes = self
                                .snapshot_charged_bytes
                                .saturating_sub(face.owned_charged_bytes);
                        }
                    }
                    #[cfg(all(
                        feature = "platform-query",
                        not(target_family = "wasm"),
                        target_vendor = "apple"
                    ))]
                    {
                        let native_keys: Vec<(Option<PathBuf>, NativeFace)> = self
                            .native_faces
                            .keys()
                            .filter(|(source_path, origin)| {
                                source_path
                                    .as_deref()
                                    .is_some_and(|p| evicted.paths.contains(p))
                                    || origin
                                        .path
                                        .as_deref()
                                        .is_some_and(|p| evicted.paths.contains(p))
                            })
                            .cloned()
                            .collect();
                        let mut removed_repackaged_keys: HashSet<(Option<PathBuf>, FaceKey)> =
                            HashSet::new();
                        for native_key in native_keys {
                            if let Some(entry) = self.native_faces.remove(&native_key) {
                                let face_key = entry.face.face_key();
                                evicted.faces.insert(face_key);
                                if let Some((cmap_bytes, charged_bytes)) = entry.owned_repackaged {
                                    removed_repackaged_keys.insert((native_key.0, face_key));
                                    stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                                    stats.snapshot_cmap_bytes =
                                        stats.snapshot_cmap_bytes.saturating_sub(cmap_bytes);
                                    stats.snapshot_metadata_bytes =
                                        stats.snapshot_metadata_bytes.saturating_sub(
                                            size_of::<FaceMetadata>()
                                                .saturating_add(entry.face.metadata().heap_bytes()),
                                        );
                                    // `owned_repackaged` independently charged `charged_bytes`
                                    // during admission, so always release its exact charge here;
                                    // `unique_resident_font_bytes` handles digest deduplication.
                                    self.snapshot_charged_bytes =
                                        self.snapshot_charged_bytes.saturating_sub(charged_bytes);
                                }
                            }
                        }
                        if !removed_repackaged_keys.is_empty() {
                            self.native_faces.retain(|(source, _), entry| {
                                !removed_repackaged_keys
                                    .contains(&(source.clone(), entry.face.face_key()))
                            });
                        }
                        self.registered.retain(|face_key, origin| {
                            !evicted.faces.contains(face_key)
                                && !origin
                                    .as_ref()
                                    .and_then(|native| native.path.as_deref())
                                    .is_some_and(|p| evicted.paths.contains(p))
                        });
                    }
                }
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    target_vendor = "apple"
                ))]
                EvictUnit::Native(key) => {
                    let Some(entry) = self.native_faces.remove(&key) else {
                        continue;
                    };
                    let face_key = entry.face.face_key();
                    evicted.faces.insert(face_key);
                    let mut owned_removed = 0usize;
                    let mut remove_owned = |owned: Option<(usize, usize)>, meta_bytes: usize| {
                        if let Some((cmap_bytes, charged_bytes)) = owned {
                            owned_removed += 1;
                            stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                            stats.snapshot_cmap_bytes =
                                stats.snapshot_cmap_bytes.saturating_sub(cmap_bytes);
                            stats.snapshot_metadata_bytes =
                                stats.snapshot_metadata_bytes.saturating_sub(meta_bytes);
                            self.snapshot_charged_bytes =
                                self.snapshot_charged_bytes.saturating_sub(charged_bytes);
                        }
                    };
                    remove_owned(
                        entry.owned_repackaged,
                        size_of::<FaceMetadata>()
                            .saturating_add(entry.face.metadata().heap_bytes()),
                    );
                    // Atomically evict every sibling variation instance backed by the same
                    // repackaged source face so `blobs`, `files`, and selection caches stay
                    // strictly consistent.
                    let sibling_keys: Vec<(Option<PathBuf>, NativeFace)> = self
                        .native_faces
                        .iter()
                        .filter(|((source, _), sibling)| {
                            source == &key.0 && sibling.face.face_key() == face_key
                        })
                        .map(|(sibling_key, _)| sibling_key.clone())
                        .collect();
                    for sibling_key in sibling_keys {
                        if let Some(sibling) = self.native_faces.remove(&sibling_key) {
                            remove_owned(
                                sibling.owned_repackaged,
                                size_of::<FaceMetadata>()
                                    .saturating_add(sibling.face.metadata().heap_bytes()),
                            );
                        }
                    }
                    if let Some(path) = &key.0 {
                        let still_used = self
                            .native_faces
                            .keys()
                            .any(|(source, _)| source.as_deref() == Some(path.as_path()))
                            || self.path_faces.keys().any(|(p, _)| p == path);
                        if !still_used
                            && matches!(self.files.get(path), Some(FileSnapshot::Repackaged { .. }))
                        {
                            self.files.remove(path);
                            stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                            evicted.paths.insert(path.clone());
                            let alias_keys: Vec<PathBuf> = self
                                .aliases
                                .iter()
                                .filter(|(alias, target)| *alias == path || *target == path)
                                .map(|(alias, _)| alias.clone())
                                .collect();
                            for alias in alias_keys {
                                evicted.paths.insert(alias.clone());
                                self.aliases.remove(&alias);
                            }
                        }
                    } else {
                        stats.snapshot_files = stats.snapshot_files.saturating_sub(owned_removed);
                    }
                    let face_still_present = self
                        .native_faces
                        .values()
                        .any(|other| other.face.face_key() == face_key)
                        || self
                            .path_faces
                            .values()
                            .any(|other| other.key() == face_key);
                    if !face_still_present {
                        self.registered.remove(&face_key);
                    }
                }
            }
            stats.resident_font_bytes = floor.saturating_add(self.snapshot_charged_bytes);
        }

        let mut referenced_digests = HashSet::new();
        for snapshot in self.files.values() {
            if let Some(data) = snapshot.as_whole() {
                referenced_digests.insert(data.content_digest());
            }
        }
        for face in self.path_faces.values() {
            referenced_digests.insert(face.data.content_digest());
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        for entry in self.native_faces.values() {
            referenced_digests.insert(entry.face.content_digest());
        }
        let mut kept_blobs = HashMap::new();
        for (digest, data) in self.blobs.drain() {
            if referenced_digests.contains(&digest) {
                kept_blobs.insert(digest, data);
            } else {
                evicted.dropped_blobs.push(data);
            }
        }
        self.blobs = kept_blobs;
        let catalog_unique_bytes: usize = catalog
            .0
            .blobs
            .values()
            .map(|data| data.as_bytes().len())
            .sum();
        let snapshot_unique_bytes: usize =
            self.blobs.values().map(|data| data.as_bytes().len()).sum();
        stats.unique_resident_font_bytes = catalog_unique_bytes
            .saturating_add(snapshot_unique_bytes)
            .saturating_add(self.unique_snapshot_bytes(catalog));
        stats.resident_font_bytes = floor.saturating_add(self.snapshot_charged_bytes);

        let no_snapshot_faces = self.path_faces.is_empty() && {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            {
                self.native_faces.is_empty()
            }
            #[cfg(not(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            )))]
            {
                true
            }
        };
        if no_snapshot_faces {
            stats.snapshot_cmap_bytes = 0;
            stats.snapshot_metadata_bytes = 0;
        }

        evicted
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    pub(super) fn clear_registered(&mut self) {
        self.registered.clear();
    }

    #[cfg(feature = "platform-query")]
    pub(super) fn has_changed_files(&self) -> bool {
        if self
            .aliases
            .iter()
            .any(|(alias, target)| match std::fs::canonicalize(alias) {
                Ok(resolved) => resolved.as_path() != target.as_path(),
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => false,
                Err(_) => true,
            })
        {
            return true;
        }
        if self.files.iter().any(|(path, snapshot)| {
            FileStamp::probe(path).indicates_change_from(snapshot.stamp_probe())
        }) {
            return true;
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        if self.native_faces.keys().any(|(source_path, origin)| {
            source_path
                .as_deref()
                .or(origin.path.as_deref())
                .is_some_and(|path| {
                    !self.files.contains_key(path)
                        && !matches!(
                            FileStamp::probe(path),
                            FileStampProbe::Present(_) | FileStampProbe::PermissionDenied
                        )
                })
        }) {
            return true;
        }
        false
    }

    #[cfg(feature = "platform-query")]
    pub(super) fn prune_changed_files(
        &mut self,
        stats: &mut RegistryStats,
        catalog: &Catalog,
    ) -> bool {
        let mut changed = false;

        // Re-check cached symlink aliases so retargeting `alias -> A` to `alias -> B` invalidates
        // the alias mapping even when file `A` itself remains unchanged on disk.
        let stale_aliases: Vec<PathBuf> = self
            .aliases
            .iter()
            .filter_map(|(alias, target)| {
                let stale = match std::fs::canonicalize(alias) {
                    Ok(resolved) => resolved.as_path() != target.as_path(),
                    Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => false,
                    Err(_) => true,
                };
                stale.then(|| alias.clone())
            })
            .collect();
        for alias in stale_aliases {
            self.aliases.remove(&alias);
            changed = true;
        }

        let mut stale = HashSet::new();
        for (path, snapshot) in &self.files {
            if FileStamp::probe(path).indicates_change_from(snapshot.stamp_probe()) {
                stale.insert(path.clone());
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        for (source_path, origin) in self.native_faces.keys() {
            if let Some(path) = source_path.as_deref().or(origin.path.as_deref())
                && !self.files.contains_key(path)
                && !matches!(
                    FileStamp::probe(path),
                    FileStampProbe::Present(_) | FileStampProbe::PermissionDenied
                )
            {
                stale.insert(path.to_path_buf());
            }
        }
        if stale.is_empty() {
            return changed;
        }
        self.expand_aliases(&mut stale);
        changed
            | self
                .invalidate_paths(&stale, stats, catalog, None)
                .unwrap_or(false)
    }

    pub(super) fn expand_aliases(&self, paths: &mut HashSet<PathBuf>) {
        loop {
            let before = paths.len();
            for (alias, target) in &self.aliases {
                if paths.contains(alias) || paths.contains(target) {
                    paths.insert(alias.clone());
                    paths.insert(target.clone());
                }
            }
            if paths.len() == before {
                break;
            }
        }
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(super) fn has_snapshot_for_path(&self, path: &Path) -> bool {
        if self.files.is_empty() && self.path_faces.is_empty() {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            if self.native_faces.is_empty() {
                return false;
            }
            #[cfg(not(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            )))]
            return false;
        }
        let canon = crate::catalog::canonicalize_or_parent(path);
        let matches = |candidate: &Path| {
            candidate == path || canon.as_deref().is_some_and(|c| candidate == c)
        };
        let file_or_face = self
            .aliases
            .get(path)
            .is_some_and(|resolved| self.files.contains_key(resolved))
            || self.files.contains_key(path)
            || canon.as_deref().is_some_and(|c| {
                self.aliases
                    .get(c)
                    .is_some_and(|resolved| self.files.contains_key(resolved))
                    || self.files.contains_key(c)
            })
            || self.path_faces.keys().any(|(p, _)| matches(p));
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        {
            file_or_face
                || self.native_faces.keys().any(|(source_path, origin)| {
                    source_path.as_deref().is_some_and(&matches)
                        || origin.path.as_deref().is_some_and(&matches)
                })
        }
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        )))]
        {
            file_or_face
        }
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(super) fn snapshot_mismatches_catalog_identity(
        &self,
        path: &Path,
        identity: &crate::catalog::PathIdentity,
        #[allow(unused_variables)] control: &dyn Checkpoint,
    ) -> Result<bool, Error> {
        if self.files.is_empty() {
            return Ok(false);
        }
        let snapshot = self
            .aliases
            .get(path)
            .and_then(|resolved| self.files.get(resolved))
            .or_else(|| self.files.get(path))
            .or_else(|| {
                let canon = crate::catalog::canonicalize_or_parent(path)?;
                self.aliases
                    .get(&canon)
                    .and_then(|resolved| self.files.get(resolved))
                    .or_else(|| self.files.get(&canon))
            });
        let Some(snapshot) = snapshot else {
            return Ok(false);
        };
        if let Some(data) = snapshot.as_whole() {
            let digest = data.content_digest();
            if identity.explicit.contains(&digest) {
                return Ok(false);
            }
            #[cfg(feature = "system-scan")]
            {
                let mut computed_probe: Option<Option<ContentDigest>> = None;
                for &(entry_digest, is_full, stamp) in &identity.scanned {
                    if is_full {
                        if entry_digest == Some(digest) {
                            return Ok(false);
                        }
                    } else if let Some(expected_probe) = entry_digest {
                        let actual_probe = match computed_probe {
                            Some(probe) => probe,
                            None => {
                                let probe = compute_probe_digest_from_bytes(
                                    data.as_bytes(),
                                    control,
                                    Stage::Admission,
                                )?;
                                computed_probe = Some(probe);
                                probe
                            }
                        };
                        let stamp_ok = {
                            #[cfg(feature = "platform-query")]
                            {
                                snapshot.stamp().is_none()
                                    || stamp.is_none()
                                    || snapshot.stamp() == stamp
                            }
                            #[cfg(not(feature = "platform-query"))]
                            {
                                let _ = stamp;
                                true
                            }
                        };
                        if actual_probe == Some(expected_probe) && stamp_ok {
                            return Ok(false);
                        }
                    }
                }
            }
            return Ok(true);
        }
        #[cfg(feature = "system-scan")]
        if let Some(snap_stamp) = snapshot.stamp()
            && identity
                .scanned
                .iter()
                .any(|&(_, _, stamp)| stamp == Some(snap_stamp))
        {
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) fn invalidate_paths(
        &mut self,
        paths: &HashSet<PathBuf>,
        stats: &mut RegistryStats,
        catalog: &Catalog,
        control: Option<&dyn Checkpoint>,
    ) -> Result<bool, Error> {
        let mut canon_cache: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut matches = |candidate: &Path| {
            if paths.contains(candidate) {
                return true;
            }
            if let Some(canon) = canon_cache.get(candidate) {
                return canon.as_ref().is_some_and(|canon| paths.contains(canon));
            }
            let canon = crate::catalog::canonicalize_or_parent(candidate);
            let hit = canon.as_ref().is_some_and(|canon| paths.contains(canon));
            canon_cache.insert(candidate.to_path_buf(), canon);
            hit
        };

        // Pre-collect all affected keys with periodic cooperative cancellation checks BEFORE
        // mutating any maps or stats so cancellation stays atomic.
        let mut alias_keys: Vec<PathBuf> = Vec::new();
        for (idx, (alias, target)) in self.aliases.iter().enumerate() {
            if idx.is_multiple_of(64)
                && let Some(control) = control
            {
                control.check(Stage::Admission)?;
            }
            if matches(alias) || matches(target) {
                alias_keys.push(alias.clone());
            }
        }
        let mut file_keys: Vec<PathBuf> = Vec::new();
        for (idx, file_path) in self.files.keys().enumerate() {
            if idx.is_multiple_of(64)
                && let Some(control) = control
            {
                control.check(Stage::Admission)?;
            }
            if matches(file_path) {
                file_keys.push(file_path.clone());
            }
        }
        let mut path_face_keys: Vec<(PathBuf, u32)> = Vec::new();
        for (idx, key) in self.path_faces.keys().enumerate() {
            if idx.is_multiple_of(64)
                && let Some(control) = control
            {
                control.check(Stage::Admission)?;
            }
            if matches(&key.0) {
                path_face_keys.push(key.clone());
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        let native_keys: Vec<(Option<PathBuf>, NativeFace)> = {
            let mut keys = Vec::new();
            for (idx, key) in self.native_faces.keys().enumerate() {
                if idx.is_multiple_of(64)
                    && let Some(control) = control
                {
                    control.check(Stage::Admission)?;
                }
                if key.0.as_deref().is_some_and(&mut matches)
                    || key.1.path.as_deref().is_some_and(&mut matches)
                {
                    keys.push(key.clone());
                }
            }
            keys
        };
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        let registered_path_matches: HashSet<FaceKey> = {
            let mut matched = HashSet::new();
            for (idx, (face_key, origin)) in self.registered.iter().enumerate() {
                if idx.is_multiple_of(64)
                    && let Some(control) = control
                {
                    control.check(Stage::Admission)?;
                }
                if origin
                    .as_ref()
                    .and_then(|native| native.path.as_deref())
                    .is_some_and(&mut matches)
                {
                    matched.insert(*face_key);
                }
            }
            matched
        };

        let mut changed = false;
        for alias in alias_keys {
            if self.aliases.remove(&alias).is_some() {
                changed = true;
            }
        }

        let mut removed_file_bytes = 0usize;
        for file_path in file_keys {
            if let Some(snapshot) = self.files.remove(&file_path) {
                changed = true;
                stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                if let Some(data) = snapshot.as_whole() {
                    removed_file_bytes = removed_file_bytes.saturating_add(data.as_bytes().len());
                }
            }
        }

        let mut removed_path_face_keys = HashSet::new();
        for key in path_face_keys {
            if let Some(face) = self.path_faces.remove(&key) {
                changed = true;
                removed_path_face_keys.insert(face.key());
                stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                stats.snapshot_cmap_bytes =
                    stats.snapshot_cmap_bytes.saturating_sub(face.cmap_bytes);
                stats.snapshot_metadata_bytes = stats.snapshot_metadata_bytes.saturating_sub(
                    size_of::<FaceMetadata>().saturating_add(face.metadata.heap_bytes()),
                );
                removed_file_bytes = removed_file_bytes.saturating_add(face.owned_charged_bytes);
            }
        }

        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        {
            let mut removed_native_entries = Vec::new();
            let mut removed_repackaged_keys: HashSet<(Option<PathBuf>, FaceKey)> = HashSet::new();
            let mut removed_native_face_keys: HashSet<FaceKey> = HashSet::new();
            for key in native_keys {
                if let Some(entry) = self.native_faces.remove(&key) {
                    changed = true;
                    let face_key = entry.face.face_key();
                    removed_native_face_keys.insert(face_key);
                    if entry.owned_repackaged.is_some() {
                        removed_repackaged_keys.insert((key.0, face_key));
                    }
                    removed_native_entries.push(entry);
                }
            }
            if !removed_repackaged_keys.is_empty() {
                let sibling_keys: Vec<(Option<PathBuf>, NativeFace)> = self
                    .native_faces
                    .iter()
                    .filter(|((source, _), entry)| {
                        removed_repackaged_keys.contains(&(source.clone(), entry.face.face_key()))
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                for sibling_key in sibling_keys {
                    if let Some(entry) = self.native_faces.remove(&sibling_key) {
                        changed = true;
                        removed_native_face_keys.insert(entry.face.face_key());
                        removed_native_entries.push(entry);
                    }
                }
            }
            for entry in removed_native_entries {
                if let Some((cmap_bytes, charged_bytes)) = entry.owned_repackaged {
                    stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                    stats.snapshot_cmap_bytes =
                        stats.snapshot_cmap_bytes.saturating_sub(cmap_bytes);
                    stats.snapshot_metadata_bytes = stats.snapshot_metadata_bytes.saturating_sub(
                        size_of::<FaceMetadata>()
                            .saturating_add(entry.face.metadata().heap_bytes()),
                    );
                    // Always release the independent repackaged admission charge; digest
                    // deduplication applies only to `unique_resident_font_bytes`.
                    removed_file_bytes = removed_file_bytes.saturating_add(charged_bytes);
                }
            }
            let registered_before = self.registered.len();
            self.registered.retain(|face_key, origin| {
                // Drop negative Core Text registration misses (`None`) so newly installed system
                // copies of an explicit memory face can be discovered after path invalidation.
                if origin.is_none() {
                    return false;
                }
                let still_present = self
                    .native_faces
                    .values()
                    .any(|other| other.face.face_key() == *face_key)
                    || self
                        .path_faces
                        .values()
                        .any(|other| other.key() == *face_key);
                let removed = removed_path_face_keys.contains(face_key)
                    || removed_native_face_keys.contains(face_key);
                !(removed && !still_present) && !registered_path_matches.contains(face_key)
            });
            changed |= self.registered.len() != registered_before;
        }
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        )))]
        let _ = &removed_path_face_keys;

        let mut referenced_digests = HashSet::new();
        for snapshot in self.files.values() {
            if let Some(data) = snapshot.as_whole() {
                referenced_digests.insert(data.content_digest());
            }
        }
        for face in self.path_faces.values() {
            referenced_digests.insert(face.data.content_digest());
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        for entry in self.native_faces.values() {
            referenced_digests.insert(entry.face.content_digest());
        }
        self.blobs
            .retain(|digest, _| referenced_digests.contains(digest));

        self.snapshot_charged_bytes = self
            .snapshot_charged_bytes
            .saturating_sub(removed_file_bytes);
        let floor = catalog.stats().initial_resident_bytes;
        stats.resident_font_bytes = floor.saturating_add(self.snapshot_charged_bytes);
        let catalog_unique_bytes: usize = catalog
            .0
            .blobs
            .values()
            .map(|data| data.as_bytes().len())
            .sum();
        let snapshot_unique_bytes: usize =
            self.blobs.values().map(|data| data.as_bytes().len()).sum();
        stats.unique_resident_font_bytes = catalog_unique_bytes
            .saturating_add(snapshot_unique_bytes)
            .saturating_add(self.unique_snapshot_bytes(catalog));
        let no_snapshot_faces = self.path_faces.is_empty() && {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            {
                self.native_faces.is_empty()
            }
            #[cfg(not(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            )))]
            {
                true
            }
        };
        if no_snapshot_faces {
            stats.snapshot_cmap_bytes = 0;
            stats.snapshot_metadata_bytes = 0;
        }
        Ok(changed)
    }

    pub(super) fn reconcile_catalog_state(&mut self, catalog: &Catalog, stats: &mut RegistryStats) {
        // Before reconciling blobs and enforcing limits, drop any dynamic `path_faces` entries
        // whose physical `(canonical_path, face_index, content_digest)` has now been promoted into
        // `catalog.0.initial` (for example when a previously shadowed explicit file unshadows), so
        // the same physical face is never double-charged across `initial_faces` and `path_faces`.
        let mut initial_owned: HashSet<(&Path, u32, ContentDigest)> = HashSet::new();
        for face in &catalog.0.initial {
            if let Some(raw) = face.provenance().path() {
                let face_index = face.face_index();
                let digest = face.content_digest();
                initial_owned.insert((raw, face_index, digest));
                if let Some(canon) = catalog.0.aliases.get(raw) {
                    initial_owned.insert((canon.as_path(), face_index, digest));
                }
            }
        }
        if !initial_owned.is_empty() && !self.path_faces.is_empty() {
            let charged = &mut self.snapshot_charged_bytes;
            self.path_faces.retain(|(path, index), phys| {
                if initial_owned.contains(&(path.as_path(), *index, phys.data.content_digest())) {
                    stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                    stats.snapshot_metadata_bytes = stats.snapshot_metadata_bytes.saturating_sub(
                        size_of::<FaceMetadata>().saturating_add(phys.metadata.heap_bytes()),
                    );
                    stats.snapshot_cmap_bytes =
                        stats.snapshot_cmap_bytes.saturating_sub(phys.cmap_bytes);
                    *charged = charged.saturating_sub(phys.owned_charged_bytes);
                    false
                } else {
                    true
                }
            });
            let no_snapshot_faces = self.path_faces.is_empty() && {
                #[cfg(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    target_vendor = "apple"
                ))]
                {
                    self.native_faces.is_empty()
                }
                #[cfg(not(all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    target_vendor = "apple"
                )))]
                {
                    true
                }
            };
            if no_snapshot_faces {
                stats.snapshot_cmap_bytes = 0;
                stats.snapshot_metadata_bytes = 0;
            }
        }

        let mut rebuilt_blobs: HashMap<ContentDigest, FontData> = HashMap::new();
        for snapshot in self.files.values_mut() {
            #[allow(irrefutable_let_patterns)]
            if let FileSnapshot::Whole { data, .. } = snapshot {
                let digest = data.content_digest();
                if let Some(shared) = catalog.0.blobs.get(&digest) {
                    *data = shared.clone();
                } else {
                    let shared = rebuilt_blobs
                        .entry(digest)
                        .or_insert_with(|| data.clone())
                        .clone();
                    *data = shared;
                }
            }
        }
        for face in self.path_faces.values_mut() {
            let digest = face.data.content_digest();
            if let Some(shared) = catalog.0.blobs.get(&digest) {
                face.data = shared.clone();
            } else {
                let shared = rebuilt_blobs
                    .entry(digest)
                    .or_insert_with(|| face.data.clone())
                    .clone();
                face.data = shared;
            }
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        for entry in self.native_faces.values_mut() {
            let digest = entry.face.content_digest();
            if let Some(shared) = catalog.0.blobs.get(&digest) {
                entry.face.share_data(shared.clone());
            } else {
                let shared = rebuilt_blobs
                    .entry(digest)
                    .or_insert_with(|| entry.face.data().clone())
                    .clone();
                entry.face.share_data(shared);
            }
        }
        self.blobs = rebuilt_blobs;
        let catalog_unique_bytes: usize = catalog
            .0
            .blobs
            .values()
            .map(|data| data.as_bytes().len())
            .sum();
        let snapshot_unique_bytes: usize =
            self.blobs.values().map(|data| data.as_bytes().len()).sum();
        stats.unique_resident_font_bytes = catalog_unique_bytes
            .saturating_add(snapshot_unique_bytes)
            .saturating_add(self.unique_snapshot_bytes(catalog));
        stats.resident_font_bytes = catalog
            .stats()
            .initial_resident_bytes
            .saturating_add(self.snapshot_charged_bytes);
    }

    pub(super) fn check_catalog_limits(
        &self,
        limits: &FontLimits,
        stats: &RegistryStats,
    ) -> Result<(), Error> {
        check_limit(
            ResourceKind::SystemSnapshotFiles,
            stats.input_files.saturating_add(stats.snapshot_files),
            limits.max_files,
        )?;
        check_limit(
            ResourceKind::FontFaces,
            stats.admitted_faces,
            limits.max_faces,
        )?;
        check_limit(
            ResourceKind::ResidentBytes,
            stats.resident_font_bytes,
            limits.max_bytes,
        )?;
        check_limit(
            ResourceKind::MetadataBytes,
            stats.snapshot_metadata_bytes,
            limits.max_metadata_bytes,
        )?;
        check_limit(
            ResourceKind::SystemCmapBytes,
            stats.snapshot_cmap_bytes,
            limits.max_system_cmap_bytes,
        )?;
        Ok(())
    }

    fn path_face(
        &self,
        path_key: &(PathBuf, u32),
        expected: FaceKey,
    ) -> Result<Option<&PhysicalFace>, Error> {
        let face = self.path_faces.get(path_key);
        if face.is_some_and(|face| face.key() != expected) {
            return Err(source_changed(
                &path_key.0,
                "admitted face differs from the selected source",
            ));
        }
        Ok(face)
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    fn source_key(&self, catalog: &Catalog, path: &Path) -> std::io::Result<PathBuf> {
        if let Some(key) = catalog
            .0
            .aliases
            .get(path)
            .or_else(|| self.aliases.get(path))
        {
            Ok(key.clone())
        } else if catalog.0.files.contains_key(path) || self.files.contains_key(path) {
            Ok(path.to_owned())
        } else {
            std::fs::canonicalize(path)
        }
    }

    fn known_data(&self, catalog: &Catalog, key: &Path) -> Option<FontData> {
        view_snapshot(catalog, &self.files, key).cloned()
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    fn known_stamp(&self, catalog: &Catalog, key: &Path) -> Option<FileStamp> {
        // Mirror `view_snapshot` precedence: check `catalog.0.files` first so an explicit catalog
        // snapshot compares its own capture-time stamp rather than the current on-disk file.
        if catalog.0.files.contains_key(key) {
            return catalog.explicit_file_stamp(key);
        }
        self.files.get(key).and_then(FileSnapshot::stamp)
    }

    fn intern(
        &self,
        catalog: &Catalog,
        bytes: Vec<u8>,
        hash: ContentDigest,
    ) -> (FontData, Option<FontData>) {
        if let Some(old) = catalog.0.blobs.get(&hash).or_else(|| self.blobs.get(&hash)) {
            return (old.clone(), None);
        }
        let data = FontData::new(bytes, hash);
        (data.clone(), Some(data))
    }
}

fn view_snapshot<'a>(
    catalog: &'a Catalog,
    files: &'a HashMap<PathBuf, FileSnapshot>,
    key: &Path,
) -> Option<&'a FontData> {
    catalog.0.files.get(key).or_else(|| match files.get(key)? {
        FileSnapshot::Whole { data, .. } => Some(data),
        FileSnapshot::Repackaged { .. } => None,
    })
}

impl State {
    fn plan_resident_eviction(
        &self,
        catalog: &Catalog,
        incoming_bytes: u64,
    ) -> Result<EvictionPlan, Error> {
        if self.resident_eviction != ResidentEvictionPolicy::EvictLru {
            return Ok(EvictionPlan::default());
        }
        let max_bytes = self.limits.max_bytes;
        let current = self.stats.resident_font_bytes;
        let remaining = max_bytes.saturating_sub(current) as u64;
        if current <= max_bytes && incoming_bytes <= remaining {
            return Ok(EvictionPlan::default());
        }
        let floor = catalog.stats().initial_resident_bytes;
        let max_dynamic = max_bytes.saturating_sub(floor) as u64;
        if floor > max_bytes || incoming_bytes > max_dynamic {
            let actual = usize::try_from(incoming_bytes)
                .map_or(usize::MAX, |bytes| current.saturating_add(bytes));
            return Err(Error::Limit(LimitExceeded {
                resource: ResourceKind::ResidentBytes,
                actual,
                limit: max_bytes,
            }));
        }
        let target = max_bytes.saturating_sub(incoming_bytes as usize);
        Ok(self.sources.plan_evict_lru_to(target, &self.stats, catalog))
    }

    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        )
    ))]
    fn check_file_limit(&self, new: bool) -> Result<(), Error> {
        self.check_file_limit_with_plan(new, &EvictionPlan::default())
    }

    fn check_file_limit_with_plan(&self, new: bool, plan: &EvictionPlan) -> Result<(), Error> {
        let actual = self
            .stats
            .input_files
            .saturating_add(self.stats.snapshot_files.saturating_sub(plan.freed_files))
            .saturating_add(usize::from(new));
        check_limit(
            ResourceKind::SystemSnapshotFiles,
            actual,
            self.limits.max_files,
        )
    }

    fn check_face_limit_with_plan(&self, plan: &EvictionPlan) -> Result<(), Error> {
        check_limit(
            ResourceKind::FontFaces,
            self.stats
                .admitted_faces
                .saturating_sub(plan.freed_faces)
                .saturating_add(1),
            self.limits.max_faces,
        )
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    fn resident_budget(&self) -> FontByteBudget {
        self.resident_budget_with_plan(&EvictionPlan::default())
    }

    fn resident_budget_with_plan(&self, plan: &EvictionPlan) -> FontByteBudget {
        FontByteBudget::new(
            ResourceKind::ResidentBytes,
            self.stats
                .resident_font_bytes
                .saturating_sub(plan.freed_bytes),
            self.limits.max_bytes,
        )
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    fn read_metadata_with_plan(
        &self,
        catalog: &Catalog,
        path: &Path,
        face: &crate::sfnt::ParsedFace<'_>,
        plan: &EvictionPlan,
        control: &dyn Checkpoint,
    ) -> Result<Arc<FaceMetadata>, Error> {
        let used = self
            .stats
            .snapshot_metadata_bytes
            .saturating_sub(plan.freed_metadata_bytes);
        let limit = self.limits.max_metadata_bytes;
        if catalog.0.primary_names {
            let Some(raw_face) = face.raw_face() else {
                return Err(source_changed(path, "selected face has no table directory"));
            };
            FaceMetadata::parse_primary(raw_face, Some(face), used, limit, control, Stage::Load)
        } else {
            FaceMetadata::parse(face, used, limit, control, Stage::Load)
        }?
        .map(Arc::new)
        .ok_or_else(|| source_changed(path, "selected face has no usable family name"))
    }

    fn set_new_face_with_plan(
        &self,
        _catalog: &Catalog,
        parsed: &crate::sfnt::ParsedFace<'_>,
        mut face: PhysicalFace,
        admission: &mut Admission,
        plan: &EvictionPlan,
        control: &dyn Checkpoint,
    ) -> Result<(), Error> {
        let limits = &self.limits;
        check_limit(
            ResourceKind::CollectionFaces,
            face_count(face.data.as_bytes()) as usize,
            limits.max_faces,
        )?;
        self.check_face_limit_with_plan(plan)?;
        let base_cmap = self
            .stats
            .snapshot_cmap_bytes
            .saturating_sub(plan.freed_cmap_bytes);
        let total_cmap =
            checked_cmap_bytes(cmap_table(parsed), control, Stage::Load, base_cmap, limits)?;
        face.cmap_bytes = total_cmap.saturating_sub(base_cmap);
        admission.metadata_bytes =
            size_of::<FaceMetadata>().saturating_add(face.metadata.heap_bytes());
        check_limit(
            ResourceKind::MetadataBytes,
            self.stats
                .snapshot_metadata_bytes
                .saturating_sub(plan.freed_metadata_bytes)
                .saturating_add(admission.metadata_bytes),
            limits.max_metadata_bytes,
        )?;
        admission.physical = Some(face);
        Ok(())
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(super) fn prepare_scanned(
        &mut self,
        catalog: &Catalog,
        record: &ScannedFace,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        opts: &crate::MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        if !opts.is_default_full() {
            return self.prepare_scanned_pruned(
                catalog,
                record,
                request,
                family_fallback_used,
                opts,
                control,
            );
        }
        let path = record
            .provenance
            .path()
            .expect("scanned faces always have a path");
        let classification = record.metadata.classification;
        if request.implicit
            && (classification == crate::FontClassification::LastResort
                || (!cfg!(feature = "cluster-fallback") && !classification.allows_implicit_text()))
        {
            return Ok(None);
        }
        if let Some(query) = request.cluster {
            if let Some(full_digest) = record.digest.full_digest() {
                let key = FaceKey {
                    content_digest: full_digest,
                    face_index: record.face_index,
                };
                if query
                    .base
                    .is_some_and(|base| base.instance_key().is_default_for(key))
                    || query.excluded.iter().any(|tried| tried.is_default_for(key))
                {
                    return Ok(None);
                }
            }
            #[cfg(feature = "cluster-fallback")]
            let covered = crate::coverage::cluster::cmap_may_cover_with_os2(
                &record.cmap,
                record.os2.as_ref().map(<[u8; 78]>::as_slice),
                record.glyph_count,
                query.text,
                query.direction == crate::TextDirection::RightToLeft,
                request
                    .fallback
                    .is_some_and(|fallback| fallback.require_exact_variation),
            );
            #[cfg(not(feature = "cluster-fallback"))]
            let covered = query
                .text
                .chars()
                .next()
                .is_some_and(|ch| record.covers_scalar(ch));
            if !covered {
                return Ok(None);
            }
        }
        control.check(Stage::Load)?;
        let key = (path.to_owned(), record.face_index);
        let explicit = catalog.0.files.contains_key(path);
        let (provenance, source) = if explicit {
            (FaceProvenance::File(path.to_owned()), MatchSource::Explicit)
        } else {
            (record.provenance.clone(), MatchSource::SystemScan)
        };
        let matched = |face| Pending::matched(face, source, family_fallback_used).eligible(request);
        if let Some(full_digest) = record.digest.full_digest() {
            let record_key = FaceKey {
                content_digest: full_digest,
                face_index: record.face_index,
            };
            let known = self
                .sources
                .path_face(&key, record_key)?
                .map(|face| face.resolve(provenance.clone()))
                .or_else(|| initial_face(catalog, path, record_key).cloned());
            if let Some(face) = known {
                return Ok(if request.supports(&face) {
                    matched(face)
                } else {
                    None
                });
            }
        }
        let mut admission = Admission::default();
        let mut plan = EvictionPlan::default();
        let data = if let Some(data) = self.sources.known_data(catalog, path) {
            match &record.digest {
                ScannedDigest::Full(expected) => {
                    if data.content_digest() != *expected {
                        return Err(source_changed(
                            path,
                            "admitted bytes differ from the metadata index",
                        ));
                    }
                }
                ScannedDigest::Lazy {
                    probe_digest,
                    resolved,
                    ..
                } => {
                    if let Some(&expected) = resolved.get() {
                        if data.content_digest() != expected {
                            return Err(source_changed(
                                path,
                                "admitted bytes differ from the metadata index",
                            ));
                        }
                    } else {
                        if compute_probe_digest_from_bytes(data.as_bytes(), control, Stage::Load)?
                            != Some(*probe_digest)
                        {
                            return Err(source_changed(
                                path,
                                "admitted bytes differ from the metadata index",
                            ));
                        }
                        let published = *resolved.get_or_init(|| data.content_digest());
                        if published != data.content_digest() {
                            return Err(source_changed(
                                path,
                                "admitted bytes differ from the metadata index",
                            ));
                        }
                    }
                }
            }
            data
        } else {
            if self.resident_eviction != ResidentEvictionPolicy::EvictLru {
                self.check_file_limit(!self.sources.files.contains_key(path))?;
            }
            verify_font_file(path, control, Stage::Load).map_err(|error| match error {
                Error::Source { .. } => {
                    source_changed(path, "indexed font or an ancestor is not a regular source")
                }
                other => other,
            })?;
            let mut bytes = Vec::new();
            let (mut file, length) = open_font_file(path)?;
            let stamp_before = FileStamp::of_file(&file);
            if let ScannedDigest::Lazy {
                stamp: Some(expected_stamp),
                resolved,
                ..
            } = &record.digest
                && resolved.get().is_none()
                && stamp_before != Some(*expected_stamp)
            {
                return Err(source_changed(
                    path,
                    "font bytes changed after metadata discovery",
                ));
            }
            plan = self.plan_resident_eviction(catalog, length)?;
            if self.resident_eviction == ResidentEvictionPolicy::EvictLru {
                let new_file =
                    !self.sources.files.contains_key(path) || plan.evicted_paths.contains(path);
                self.check_file_limit_with_plan(new_file, &plan)?;
            }
            crate::source::read_bounded_file(
                path,
                &mut file,
                length,
                self.resident_budget_with_plan(&plan),
                control,
                Stage::Load,
                &mut bytes,
            )?;
            let stamp_after = FileStamp::of_file(&file);
            if stamp_before.is_none()
                || stamp_after != stamp_before
                || FileStamp::of(path) != stamp_before
            {
                return Err(source_changed(
                    path,
                    "font bytes changed during snapshot acquisition",
                ));
            }
            let hash = digest(&bytes, control, Stage::Load)?;
            match &record.digest {
                ScannedDigest::Full(expected) => {
                    if hash != *expected {
                        return Err(source_changed(
                            path,
                            "font bytes changed after metadata discovery",
                        ));
                    }
                }
                ScannedDigest::Lazy {
                    probe_digest,
                    resolved,
                    ..
                } => {
                    if let Some(&expected) = resolved.get() {
                        if hash != expected {
                            return Err(source_changed(
                                path,
                                "font bytes changed after metadata discovery",
                            ));
                        }
                    } else {
                        if compute_probe_digest_from_bytes(&bytes, control, Stage::Load)?
                            != Some(*probe_digest)
                        {
                            return Err(source_changed(
                                path,
                                "font bytes changed after metadata discovery",
                            ));
                        }
                        let published = *resolved.get_or_init(|| hash);
                        if published != hash {
                            return Err(source_changed(
                                path,
                                "font bytes changed after metadata discovery",
                            ));
                        }
                    }
                }
            }
            admission.charged_bytes = bytes.len();
            let (data, blob) = self.sources.intern(catalog, bytes, hash);
            admission.new_blob =
                blob.or_else(|| (!catalog.0.blobs.contains_key(&hash)).then(|| data.clone()));
            admission.new_file = Some((
                path.to_owned(),
                FileSnapshot::whole(data.clone(), stamp_before),
            ));
            data
        };
        let resolved_key = FaceKey {
            content_digest: data.content_digest(),
            face_index: record.face_index,
        };
        let known = self
            .sources
            .path_face(&key, resolved_key)?
            .map(|face| face.resolve(provenance.clone()))
            .or_else(|| initial_face(catalog, path, resolved_key).cloned());
        if let Some(face) = known {
            return Ok(if request.supports(&face) {
                matched(face)
            } else {
                None
            });
        }
        if let Some(query) = request.cluster
            && (query
                .base
                .is_some_and(|base| base.instance_key().is_default_for(resolved_key))
                || query
                    .excluded
                    .iter()
                    .any(|tried| tried.is_default_for(resolved_key)))
        {
            return Ok(None);
        }
        let physical = PhysicalFace {
            data,
            index: record.face_index,
            metadata: Arc::clone(&record.metadata),
            cmap_bytes: 0,
            owned_charged_bytes: 0,
            last_used: 0,
        };
        let face = physical.resolve(provenance);
        let parsed = face
            .parser_face()
            .ok_or_else(|| source_changed(path, "indexed face is missing in snapshot"))?;
        if !request.supports_parsed(&classification, || Some(parsed.clone())) {
            return Ok(None);
        }
        let Some(mut pending) = matched(face.clone()) else {
            return Ok(None);
        };
        self.set_new_face_with_plan(catalog, &parsed, physical, &mut admission, &plan, control)?;
        admission.physical_path = Some(key);
        if plan.target_resident_bytes.is_some() {
            admission.eviction = Some(plan);
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    fn prepare_scanned_pruned(
        &mut self,
        catalog: &Catalog,
        record: &ScannedFace,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        opts: &crate::MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let path = record
            .provenance
            .path()
            .expect("scanned faces always have a path");
        let classification = record.metadata.classification;
        if request.implicit
            && (classification == crate::FontClassification::LastResort
                || (!cfg!(feature = "cluster-fallback") && !classification.allows_implicit_text()))
        {
            return Ok(None);
        }
        if let Some(query) = request.cluster {
            if let Some(full_digest) = record.digest.full_digest() {
                let key = FaceKey {
                    content_digest: full_digest,
                    face_index: record.face_index,
                };
                if query
                    .base
                    .is_some_and(|base| base.instance_key().is_default_for(key))
                    || query.excluded.iter().any(|tried| tried.is_default_for(key))
                {
                    return Ok(None);
                }
            }
            #[cfg(feature = "cluster-fallback")]
            let covered = crate::coverage::cluster::cmap_may_cover_with_os2(
                &record.cmap,
                record.os2.as_ref().map(<[u8; 78]>::as_slice),
                record.glyph_count,
                query.text,
                query.direction == crate::TextDirection::RightToLeft,
                request
                    .fallback
                    .is_some_and(|fallback| fallback.require_exact_variation),
            );
            #[cfg(not(feature = "cluster-fallback"))]
            let covered = query
                .text
                .chars()
                .next()
                .is_some_and(|ch| record.covers_scalar(ch));
            if !covered {
                return Ok(None);
            }
        }
        control.check(Stage::Load)?;
        let key = (path.to_owned(), record.face_index);
        let explicit = catalog.0.files.contains_key(path);
        let (provenance, source) = if explicit {
            (FaceProvenance::File(path.to_owned()), MatchSource::Explicit)
        } else {
            (record.provenance.clone(), MatchSource::SystemScan)
        };
        let matched = |face| Pending::matched(face, source, family_fallback_used).eligible(request);
        if let Some(known) = self.sources.path_faces.get(&key) {
            let face = known.resolve(provenance);
            return Ok(if request.supports(&face) {
                matched(face)
            } else {
                None
            });
        }
        let mut admission = Admission::default();
        let mut plan = EvictionPlan::default();
        let floor = catalog.stats().initial_resident_bytes;
        let auto_evict = self.resident_eviction == ResidentEvictionPolicy::EvictLru;
        let assembly_budget = if auto_evict {
            FontByteBudget::new(ResourceKind::ResidentBytes, floor, self.limits.max_bytes)
        } else {
            self.resident_budget_with_plan(&plan)
        };
        let (bytes, stamp_for_file) = if let Some(known_data) =
            self.sources.known_data(catalog, path)
        {
            let bytes = crate::materialize::assemble_from_bytes(
                known_data.as_bytes(),
                record.face_index,
                path,
                &opts.filter,
                opts.bitmap_strikes,
                assembly_budget,
                control,
            )?;
            if auto_evict {
                let remaining = self
                    .limits
                    .max_bytes
                    .saturating_sub(self.stats.resident_font_bytes);
                if self.stats.resident_font_bytes > self.limits.max_bytes || bytes.len() > remaining
                {
                    plan = self.plan_resident_eviction(catalog, bytes.len() as u64)?;
                }
            }
            (bytes, None)
        } else {
            if !auto_evict {
                self.check_file_limit(!explicit && !self.sources.files.contains_key(path))?;
            }
            verify_font_file(path, control, Stage::Load).map_err(|error| match error {
                Error::Source { .. } => {
                    source_changed(path, "indexed font or an ancestor is not a regular source")
                }
                other => other,
            })?;
            let stamp_before = match FileStamp::probe(path) {
                FileStampProbe::Present(stamp) => stamp,
                _ => {
                    return Err(source_changed(
                        path,
                        "font file vanished or became unreadable after metadata discovery",
                    ));
                }
            };
            if let Some(existing_stamp) = self.sources.files.get(path).and_then(FileSnapshot::stamp)
                && existing_stamp != stamp_before
            {
                return Err(source_changed(
                    path,
                    "font file changed between collection face admissions",
                ));
            }
            if record
                .stamp
                .is_some_and(|expected| expected != stamp_before)
            {
                return Err(source_changed(
                    path,
                    "font bytes changed after metadata discovery",
                ));
            }
            if let ScannedDigest::Lazy {
                stamp: Some(expected_stamp),
                resolved,
                ..
            } = &record.digest
                && resolved.get().is_none()
                && stamp_before != *expected_stamp
            {
                return Err(source_changed(
                    path,
                    "font bytes changed after metadata discovery",
                ));
            }
            let pool = catalog.open_files();
            let file = pool.acquire(
                path,
                stamp_before,
                self.limits.max_open_files,
                control,
                Stage::Load,
            )?;
            let directory = crate::materialize::file_directory(
                |offset, dest| file.read_exact_at(offset, dest, control, Stage::Load),
                path,
                file.size(),
                record.face_index,
                record.probe.as_deref(),
            )?;
            let bytes = crate::materialize::assemble_from_pooled_file(
                Arc::clone(&file),
                directory,
                path,
                &opts.filter,
                opts.bitmap_strikes,
                assembly_budget,
                control,
                record.probe.as_deref(),
            )?;
            if auto_evict {
                let remaining = self
                    .limits
                    .max_bytes
                    .saturating_sub(self.stats.resident_font_bytes);
                if self.stats.resident_font_bytes > self.limits.max_bytes || bytes.len() > remaining
                {
                    plan = self.plan_resident_eviction(catalog, bytes.len() as u64)?;
                }
            }
            if !file.verify_open_stamp() || FileStamp::of(path) != Some(stamp_before) {
                pool.evict_entry(path, stamp_before);
                return Err(source_changed(
                    path,
                    "font bytes changed during pruned snapshot acquisition",
                ));
            }
            (bytes, Some(stamp_before))
        };
        crate::materialize::validate_output(&bytes).map_err(|error| source_changed(path, error))?;
        let new_file = stamp_for_file.is_some()
            && !explicit
            && (!self.sources.files.contains_key(path) || plan.evicted_paths.contains(path));
        if auto_evict {
            self.check_file_limit_with_plan(new_file, &plan)?;
        }
        let hash = digest(&bytes, control, Stage::Repackage)?;
        let charged = bytes.len();
        admission.charged_bytes = charged;
        let (data, blob) = self.sources.intern(catalog, bytes, hash);
        admission.new_blob =
            blob.or_else(|| (!catalog.0.blobs.contains_key(&hash)).then(|| data.clone()));
        if new_file && let Some(stamp) = stamp_for_file {
            admission.new_file = Some((
                path.to_owned(),
                FileSnapshot::repackaged_stamp(FileStampProbe::Present(stamp)),
            ));
        }
        let resolved_key = FaceKey {
            content_digest: data.content_digest(),
            face_index: 0,
        };
        if let Some(query) = request.cluster
            && (query
                .base
                .is_some_and(|base| base.instance_key().is_default_for(resolved_key))
                || query
                    .excluded
                    .iter()
                    .any(|tried| tried.is_default_for(resolved_key)))
        {
            return Ok(None);
        }
        let physical = PhysicalFace {
            data,
            index: 0,
            metadata: Arc::clone(&record.metadata),
            cmap_bytes: 0,
            owned_charged_bytes: charged,
            last_used: 0,
        };
        let face = physical.resolve(provenance);
        let parsed = face
            .parser_face()
            .ok_or_else(|| source_changed(path, "pruned face is missing in snapshot"))?;
        if !request.supports_parsed(&classification, || Some(parsed.clone())) {
            return Ok(None);
        }
        let Some(mut pending) = matched(face.clone()) else {
            return Ok(None);
        };
        self.set_new_face_with_plan(catalog, &parsed, physical, &mut admission, &plan, control)?;
        admission.physical_path = Some(key);
        if plan.target_resident_bytes.is_some() {
            admission.eviction = Some(plan);
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    pub(super) fn prepare_native(
        &mut self,
        catalog: &Catalog,
        candidate: FontCandidate,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        opts: &crate::MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        control.check(Stage::Load)?;
        match candidate {
            FontCandidate::Loaded(face) => {
                if !request.supports(&face) {
                    return Ok(None);
                }
                let face = super::maybe_prune_explicit(self, &face, opts, control)?;
                Ok(
                    Pending::matched(face, MatchSource::Explicit, family_fallback_used)
                        .eligible(request),
                )
            }
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            FontCandidate::File {
                path,
                index,
                expected,
            } => self.prepare_platform_file(
                catalog,
                &expected,
                (&path, index),
                request,
                family_fallback_used,
                opts,
                control,
            ),
            #[cfg(target_vendor = "apple")]
            FontCandidate::Native(face) => {
                self.prepare_coretext(catalog, face, request, family_fallback_used, opts, control)
            }
        }
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    #[allow(clippy::too_many_arguments)]
    fn prepare_platform_file(
        &mut self,
        catalog: &Catalog,
        expected: &PlatformFace,
        (path, index): (&Path, u32),
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        opts: &crate::MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        if !opts.is_default_full() {
            return self.prepare_platform_file_pruned(
                catalog,
                expected,
                (path, index),
                request,
                family_fallback_used,
                opts,
                control,
            );
        }
        let key = self
            .sources
            .source_key(catalog, path)
            .map_err(|error| io_error(path, error))?;
        let mut admission = Admission::default();
        let mut plan = EvictionPlan::default();
        let mut preflight = None;
        let data = if let Some(data) = self.sources.known_data(catalog, &key) {
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            ))]
            if let Some(expected_stamp) = expected.expected_file_stamp {
                let retained_stamp = self.sources.known_stamp(catalog, &key);
                if retained_stamp != Some(expected_stamp) {
                    return Err(source_changed(
                        path,
                        "font file changed after platform discovery",
                    ));
                }
            }
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            if expected.post_script_alias_filter
                && let Some(ps_name) = expected.post_script_name.as_deref()
            {
                let has_ps = crate::sfnt::RawFace::parse(data.as_bytes(), index)
                    .ok()
                    .and_then(|raw| raw.table(b"name"))
                    .is_some_and(|table| crate::names::has_post_script_name(table, ps_name));
                if !has_ps {
                    return Ok(None);
                }
            }
            data
        } else {
            let mut opened = OpenPlatformFont::new(&key, control)?;
            let stamp_before = FileStamp::of_file(&opened.file);
            let Some(axes) = opened.probe(
                expected,
                index,
                request,
                &self.limits,
                &mut self.stats.preflight_bytes,
            )?
            else {
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                ))]
                if let Some(expected_stamp) = expected.expected_file_stamp
                    && (FileStamp::of_file(&opened.file) != Some(expected_stamp)
                        || FileStamp::of(&key) != Some(expected_stamp))
                {
                    return Err(source_changed(
                        path,
                        "font file changed during platform probe",
                    ));
                }
                return Ok(None);
            };
            preflight = Some(axes);
            plan = self.plan_resident_eviction(catalog, opened.len)?;
            let new_file =
                !self.sources.files.contains_key(&key) || plan.evicted_paths.contains(&key);
            self.check_file_limit_with_plan(new_file, &plan)?;
            let mut bytes = Vec::new();
            opened.rewind()?;
            crate::source::read_bounded_file(
                path,
                &mut opened.file,
                opened.len,
                self.resident_budget_with_plan(&plan),
                control,
                Stage::Load,
                &mut bytes,
            )?;
            let stamp_after = FileStamp::of_file(&opened.file);
            if stamp_before.is_none()
                || stamp_after != stamp_before
                || FileStamp::of(&key) != stamp_before
            {
                return Err(source_changed(
                    path,
                    "font bytes changed during snapshot acquisition",
                ));
            }
            #[cfg(windows)]
            opened.validate_dwrite_file_identity(expected)?;
            let hash = digest(&bytes, control, Stage::Load)?;
            admission.charged_bytes = bytes.len();
            let (data, blob) = self.sources.intern(catalog, bytes, hash);
            admission.new_blob =
                blob.or_else(|| (!catalog.0.blobs.contains_key(&hash)).then(|| data.clone()));
            admission.new_file =
                Some((key.clone(), FileSnapshot::whole(data.clone(), stamp_before)));
            data
        };
        let parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), index)
            .map_err(|error| source_changed(path, error))?;
        let axes = file_axes(expected, &parsed, path, control)?;
        if preflight.is_some_and(|preflight| preflight != axes) {
            return Err(source_changed(
                path,
                "font instance changed during snapshot acquisition",
            ));
        }
        #[cfg(windows)]
        if let Some(identity) = expected.dwrite_identity {
            let raw = parsed
                .raw_face()
                .ok_or_else(|| source_changed(path, "selected face has no table directory"))?;
            platform_file::validate_dwrite_metrics(identity, raw, path)?;
        }
        #[cfg(any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        ))]
        if !platform_file::matches_fontconfig_coverage(expected, &parsed, request) {
            return Ok(None);
        }
        let explicit = catalog.0.files.contains_key(&key);
        let source = if explicit {
            MatchSource::Explicit
        } else {
            MatchSource::Platform
        };
        let face_key = FaceKey {
            content_digest: data.content_digest(),
            face_index: index,
        };
        let path_key = (key.clone(), index);
        let mut physical = None;
        let face = if let Some(known) = initial_face(catalog, &key, face_key) {
            known.clone()
        } else {
            let provenance = if explicit {
                FaceProvenance::File(key.clone())
            } else {
                FaceProvenance::Platform {
                    service: catalog
                        .platform()
                        .expect("platform candidate has a service")
                        .service(),
                    path: Some(key.clone()),
                }
            };
            if let Some(known) = self.sources.path_face(&path_key, face_key)? {
                known.resolve(provenance)
            } else {
                let new = PhysicalFace {
                    data: data.clone(),
                    index,
                    metadata: self
                        .read_metadata_with_plan(catalog, path, &parsed, &plan, control)?,
                    cmap_bytes: 0,
                    owned_charged_bytes: 0,
                    last_used: 0,
                };
                let face = new.resolve(provenance);
                physical = Some(new);
                face
            }
        };
        expected.validate(&face, path)?;
        if !request.supports_parsed(&face.metadata().classification, || Some(parsed.clone())) {
            return Ok(None);
        }
        let face = face
            .with_instance(&axes, expected.fallback_scale)
            .map_err(|error| source_changed(path, error))?;
        let Some(mut pending) =
            Pending::matched(face, source, family_fallback_used).eligible(request)
        else {
            return Ok(None);
        };
        pending.record.used_platform_ranking = true;
        if let Some(physical) = physical {
            self.set_new_face_with_plan(
                catalog,
                &parsed,
                physical,
                &mut admission,
                &plan,
                control,
            )?;
            admission.physical_path = Some(path_key);
        }
        if path != key {
            admission.alias = Some((path.to_owned(), key));
        }
        if plan.target_resident_bytes.is_some() {
            admission.eviction = Some(plan);
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    #[allow(clippy::too_many_arguments)]
    fn prepare_platform_file_pruned(
        &mut self,
        catalog: &Catalog,
        expected: &PlatformFace,
        (path, index): (&Path, u32),
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        opts: &crate::MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let key = self
            .sources
            .source_key(catalog, path)
            .map_err(|error| io_error(path, error))?;
        let path_key = (key.clone(), index);
        let explicit = catalog.0.files.contains_key(&key);
        let source = if explicit {
            MatchSource::Explicit
        } else {
            MatchSource::Platform
        };
        let provenance = if explicit {
            FaceProvenance::File(key.clone())
        } else {
            FaceProvenance::Platform {
                service: catalog
                    .platform()
                    .expect("platform candidate has a service")
                    .service(),
                path: Some(key.clone()),
            }
        };

        if let Some(known) = self.sources.path_faces.get(&path_key) {
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            ))]
            if let Some(expected_stamp) = expected.expected_file_stamp {
                let retained_stamp = self.sources.known_stamp(catalog, &key);
                if retained_stamp != Some(expected_stamp) {
                    return Err(source_changed(
                        path,
                        "font file changed after platform discovery",
                    ));
                }
            }
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            if expected.post_script_alias_filter
                && let Some(ps_name) = expected.post_script_name.as_deref()
            {
                let has_ps = if let Some(table) =
                    crate::sfnt::RawFace::parse(known.data.as_bytes(), known.index)
                        .ok()
                        .and_then(|raw| raw.table(b"name"))
                {
                    crate::names::has_post_script_name(table, ps_name)
                } else if !opts.filter.retains(b"name") {
                    known.metadata.post_script_name.as_deref() == Some(ps_name)
                } else {
                    false
                };
                if !has_ps {
                    return Ok(None);
                }
            }
            let parsed = crate::sfnt::ParsedFace::parse(known.data.as_bytes(), known.index)
                .map_err(|error| source_changed(path, error))?;
            let known_unpruned = self.sources.known_data(catalog, &key);
            let axes = if opts.filter.retains(b"fvar") || !expected.has_variations() {
                file_axes(expected, &parsed, path, control)?
            } else if let Some(unpruned_data) = known_unpruned.as_ref() {
                let unpruned_parsed =
                    crate::sfnt::ParsedFace::parse(unpruned_data.as_bytes(), index)
                        .map_err(|error| source_changed(path, error))?;
                file_axes(expected, &unpruned_parsed, path, control)?
            } else if let Some(stamp) = self.sources.files.get(&key).and_then(FileSnapshot::stamp)
                && let Ok(file) = catalog.open_files().acquire(
                    &key,
                    stamp,
                    self.limits.max_open_files,
                    control,
                    Stage::Load,
                )
                && let Ok(dir) = crate::materialize::file_directory(
                    |offset, dest| file.read_exact_at(offset, dest, control, Stage::Load),
                    path,
                    file.size(),
                    index,
                    #[cfg(feature = "system-scan")]
                    None,
                )
            {
                let fvar = read_disk_table(
                    &file,
                    &dir,
                    b"fvar",
                    crate::platform::MAX_FVAR_TABLE_BYTES,
                    false,
                    control,
                )?;
                platform_file::axes(expected, fvar.as_deref(), path, control)?
            } else {
                expected.variations.clone()
            };
            #[cfg(windows)]
            if let Some(identity) = expected.dwrite_identity
                && opts.filter.retains(b"hmtx")
                && opts.filter.retains(b"HVAR")
                && opts.filter.retains(b"avar")
            {
                let raw = parsed
                    .raw_face()
                    .ok_or_else(|| source_changed(path, "selected face has no table directory"))?;
                platform_file::validate_dwrite_metrics(identity, raw, path)?;
            }
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            {
                let fc_ok = if opts.filter.retains(b"OS/2")
                    || expected.allowed_symbol_pages.is_none()
                {
                    platform_file::matches_fontconfig_coverage(expected, &parsed, request)
                } else if let Some(unpruned_data) = known_unpruned.as_ref() {
                    let unpruned_parsed =
                        crate::sfnt::ParsedFace::parse(unpruned_data.as_bytes(), index)
                            .map_err(|error| source_changed(path, error))?;
                    platform_file::matches_fontconfig_coverage(expected, &unpruned_parsed, request)
                } else if let Some(stamp) =
                    self.sources.files.get(&key).and_then(FileSnapshot::stamp)
                    && let Ok(file) = catalog.open_files().acquire(
                        &key,
                        stamp,
                        self.limits.max_open_files,
                        control,
                        Stage::Load,
                    )
                    && let Ok(dir) = crate::materialize::file_directory(
                        |offset, dest| file.read_exact_at(offset, dest, control, Stage::Load),
                        path,
                        file.size(),
                        index,
                        #[cfg(feature = "system-scan")]
                        None,
                    )
                {
                    let os2 = read_disk_table(&file, &dir, b"OS/2", 100, true, control)?;
                    let mut tables: Vec<([u8; 4], &[u8])> = Vec::with_capacity(5);
                    for tag in [b"head", b"hhea", b"maxp", b"cmap"] {
                        if let Some(slice) = parsed.table(tag) {
                            tables.push((*tag, slice));
                        }
                    }
                    if let Some(os2) = os2.as_deref() {
                        tables.push((*b"OS/2", os2));
                    }
                    let tmp = assemble_temp_sfnt(&tables, 0, path, control)?;
                    let tmp_parsed = crate::sfnt::ParsedFace::parse(&tmp, 0)
                        .map_err(|error| source_changed(path, error))?;
                    platform_file::matches_fontconfig_coverage(expected, &tmp_parsed, request)
                } else {
                    true
                };
                if !fc_ok {
                    return Ok(None);
                }
            }
            let face = known.resolve(provenance);
            if known.index == index && opts.filter.retains(b"name") {
                expected.validate(&face, path)?;
            } else {
                validate_pruned_platform_face(
                    expected,
                    index,
                    &face,
                    &parsed,
                    known_unpruned.as_ref(),
                    None,
                    path,
                    control,
                )?;
            }
            let supported = if filter_retains_shaping(&opts.filter) {
                request.supports_parsed(&face.metadata().classification, || Some(parsed.clone()))
            } else if let Some(unpruned_data) = known_unpruned.as_ref() {
                let unpruned_parsed =
                    crate::sfnt::ParsedFace::parse(unpruned_data.as_bytes(), index)
                        .map_err(|error| source_changed(path, error))?;
                request.supports_parsed(&face.metadata().classification, || Some(unpruned_parsed))
            } else {
                (!request.implicit || face.metadata().classification.allows_implicit_text())
                    && request.fallback.is_none_or(|fallback| {
                        crate::coverage::cluster::cmap_may_cover_with_os2(
                            parsed.table(b"cmap").unwrap_or_default(),
                            parsed.table(b"OS/2"),
                            parsed.number_of_glyphs(),
                            fallback.text,
                            fallback.rtl,
                            fallback.require_exact_variation,
                        )
                    })
            };
            if !supported {
                return Ok(None);
            }
            let face = face
                .with_instance(&axes, expected.fallback_scale)
                .map_err(|error| source_changed(path, error))?;
            let Some(mut pending) =
                Pending::matched(face, source, family_fallback_used).eligible(request)
            else {
                return Ok(None);
            };
            pending.record.used_platform_ranking = true;
            return Ok(Some(pending));
        }

        enum PrunedSourceInfo {
            Known {
                metadata: Arc<FaceMetadata>,
                axes: Vec<Variation>,
            },
            Disk {
                stamp: FileStamp,
                color_tables: crate::face::ColorTableFlags,
                pre_name: Option<Vec<u8>>,
                pre_os2: Option<Vec<u8>>,
                pre_post: Option<Vec<u8>>,
                pre_fvar: Option<Vec<u8>>,
            },
        }

        let mut admission = Admission::default();
        let mut plan = EvictionPlan::default();
        let mut preflight = None;
        let floor = catalog.stats().initial_resident_bytes;
        let auto_evict = self.resident_eviction == ResidentEvictionPolicy::EvictLru;
        let assembly_budget = if auto_evict {
            FontByteBudget::new(ResourceKind::ResidentBytes, floor, self.limits.max_bytes)
        } else {
            self.resident_budget_with_plan(&plan)
        };

        let (bytes, source_info) = if let Some(known_data) = self.sources.known_data(catalog, &key)
        {
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            ))]
            if let Some(expected_stamp) = expected.expected_file_stamp {
                let retained_stamp = self.sources.known_stamp(catalog, &key);
                if retained_stamp != Some(expected_stamp) {
                    return Err(source_changed(
                        path,
                        "font file changed after platform discovery",
                    ));
                }
            }
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            if expected.post_script_alias_filter
                && let Some(ps_name) = expected.post_script_name.as_deref()
            {
                let has_ps = crate::sfnt::RawFace::parse(known_data.as_bytes(), index)
                    .ok()
                    .and_then(|raw| raw.table(b"name"))
                    .is_some_and(|table| crate::names::has_post_script_name(table, ps_name));
                if !has_ps {
                    return Ok(None);
                }
            }
            let unpruned_parsed = crate::sfnt::ParsedFace::parse(known_data.as_bytes(), index)
                .map_err(|error| source_changed(path, error))?;
            let axes = file_axes(expected, &unpruned_parsed, path, control)?;
            #[cfg(windows)]
            if let Some(identity) = expected.dwrite_identity {
                let raw = unpruned_parsed
                    .raw_face()
                    .ok_or_else(|| source_changed(path, "selected face has no table directory"))?;
                platform_file::validate_dwrite_metrics(identity, raw, path)?;
            }
            #[cfg(any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            ))]
            if !platform_file::matches_fontconfig_coverage(expected, &unpruned_parsed, request) {
                return Ok(None);
            }
            let original_face_key = FaceKey {
                content_digest: known_data.content_digest(),
                face_index: index,
            };
            if let Some(explicit_face) = initial_face(catalog, &key, original_face_key).cloned() {
                expected.validate(&explicit_face, path)?;
                if !request.supports_parsed(&explicit_face.metadata().classification, || {
                    Some(unpruned_parsed.clone())
                }) {
                    return Ok(None);
                }
                let pruned = super::maybe_prune_explicit(self, &explicit_face, opts, control)?;
                let face = pruned
                    .with_instance(&axes, expected.fallback_scale)
                    .map_err(|error| source_changed(path, error))?;
                let Some(mut pending) =
                    Pending::matched(face, MatchSource::Explicit, family_fallback_used)
                        .eligible(request)
                else {
                    return Ok(None);
                };
                pending.record.used_platform_ranking = true;
                if path != key {
                    pending.admission = Some(Admission {
                        alias: Some((path.to_owned(), key)),
                        ..Admission::default()
                    });
                }
                return Ok(Some(pending));
            }
            let bytes = crate::materialize::assemble_from_bytes(
                known_data.as_bytes(),
                index,
                path,
                &opts.filter,
                opts.bitmap_strikes,
                assembly_budget,
                control,
            )?;
            if auto_evict {
                let remaining = self
                    .limits
                    .max_bytes
                    .saturating_sub(self.stats.resident_font_bytes);
                if self.stats.resident_font_bytes > self.limits.max_bytes || bytes.len() > remaining
                {
                    plan = self.plan_resident_eviction(catalog, bytes.len() as u64)?;
                }
            }
            let metadata =
                self.read_metadata_with_plan(catalog, path, &unpruned_parsed, &plan, control)?;
            let unpruned_face = ResolvedFace::new(
                known_data.clone(),
                index,
                Arc::clone(&metadata),
                provenance.clone(),
            );
            expected.validate(&unpruned_face, path)?;
            if !request.supports_parsed(&metadata.classification, || Some(unpruned_parsed)) {
                return Ok(None);
            }
            (bytes, PrunedSourceInfo::Known { metadata, axes })
        } else {
            let mut opened = OpenPlatformFont::new(&key, control)?;
            let stamp_before = FileStamp::of_file(&opened.file).ok_or_else(|| {
                source_changed(path, "font file metadata unavailable during platform load")
            })?;
            if let Some(existing_stamp) = self.sources.files.get(&key).and_then(FileSnapshot::stamp)
                && existing_stamp != stamp_before
            {
                return Err(source_changed(
                    path,
                    "font file changed between collection face admissions",
                ));
            }
            let Some(axes) = opened.probe(
                expected,
                index,
                request,
                &self.limits,
                &mut self.stats.preflight_bytes,
            )?
            else {
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                ))]
                if let Some(expected_stamp) = expected.expected_file_stamp
                    && (FileStamp::of_file(&opened.file) != Some(expected_stamp)
                        || FileStamp::of(&key) != Some(expected_stamp))
                {
                    return Err(source_changed(
                        path,
                        "font file changed during platform probe",
                    ));
                }
                return Ok(None);
            };
            preflight = Some(axes);
            if !auto_evict {
                self.check_file_limit_with_plan(
                    !explicit && !self.sources.files.contains_key(&key),
                    &plan,
                )?;
            }
            let pool = catalog.open_files();
            let file = pool.acquire(
                &key,
                stamp_before,
                self.limits.max_open_files,
                control,
                Stage::Load,
            )?;
            let directory = crate::materialize::file_directory(
                |offset, dest| file.read_exact_at(offset, dest, control, Stage::Load),
                path,
                file.size(),
                index,
                #[cfg(feature = "system-scan")]
                None,
            )?;
            let color_tables =
                crate::face::ColorTableFlags::from_table_tags(directory.keys().copied());
            let (pre_name, pre_os2, pre_post, pre_fvar) = if filter_retains_metadata(&opts.filter) {
                (None, None, None, None)
            } else {
                let name_limit = self.limits.max_metadata_bytes.max(2 * 1024 * 1024);
                let pre_name = if opts.filter.retains(b"name") {
                    None
                } else {
                    read_disk_table(&file, &directory, b"name", name_limit, false, control)?
                };
                let pre_os2 = if opts.filter.retains(b"OS/2") {
                    None
                } else {
                    read_disk_table(&file, &directory, b"OS/2", 100, true, control)?
                };
                let pre_post = if opts.filter.retains(b"post") {
                    None
                } else {
                    read_disk_table(&file, &directory, b"post", 32, true, control)?
                };
                let pre_fvar = if opts.filter.retains(b"fvar") {
                    None
                } else {
                    read_disk_table(
                        &file,
                        &directory,
                        b"fvar",
                        crate::platform::MAX_FVAR_TABLE_BYTES,
                        false,
                        control,
                    )?
                };
                (pre_name, pre_os2, pre_post, pre_fvar)
            };
            let bytes = crate::materialize::assemble_from_pooled_file(
                Arc::clone(&file),
                directory,
                path,
                &opts.filter,
                opts.bitmap_strikes,
                assembly_budget,
                control,
                #[cfg(feature = "system-scan")]
                None,
            )?;
            if auto_evict {
                let remaining = self
                    .limits
                    .max_bytes
                    .saturating_sub(self.stats.resident_font_bytes);
                if self.stats.resident_font_bytes > self.limits.max_bytes || bytes.len() > remaining
                {
                    plan = self.plan_resident_eviction(catalog, bytes.len() as u64)?;
                }
            }
            if !file.verify_open_stamp()
                || FileStamp::of_file(&opened.file) != Some(stamp_before)
                || FileStamp::of(&key) != Some(stamp_before)
            {
                pool.evict_entry(&key, stamp_before);
                return Err(source_changed(
                    path,
                    "font bytes changed during pruned snapshot acquisition",
                ));
            }
            #[cfg(windows)]
            opened.validate_dwrite_file_identity(expected)?;
            (
                bytes,
                PrunedSourceInfo::Disk {
                    stamp: stamp_before,
                    color_tables,
                    pre_name,
                    pre_os2,
                    pre_post,
                    pre_fvar,
                },
            )
        };

        crate::materialize::validate_output(&bytes).map_err(|error| source_changed(path, error))?;
        let stamp_for_file = match &source_info {
            PrunedSourceInfo::Disk { stamp, .. } => Some(*stamp),
            PrunedSourceInfo::Known { .. } => None,
        };
        let new_file = stamp_for_file.is_some()
            && !explicit
            && (!self.sources.files.contains_key(&key) || plan.evicted_paths.contains(&key));
        if auto_evict {
            self.check_file_limit_with_plan(new_file, &plan)?;
        }
        let hash = digest(&bytes, control, Stage::Repackage)?;
        let charged = bytes.len();
        admission.charged_bytes = charged;
        let (data, blob) = self.sources.intern(catalog, bytes, hash);
        admission.new_blob =
            blob.or_else(|| (!catalog.0.blobs.contains_key(&hash)).then(|| data.clone()));
        if new_file && let Some(stamp) = stamp_for_file {
            admission.new_file = Some((
                key.clone(),
                FileSnapshot::repackaged_stamp(FileStampProbe::Present(stamp)),
            ));
        }

        let parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), 0)
            .map_err(|error| source_changed(path, error))?;
        let (physical, face, axes) = match source_info {
            PrunedSourceInfo::Known { metadata, axes } => {
                let physical = PhysicalFace {
                    data: data.clone(),
                    index: 0,
                    metadata,
                    cmap_bytes: 0,
                    owned_charged_bytes: charged,
                    last_used: 0,
                };
                let face = physical.resolve(provenance);
                (physical, face, axes)
            }
            PrunedSourceInfo::Disk {
                color_tables,
                pre_name,
                pre_os2,
                pre_post,
                pre_fvar,
                ..
            } => {
                let axes = if opts.filter.retains(b"fvar") {
                    file_axes(expected, &parsed, path, control)?
                } else {
                    platform_file::axes(expected, pre_fvar.as_deref(), path, control)?
                };
                if preflight.is_some_and(|preflight| preflight != axes) {
                    return Err(source_changed(
                        path,
                        "font instance changed during pruned snapshot acquisition",
                    ));
                }
                #[cfg(windows)]
                if let Some(identity) = expected.dwrite_identity
                    && opts.filter.retains(b"hmtx")
                    && opts.filter.retains(b"HVAR")
                    && opts.filter.retains(b"avar")
                {
                    let raw = parsed.raw_face().ok_or_else(|| {
                        source_changed(path, "selected face has no table directory")
                    })?;
                    platform_file::validate_dwrite_metrics(identity, raw, path)?;
                }
                #[cfg(any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd"
                ))]
                if opts.filter.retains(b"OS/2")
                    && !platform_file::matches_fontconfig_coverage(expected, &parsed, request)
                {
                    return Ok(None);
                }
                let mut metadata = if filter_retains_metadata(&opts.filter) {
                    self.read_metadata_with_plan(catalog, path, &parsed, &plan, control)?
                } else {
                    let mut meta_tables: Vec<([u8; 4], &[u8])> = Vec::with_capacity(9);
                    for tag in [b"head", b"hhea", b"maxp", b"hmtx", b"cmap"] {
                        if let Some(slice) = parsed.table(tag) {
                            meta_tables.push((*tag, slice));
                        }
                    }
                    if let Some(slice) = parsed.table(b"name").or(pre_name.as_deref()) {
                        meta_tables.push((*b"name", slice));
                    }
                    if let Some(slice) = parsed.table(b"OS/2").or(pre_os2.as_deref()) {
                        meta_tables.push((*b"OS/2", slice));
                    }
                    if let Some(slice) = parsed.table(b"post").or(pre_post.as_deref()) {
                        meta_tables.push((*b"post", slice));
                    }
                    if let Some(slice) = parsed.table(b"fvar").or(pre_fvar.as_deref()) {
                        meta_tables.push((*b"fvar", slice));
                    }
                    let meta_sfnt = assemble_temp_sfnt(&meta_tables, 0, path, control)?;
                    let meta_parsed = crate::sfnt::ParsedFace::parse(&meta_sfnt, 0)
                        .map_err(|error| source_changed(path, error))?;
                    match self.read_metadata_with_plan(catalog, path, &meta_parsed, &plan, control)
                    {
                        Ok(meta) => meta,
                        Err(error) => {
                            if matches!(error, Error::SourceChanged { .. })
                                && let Some(loc) = expected.location_metadata.as_ref()
                            {
                                let meta_used = self
                                    .stats
                                    .snapshot_metadata_bytes
                                    .saturating_sub(plan.freed_metadata_bytes)
                                    .saturating_add(size_of::<FaceMetadata>())
                                    .saturating_add(loc.heap_bytes());
                                check_limit(
                                    ResourceKind::MetadataBytes,
                                    meta_used,
                                    self.limits.max_metadata_bytes,
                                )?;
                                Arc::clone(loc)
                            } else {
                                return Err(error);
                            }
                        }
                    }
                };
                if !color_tables.is_empty() {
                    Arc::make_mut(&mut metadata).color_tables |= color_tables;
                }
                let physical = PhysicalFace {
                    data: data.clone(),
                    index: 0,
                    metadata,
                    cmap_bytes: 0,
                    owned_charged_bytes: charged,
                    last_used: 0,
                };
                let face = physical.resolve(provenance);
                if index == 0 && opts.filter.retains(b"name") {
                    expected.validate(&face, path)?;
                } else {
                    validate_pruned_platform_face(
                        expected,
                        index,
                        &face,
                        &parsed,
                        None,
                        pre_name.as_deref(),
                        path,
                        control,
                    )?;
                }
                if filter_retains_shaping(&opts.filter)
                    && !request
                        .supports_parsed(&face.metadata().classification, || Some(parsed.clone()))
                {
                    return Ok(None);
                }
                (physical, face, axes)
            }
        };
        let face = face
            .with_instance(&axes, expected.fallback_scale)
            .map_err(|error| source_changed(path, error))?;
        let Some(mut pending) =
            Pending::matched(face, source, family_fallback_used).eligible(request)
        else {
            return Ok(None);
        };
        pending.record.used_platform_ranking = true;
        self.set_new_face_with_plan(catalog, &parsed, physical, &mut admission, &plan, control)?;
        admission.physical_path = Some(path_key);
        if path != key {
            admission.alias = Some((path.to_owned(), key));
        }
        if plan.target_resident_bytes.is_some() {
            admission.eviction = Some(plan);
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    #[allow(clippy::too_many_arguments)]
    fn prepare_coretext(
        &mut self,
        catalog: &Catalog,
        candidate: NativeFace,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        opts: &crate::MaterializeOptions,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let key = candidate.path.as_ref().map(|path| {
            self.sources
                .source_key(catalog, path)
                .unwrap_or_else(|_| path.clone())
        });
        let cache_key = (key, candidate);
        let (key, candidate) = &cache_key;
        let matched = |face: &ResolvedFace| -> Result<Pending, Error> {
            let face = face
                .with_instance(&candidate.variations, 1.0)
                .map_err(|error| source_changed(candidate.diagnostic_path(), error))?;
            let source = match face.provenance() {
                FaceProvenance::File(_) | FaceProvenance::Memory => MatchSource::Explicit,
                _ => MatchSource::Platform,
            };
            let mut pending = Pending::matched(face, source, family_fallback_used);
            pending.record.used_platform_ranking = true;
            pending.record.origin = Some(candidate.clone());
            Ok(pending)
        };
        let path = candidate.diagnostic_path();
        if let Some(entry) = self.sources.native_faces.get(&cache_key) {
            let supported = if filter_retains_shaping(&opts.filter) {
                request.supports(&entry.face)
            } else {
                candidate.check_eligibility(request.fallback, request.implicit, control)?
            };
            return Ok(if supported {
                matched(&entry.face)?.eligible(request)
            } else {
                None
            });
        }
        if !candidate.check_eligibility(request.fallback, request.implicit, control)? {
            return Ok(None);
        }
        let limits = self.limits.clone();
        let mut admission = Admission::default();
        let mut plan = EvictionPlan::default();
        let mut physical = None;
        let mut cached = None;
        let mut pre_metadata: Option<Arc<FaceMetadata>> = None;
        let mut pre_validated = false;
        let mut unpruned_color_tables = crate::face::ColorTableFlags::NONE;
        for ((source, origin), entry) in &self.sources.native_faces {
            control.check(Stage::Load)?;
            if source == key && origin.post_script_name == candidate.post_script_name {
                let matched_data = if opts.is_default_full() {
                    candidate.matches_data(entry.face.bytes(), entry.face.face_index(), control)?
                } else {
                    candidate.matches_pruned_data(
                        entry.face.bytes(),
                        entry.face.face_index(),
                        control,
                    )?
                };
                if matched_data {
                    cached = Some(entry.face.clone());
                    break;
                }
            }
        }
        let face = if let Some(face) = cached {
            face
        } else {
            let (data, index, whole) = if let Some(data) = key
                .as_ref()
                .and_then(|key| self.sources.known_data(catalog, key))
            {
                let mut found = None;
                for index in 0..face_count(data.as_bytes()) {
                    let matched_data = if opts.is_default_full() {
                        candidate.matches_data(data.as_bytes(), index, control)?
                    } else {
                        candidate.matches_pruned_data(data.as_bytes(), index, control)?
                    };
                    if matched_data {
                        found = Some(index);
                        break;
                    }
                }
                let index = found.ok_or_else(|| {
                    source_changed(path, "native selection differs from admitted bytes")
                })?;
                if opts.is_default_full() {
                    (data, index, true)
                } else {
                    if let Some(explicit_key) = key.as_ref() {
                        let original_face_key = FaceKey {
                            content_digest: data.content_digest(),
                            face_index: index,
                        };
                        if let Some(explicit_face) =
                            initial_face(catalog, explicit_key, original_face_key).cloned()
                        {
                            candidate.validate(&explicit_face)?;
                            if !request.supports(&explicit_face) {
                                return Ok(None);
                            }
                            let pruned =
                                super::maybe_prune_explicit(self, &explicit_face, opts, control)?;
                            let Some(mut pending) = matched(&pruned)?.eligible(request) else {
                                return Ok(None);
                            };
                            if let Some((alias, canonical)) = candidate
                                .path
                                .as_ref()
                                .zip(key.as_ref())
                                .filter(|(alias, canonical)| alias != canonical)
                            {
                                admission.alias = Some((alias.clone(), canonical.clone()));
                                pending.admission = Some(admission);
                            }
                            return Ok(Some(pending));
                        }
                    }
                    let unpruned_parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), index)
                        .map_err(|error| source_changed(path, error))?;
                    let floor = catalog.stats().initial_resident_bytes;
                    let auto_evict = self.resident_eviction == ResidentEvictionPolicy::EvictLru;
                    let assembly_budget = if auto_evict {
                        FontByteBudget::new(
                            ResourceKind::ResidentBytes,
                            floor,
                            self.limits.max_bytes,
                        )
                    } else {
                        self.resident_budget()
                    };
                    let bytes = crate::materialize::assemble_from_bytes(
                        data.as_bytes(),
                        index,
                        path,
                        &opts.filter,
                        opts.bitmap_strikes,
                        assembly_budget,
                        control,
                    )?;
                    if auto_evict {
                        let remaining = self
                            .limits
                            .max_bytes
                            .saturating_sub(self.stats.resident_font_bytes);
                        if self.stats.resident_font_bytes > self.limits.max_bytes
                            || bytes.len() > remaining
                        {
                            plan = self.plan_resident_eviction(catalog, bytes.len() as u64)?;
                        }
                    }
                    let unpruned_metadata = self.read_metadata_with_plan(
                        catalog,
                        path,
                        &unpruned_parsed,
                        &plan,
                        control,
                    )?;
                    let unpruned_provenance = match key
                        .as_ref()
                        .filter(|key| catalog.0.files.contains_key(*key))
                    {
                        Some(explicit) => FaceProvenance::File(explicit.clone()),
                        None => FaceProvenance::Platform {
                            service: "Core Text",
                            path: key.clone(),
                        },
                    };
                    let unpruned_face = ResolvedFace::new(
                        data.clone(),
                        index,
                        Arc::clone(&unpruned_metadata),
                        unpruned_provenance,
                    );
                    candidate.validate(&unpruned_face)?;
                    if !request.supports_parsed(&unpruned_metadata.classification, || {
                        Some(unpruned_parsed)
                    }) {
                        return Ok(None);
                    }
                    pre_metadata = Some(unpruned_metadata);
                    pre_validated = true;
                    let hash = digest(&bytes, control, Stage::Repackage)?;
                    admission.charged_bytes = bytes.len();
                    let (pruned_data, blob) = self.sources.intern(catalog, bytes, hash);
                    admission.new_blob = blob.or_else(|| {
                        (!catalog.0.blobs.contains_key(&hash)).then(|| pruned_data.clone())
                    });
                    (pruned_data, 0, false)
                }
            } else {
                let floor = catalog.stats().initial_resident_bytes;
                let auto_evict = self.resident_eviction == ResidentEvictionPolicy::EvictLru;
                let initial_new_source = key
                    .as_ref()
                    .is_none_or(|key| !self.sources.files.contains_key(key));
                if !auto_evict {
                    self.check_file_limit(initial_new_source)?;
                }
                let shared = if opts.is_default_full()
                    && let Some(shared_key) = key.as_ref().filter(|_| initial_new_source)
                {
                    let mut preflight = self.stats.preflight_bytes;
                    let res = super::shared_collection::shared_collection(
                        candidate,
                        shared_key,
                        |len| {
                            if !auto_evict {
                                let budget = self.resident_budget();
                                return (len <= budget.remaining() as u64).then_some(budget);
                            }
                            let candidate_plan = self.plan_resident_eviction(catalog, len).ok()?;
                            let new_src = !self.sources.files.contains_key(shared_key)
                                || candidate_plan.evicted_paths.contains(shared_key);
                            self.check_file_limit_with_plan(new_src, &candidate_plan)
                                .ok()?;
                            let budget = self.resident_budget_with_plan(&candidate_plan);
                            (len <= budget.remaining() as u64).then_some(budget)
                        },
                        &limits,
                        &mut preflight,
                        control,
                    );
                    self.stats.preflight_bytes = preflight;
                    res?
                } else {
                    None
                };
                let is_collection = shared.is_some();
                let (bytes, index, stamp) = match shared {
                    Some(shared) => {
                        plan = self.plan_resident_eviction(catalog, shared.bytes.len() as u64)?;
                        admission.retained_probe_bytes = shared.bytes.len();
                        (shared.bytes, shared.index, shared.stamp)
                    }
                    None => {
                        let pool = catalog.open_files();
                        let disk_pool = Some((pool.as_ref(), self.limits.max_open_files, None));
                        let assembly_budget = if auto_evict {
                            FontByteBudget::new(
                                ResourceKind::ResidentBytes,
                                floor,
                                self.limits.max_bytes,
                            )
                        } else {
                            self.resident_budget()
                        };
                        let bytes = candidate.snapshot_with_options(
                            &opts.filter,
                            opts.bitmap_strikes,
                            disk_pool,
                            assembly_budget,
                            control,
                        )?;
                        if auto_evict {
                            let remaining = self
                                .limits
                                .max_bytes
                                .saturating_sub(self.stats.resident_font_bytes);
                            if self.stats.resident_font_bytes > self.limits.max_bytes
                                || bytes.len() > remaining
                            {
                                plan = self.plan_resident_eviction(catalog, bytes.len() as u64)?;
                            }
                        }
                        if !opts.is_default_full() {
                            if filter_retains_metadata(&opts.filter) {
                                unpruned_color_tables =
                                    crate::face::ColorTableFlags::from_table_tags(
                                        candidate
                                            .table_directory(control)?
                                            .into_iter()
                                            .map(|entry| entry.tag),
                                    );
                            } else {
                                let loc_meta =
                                    Arc::new(candidate.location_metadata(&limits, control)?);
                                let meta_used = self
                                    .stats
                                    .snapshot_metadata_bytes
                                    .saturating_sub(plan.freed_metadata_bytes)
                                    .saturating_add(size_of::<FaceMetadata>())
                                    .saturating_add(loc_meta.heap_bytes());
                                check_limit(
                                    ResourceKind::MetadataBytes,
                                    meta_used,
                                    limits.max_metadata_bytes,
                                )?;
                                pre_metadata = Some(loc_meta);
                            }
                        }
                        (bytes, 0, None)
                    }
                };
                let new_source = key.as_ref().is_none_or(|key| {
                    !self.sources.files.contains_key(key) || plan.evicted_paths.contains(key)
                });
                if auto_evict {
                    self.check_file_limit_with_plan(new_source, &plan)?;
                }
                let hash = digest(&bytes, control, Stage::Load)?;
                admission.charged_bytes = bytes.len();
                let (data, blob) = self.sources.intern(catalog, bytes, hash);
                admission.new_blob =
                    blob.or_else(|| (!catalog.0.blobs.contains_key(&hash)).then(|| data.clone()));
                admission.anonymous = key.is_none();
                if let Some(key) = key.as_ref().filter(|_| new_source) {
                    let snapshot = if is_collection {
                        FileSnapshot::whole(data.clone(), stamp)
                    } else {
                        FileSnapshot::repackaged(key)
                    };
                    admission.new_file = Some((key.clone(), snapshot));
                }
                (data, index, is_collection)
            };
            let face_key = FaceKey {
                content_digest: data.content_digest(),
                face_index: index,
            };
            let path_key = key
                .as_ref()
                .filter(|_| whole)
                .map(|key| (key.clone(), index));
            if let Some(face) = path_key
                .as_ref()
                .and_then(|(path, _)| initial_face(catalog, path, face_key))
            {
                face.clone()
            } else {
                let provenance = match key
                    .as_ref()
                    .filter(|key| catalog.0.files.contains_key(*key))
                {
                    Some(explicit) => FaceProvenance::File(explicit.clone()),
                    None => FaceProvenance::Platform {
                        service: "Core Text",
                        path: key.clone(),
                    },
                };
                let known = match &path_key {
                    Some(key) => self.sources.path_face(key, face_key)?,
                    None => None,
                };
                if let Some(known) = known {
                    known.resolve(provenance)
                } else {
                    let parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), index)
                        .map_err(|error| source_changed(path, error))?;
                    let mut metadata = if let Some(meta) = pre_metadata {
                        meta
                    } else {
                        self.read_metadata_with_plan(catalog, path, &parsed, &plan, control)?
                    };
                    if !unpruned_color_tables.is_empty() {
                        Arc::make_mut(&mut metadata).color_tables |= unpruned_color_tables;
                    }
                    let new = PhysicalFace {
                        data,
                        index,
                        metadata,
                        cmap_bytes: 0,
                        owned_charged_bytes: 0,
                        last_used: 0,
                    };
                    let face = new.resolve(provenance);
                    physical = Some(new);
                    admission.physical_path = path_key;
                    face
                }
            }
        };
        if !pre_validated {
            if opts.filter.retains(b"name") {
                candidate.validate(&face)?;
            } else {
                let parsed = face
                    .parser_face()
                    .ok_or_else(|| source_changed(path, "selected face is missing in snapshot"))?;
                let name_bytes =
                    candidate.table_prefix(b"name", limits.max_metadata_bytes, control)?;
                let mut val_tables: Vec<([u8; 4], &[u8])> = Vec::with_capacity(4);
                for tag in [b"head", b"hhea", b"maxp"] {
                    if let Some(slice) = parsed.table(tag) {
                        val_tables.push((*tag, slice));
                    }
                }
                if !name_bytes.is_empty() {
                    val_tables.push((*b"name", &name_bytes));
                }
                let val_sfnt = assemble_temp_sfnt(&val_tables, 0, path, control)?;
                let val_face = ResolvedFace::new(
                    FontData::new(val_sfnt, [0u8; 32]),
                    0,
                    Arc::new(face.metadata().clone()),
                    face.provenance().clone(),
                );
                candidate.validate(&val_face)?;
            }
            if filter_retains_shaping(&opts.filter) && !request.supports(&face) {
                return Ok(None);
            }
        }
        let Some(mut pending) = matched(&face)?.eligible(request) else {
            return Ok(None);
        };
        if let Some(physical) = physical {
            let parsed = face
                .parser_face()
                .ok_or_else(|| source_changed(path, "selected face is missing in snapshot"))?;
            self.set_new_face_with_plan(
                catalog,
                &parsed,
                physical,
                &mut admission,
                &plan,
                control,
            )?;
        }
        if let Some((alias, canonical)) = candidate
            .path
            .as_ref()
            .zip(key.as_ref())
            .filter(|(alias, canonical)| alias != canonical)
        {
            admission.alias = Some((alias.clone(), canonical.clone()));
        }
        if admission.physical.is_some()
            || self.sources.native_faces.len() < limits.max_faces.saturating_mul(2)
        {
            let owned_repackaged = if admission.physical_path.is_none() {
                admission
                    .physical
                    .as_ref()
                    .map(|face| (face.cmap_bytes, admission.charged_bytes))
            } else {
                None
            };
            admission.native = Some((
                cache_key,
                NativeEntry {
                    face,
                    owned_repackaged,
                    last_used: 0,
                },
            ));
        }
        if plan.target_resident_bytes.is_some() {
            admission.eviction = Some(plan);
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    pub(super) fn native_origin(
        &mut self,
        font: Option<&FontQuery>,
        base: &ResolvedFace,
        control: &dyn Checkpoint,
    ) -> Result<Option<NativeFace>, Error> {
        if let Some(font) = font
            && let Some(primary) = self
                .selections
                .get(&SelectionKey::Primary(Arc::new(font.clone())))
            && primary.selected.face.instance_key() == base.instance_key()
            && let Some(origin) = &primary.origin
        {
            return Ok(Some(origin.clone()));
        }
        let key = base.face_key();
        if let Some(origin) = self.sources.registered.get(&key) {
            return Ok(origin.clone());
        }
        let origin = coretext::registered_base(base, control)?;
        if self.sources.registered.len() < 1024 {
            self.sources.registered.insert(key, origin.clone());
        }
        Ok(origin)
    }
}

fn initial_face<'a>(catalog: &'a Catalog, path: &Path, key: FaceKey) -> Option<&'a ResolvedFace> {
    if catalog.0.files.get(path)?.content_digest() != key.content_digest {
        return None;
    }
    catalog
        .initial_faces()
        .iter()
        .find(|face| face.face_key() == key)
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn filter_retains_metadata(filter: &crate::TableSnapshotFilter) -> bool {
    filter.retains(b"name")
        && filter.retains(b"OS/2")
        && filter.retains(b"post")
        && filter.retains(b"fvar")
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn filter_retains_shaping(filter: &crate::TableSnapshotFilter) -> bool {
    filter.retains(b"OS/2")
        && crate::coverage::cluster::SHAPING_TABLES
            .iter()
            .all(|tag| filter.retains(tag))
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn assemble_temp_sfnt(
    tables: &[([u8; 4], &[u8])],
    index: u32,
    path: &Path,
    control: &dyn Checkpoint,
) -> Result<Vec<u8>, Error> {
    let budget = FontByteBudget::new(ResourceKind::ResidentBytes, 0, usize::MAX);
    let sfnt = crate::sfnt::from_ranges(
        tables
            .iter()
            .map(|(tag, slice)| (u32::from_be_bytes(*tag), slice.len(), *slice)),
        budget,
        control,
        path,
        |slice, start, dest| {
            dest.copy_from_slice(&slice[start..start + dest.len()]);
            Ok(())
        },
    )?;
    if index == 0 {
        return Ok(sfnt);
    }
    let count = index
        .checked_add(1)
        .filter(|&count| count <= 65_536)
        .ok_or_else(|| source_changed(path, "collection index exceeds validation wrapper bound"))?;
    let header_len = 12usize
        .checked_add((count as usize).saturating_mul(4))
        .ok_or_else(|| source_changed(path, "collection header overflow"))?;
    let sfnt_start = u32::try_from(header_len)
        .map_err(|_| source_changed(path, "collection header exceeds u32"))?;
    let total = header_len
        .checked_add(sfnt.len())
        .ok_or_else(|| source_changed(path, "collection wrapper size overflow"))?;
    let mut ttc = Vec::new();
    ttc.try_reserve_exact(total)
        .map_err(|_| source_changed(path, "failed to allocate validation collection wrapper"))?;
    ttc.extend_from_slice(b"ttcf");
    ttc.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    ttc.extend_from_slice(&count.to_be_bytes());
    for _ in 0..count {
        ttc.extend_from_slice(&sfnt_start.to_be_bytes());
    }
    ttc.extend_from_slice(&sfnt);
    let num_tables = usize::from(u16::from_be_bytes([sfnt[4], sfnt[5]]));
    for table_idx in 0..num_tables {
        let field = header_len + 20 + table_idx * 16;
        let orig = u32::from_be_bytes(ttc[field..field + 4].try_into().unwrap());
        let shifted = orig
            .checked_add(sfnt_start)
            .ok_or_else(|| source_changed(path, "validation wrapper offset overflow"))?;
        ttc[field..field + 4].copy_from_slice(&shifted.to_be_bytes());
    }
    Ok(ttc)
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn read_disk_table(
    file: &crate::io_pool::PooledFile,
    directory: &std::collections::BTreeMap<[u8; 4], (u32, usize)>,
    tag: &[u8; 4],
    max_len: usize,
    prefix_only: bool,
    control: &dyn Checkpoint,
) -> Result<Option<Vec<u8>>, Error> {
    let Some(&(offset, len)) = directory.get(tag) else {
        return Ok(None);
    };
    let to_read = if prefix_only {
        len.min(max_len)
    } else {
        check_limit(ResourceKind::SystemTableBytes, len, max_len)?;
        len
    };
    if to_read == 0 {
        return Ok(None);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(to_read)
        .map_err(|_| crate::error::source_error(Path::new("font"), "table allocation failed"))?;
    buf.resize(to_read, 0);
    file.read_exact_at(u64::from(offset), &mut buf, control, Stage::Load)?;
    Ok(Some(buf))
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn encode_minimal_name_table(metadata: &FaceMetadata) -> Vec<u8> {
    use crate::face::FamilyNameKind;
    use crate::sfnt::name_id;

    let mut records: Vec<(u16, &str)> = Vec::new();
    for fam in &metadata.families {
        let id = match fam.kind {
            FamilyNameKind::Typographic => name_id::TYPOGRAPHIC_FAMILY,
            FamilyNameKind::Legacy => name_id::FAMILY,
            FamilyNameKind::WeightStretchStyle => name_id::WWS_FAMILY,
        };
        records.push((id, fam.name.as_str()));
    }
    if let Some(ps) = metadata.post_script_name.as_deref() {
        records.push((name_id::POST_SCRIPT_NAME, ps));
    }
    records.sort_unstable_by_key(|&(id, _)| id);

    let mut encoded_records: Vec<(u16, Vec<u8>)> = Vec::with_capacity(records.len());
    let mut total_strings = 0usize;
    for (id, text) in records {
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        if utf16.len() > usize::from(u16::MAX)
            || total_strings.saturating_add(utf16.len()) > usize::from(u16::MAX)
            || encoded_records.len() >= usize::from(u16::MAX)
        {
            continue;
        }
        total_strings += utf16.len();
        encoded_records.push((id, utf16));
    }
    let header_len = 6 + encoded_records.len() * 12;
    let mut out = vec![0u8; header_len];
    out[2..4].copy_from_slice(&(encoded_records.len() as u16).to_be_bytes());
    out[4..6].copy_from_slice(&(header_len as u16).to_be_bytes());
    for (idx, (id, utf16)) in encoded_records.into_iter().enumerate() {
        let rec = 6 + idx * 12;
        let str_off = (out.len() - header_len) as u16;
        out[rec..rec + 2].copy_from_slice(&3u16.to_be_bytes());
        out[rec + 2..rec + 4].copy_from_slice(&1u16.to_be_bytes());
        out[rec + 4..rec + 6].copy_from_slice(&0x0409u16.to_be_bytes());
        out[rec + 6..rec + 8].copy_from_slice(&id.to_be_bytes());
        out[rec + 8..rec + 10].copy_from_slice(&(utf16.len() as u16).to_be_bytes());
        out[rec + 10..rec + 12].copy_from_slice(&str_off.to_be_bytes());
        out.extend_from_slice(&utf16);
    }
    out
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
#[allow(clippy::too_many_arguments)]
fn validate_pruned_platform_face(
    expected: &PlatformFace,
    index: u32,
    face: &ResolvedFace,
    parsed: &crate::sfnt::ParsedFace<'_>,
    known_unpruned: Option<&FontData>,
    pre_name: Option<&[u8]>,
    path: &Path,
    control: &dyn Checkpoint,
) -> Result<(), Error> {
    if let Some(unpruned) = known_unpruned {
        let unpruned_face = ResolvedFace::new(
            unpruned.clone(),
            index,
            Arc::new(face.metadata().clone()),
            face.provenance().clone(),
        );
        return expected.validate(&unpruned_face, path);
    }
    let synth_name;
    let name_slice = if let Some(table) = parsed.table(b"name").or(pre_name) {
        table
    } else {
        synth_name = encode_minimal_name_table(face.metadata());
        &synth_name
    };
    let mut val_tables: Vec<([u8; 4], &[u8])> = Vec::with_capacity(4);
    for tag in [b"head", b"hhea", b"maxp"] {
        if let Some(slice) = parsed.table(tag) {
            val_tables.push((*tag, slice));
        }
    }
    val_tables.push((*b"name", name_slice));
    let val_bytes = assemble_temp_sfnt(&val_tables, index, path, control)?;
    let val_face = ResolvedFace::new(
        FontData::new(val_bytes, [0u8; 32]),
        index,
        Arc::new(face.metadata().clone()),
        face.provenance().clone(),
    );
    expected.validate(&val_face, path)
}

#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn file_axes(
    expected: &PlatformFace,
    face: &crate::sfnt::ParsedFace<'_>,
    path: &Path,
    control: &dyn Checkpoint,
) -> Result<Vec<Variation>, Error> {
    let table = expected
        .has_variations()
        .then(|| face.table(b"fvar"))
        .flatten();
    platform_file::axes(expected, table, path, control)
}

#[cfg(all(
    test,
    feature = "platform-query",
    not(target_family = "wasm"),
    target_vendor = "apple"
))]
mod tests {
    use super::*;

    #[test]
    fn whole_snapshot_replaces_repackaged_file_without_counting_another_key() {
        let catalog = Catalog::builder()
            .build(&crate::control::NoopCheckpoint)
            .unwrap();
        let mut sources = Sources::default();
        let mut stats = RegistryStats::default();
        let path = PathBuf::from("font.ttc");
        sources.commit(
            Admission {
                new_file: Some((path.clone(), FileSnapshot::repackaged(&path))),
                ..Admission::default()
            },
            &catalog,
            &mut stats,
            1,
        );
        let data = FontData::new(vec![1, 2, 3], [42; 32]);
        sources.commit(
            Admission {
                new_file: Some((path.clone(), FileSnapshot::whole(data.clone(), None))),
                ..Admission::default()
            },
            &catalog,
            &mut stats,
            2,
        );
        assert_eq!(stats.snapshot_files, 1);
        assert!(matches!(
            sources.files.get(&path),
            Some(FileSnapshot::Whole { data: stored, .. }) if stored.content_digest() == data.content_digest()
        ));
    }

    fn test_coretext_origin() -> NativeFace {
        use crate::face::{FontStretch, FontStyle, FontWeight};
        for family in [
            "Helvetica",
            "Helvetica Neue",
            "Arial",
            "Geneva",
            "Times",
            "Menlo",
            "Monaco",
        ] {
            if let Some(face) = coretext::named(
                family,
                FontWeight::NORMAL,
                FontStretch::Normal,
                FontStyle::Normal,
            ) {
                return face;
            }
        }
        panic!("macOS test host must expose at least one standard Core Text family")
    }

    #[test]
    fn plan_evict_repackaged_shared_path_preserves_file_slot_until_last_face_evicts() {
        use crate::control::NoopCheckpoint;
        use crate::test_font::font;

        let catalog = Catalog::builder().build(&NoopCheckpoint).unwrap();
        let bytes_a = font("RepackA", 400, &[('A', 1)]);
        let bytes_b = font("RepackB", 700, &[('B', 1)]);
        let len_a = bytes_a.len();
        let len_b = bytes_b.len();
        let data_a = FontData::new(
            bytes_a,
            digest(
                &font("RepackA", 400, &[('A', 1)]),
                &NoopCheckpoint,
                Stage::Load,
            )
            .unwrap(),
        );
        let data_b = FontData::new(
            bytes_b,
            digest(
                &font("RepackB", 700, &[('B', 1)]),
                &NoopCheckpoint,
                Stage::Load,
            )
            .unwrap(),
        );
        let parsed_a = crate::sfnt::ParsedFace::parse(data_a.as_bytes(), 0).unwrap();
        let parsed_b = crate::sfnt::ParsedFace::parse(data_b.as_bytes(), 0).unwrap();
        let meta_a = Arc::new(
            FaceMetadata::parse(&parsed_a, 0, usize::MAX, &NoopCheckpoint, Stage::Load)
                .unwrap()
                .unwrap(),
        );
        let meta_b = Arc::new(
            FaceMetadata::parse(&parsed_b, 0, usize::MAX, &NoopCheckpoint, Stage::Load)
                .unwrap()
                .unwrap(),
        );
        let path = PathBuf::from("/System/Library/Fonts/SharedRepack.ttc");
        let mut origin_a = test_coretext_origin();
        origin_a.path = Some(path.clone());
        origin_a.post_script_name = "RepackA-Regular".to_owned();
        origin_a.variations = vec![crate::face::Variation::new(*b"wght", 400.0)];
        let mut origin_b = test_coretext_origin();
        origin_b.path = Some(path.clone());
        origin_b.post_script_name = "RepackB-Bold".to_owned();
        origin_b.variations = vec![crate::face::Variation::new(*b"wght", 700.0)];
        let face_a = ResolvedFace::new(
            data_a.clone(),
            0,
            Arc::clone(&meta_a),
            FaceProvenance::Platform {
                service: "Core Text",
                path: Some(path.clone()),
            },
        );
        let face_b = ResolvedFace::new(
            data_b.clone(),
            0,
            Arc::clone(&meta_b),
            FaceProvenance::Platform {
                service: "Core Text",
                path: Some(path.clone()),
            },
        );
        let mut sources = Sources::default();
        let mut stats = RegistryStats::default();
        sources.commit(
            Admission {
                new_file: Some((
                    path.clone(),
                    FileSnapshot::Repackaged {
                        stamp: FileStampProbe::Other,
                    },
                )),
                new_blob: Some(data_a.clone()),
                physical: Some(PhysicalFace {
                    data: data_a,
                    index: 0,
                    metadata: meta_a,
                    cmap_bytes: 0,
                    owned_charged_bytes: 0,
                    last_used: 0,
                }),
                native: Some((
                    (Some(path.clone()), origin_a),
                    NativeEntry {
                        face: face_a,
                        owned_repackaged: Some((0, len_a)),
                        last_used: 0,
                    },
                )),
                charged_bytes: len_a,
                metadata_bytes: 0,
                ..Admission::default()
            },
            &catalog,
            &mut stats,
            1,
        );
        sources.commit(
            Admission {
                new_blob: Some(data_b.clone()),
                physical: Some(PhysicalFace {
                    data: data_b,
                    index: 0,
                    metadata: meta_b,
                    cmap_bytes: 0,
                    owned_charged_bytes: 0,
                    last_used: 0,
                }),
                native: Some((
                    (Some(path.clone()), origin_b),
                    NativeEntry {
                        face: face_b,
                        owned_repackaged: Some((0, len_b)),
                        last_used: 0,
                    },
                )),
                charged_bytes: len_b,
                metadata_bytes: 0,
                ..Admission::default()
            },
            &catalog,
            &mut stats,
            2,
        );
        assert_eq!(stats.snapshot_files, 1);
        assert_eq!(sources.native_faces.len(), 2);

        // Evicting only A (target = len_b) leaves B referencing `path`, so freed_files MUST be 0.
        let plan_one = sources.plan_evict_lru_to(len_b, &stats, &catalog);
        assert_eq!(plan_one.freed_bytes, len_a);
        assert_eq!(plan_one.freed_files, 0);
        assert!(!plan_one.evicted_paths.contains(&path));

        // Evicting both A and B (target = 0) releases the shared Repackaged file slot.
        let plan_both = sources.plan_evict_lru_to(0, &stats, &catalog);
        assert_eq!(plan_both.freed_bytes, len_a + len_b);
        assert_eq!(plan_both.freed_files, 1);
        assert!(plan_both.evicted_paths.contains(&path));
    }

    #[test]
    fn evicting_repackaged_owner_evicts_sibling_instances_and_frees_blob() {
        use crate::control::NoopCheckpoint;
        use crate::face::Variation;
        use crate::test_font::font;

        let bytes = font("RepackagedVar", 400, &[('A', 1)]);
        let content_digest = digest(&bytes, &NoopCheckpoint, Stage::Load).unwrap();
        let byte_len = bytes.len();
        let data = FontData::new(bytes, content_digest);
        let parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), 0).unwrap();
        let metadata = Arc::new(
            FaceMetadata::parse(&parsed, 0, usize::MAX, &NoopCheckpoint, Stage::Load)
                .unwrap()
                .unwrap(),
        );
        let cmap_bytes = cmap_table(&parsed).len();
        let meta_bytes = size_of::<FaceMetadata>() + metadata.heap_bytes();

        let mut owner_origin = test_coretext_origin();
        let path = PathBuf::from("/System/Library/Fonts/FakeRepackaged.ttc");
        owner_origin.path = Some(path.clone());
        owner_origin.variations = vec![Variation::new(*b"wght", 400.0)];
        let mut sibling_origin = owner_origin.clone();
        sibling_origin.variations = vec![Variation::new(*b"wght", 700.0)];

        let face = ResolvedFace::new(
            data.clone(),
            0,
            metadata,
            FaceProvenance::Platform {
                service: "Core Text",
                path: Some(path.clone()),
            },
        );

        let catalog = Catalog::builder().build(&NoopCheckpoint).unwrap();
        let mut sources = Sources::default();
        let mut stats = RegistryStats::default();
        sources.blobs.insert(content_digest, data);
        sources.files.insert(
            path.clone(),
            FileSnapshot::Repackaged {
                stamp: FileStampProbe::Other,
            },
        );
        sources.native_faces.insert(
            (Some(path.clone()), owner_origin),
            NativeEntry {
                face: face.clone(),
                owned_repackaged: Some((cmap_bytes, byte_len)),
                last_used: 1,
            },
        );
        sources.native_faces.insert(
            (Some(path.clone()), sibling_origin),
            NativeEntry {
                face: face.clone(),
                owned_repackaged: None,
                last_used: 2,
            },
        );
        sources.snapshot_charged_bytes = byte_len;
        stats.snapshot_files = 1;
        stats.admitted_faces = 1;
        stats.resident_font_bytes = byte_len;
        stats.unique_resident_font_bytes = byte_len;
        stats.snapshot_cmap_bytes = cmap_bytes;
        stats.snapshot_metadata_bytes = meta_bytes;

        let evicted = sources.evict_lru_to(0, &mut stats, &catalog);
        assert!(evicted.faces.contains(&face.face_key()));
        assert!(evicted.paths.contains(&path));
        assert!(sources.native_faces.is_empty());
        assert!(sources.blobs.is_empty());
        assert!(sources.files.is_empty());
        assert_eq!(stats.snapshot_files, 0);
        assert_eq!(stats.admitted_faces, 0);
        assert_eq!(stats.resident_font_bytes, 0);
        assert_eq!(stats.unique_resident_font_bytes, 0);
        assert_eq!(stats.snapshot_cmap_bytes, 0);
        assert_eq!(stats.snapshot_metadata_bytes, 0);

        // P2-12: Same-digest repackaged native entry + whole file snapshot independently charge
        // `snapshot_charged_bytes`; both `evict_lru_to` and `invalidate_paths` must release both
        // charges back to 0 without leaving ghost resident bytes.
        for use_invalidate in [false, true] {
            let bytes = font("SameDigestBoth", 400, &[('A', 1)]);
            let digest_val = digest(&bytes, &NoopCheckpoint, Stage::Load).unwrap();
            let byte_len = bytes.len();
            let data = FontData::new(bytes, digest_val);
            let parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), 0).unwrap();
            let metadata = Arc::new(
                FaceMetadata::parse(&parsed, 0, usize::MAX, &NoopCheckpoint, Stage::Load)
                    .unwrap()
                    .unwrap(),
            );
            let cmap_bytes = cmap_table(&parsed).len();
            let mut origin = test_coretext_origin();
            let path = PathBuf::from("/System/Library/Fonts/SameDigestRepackaged.ttf");
            origin.path = Some(path.clone());
            let face = ResolvedFace::new(
                data.clone(),
                0,
                Arc::clone(&metadata),
                FaceProvenance::Platform {
                    service: "Core Text",
                    path: Some(path.clone()),
                },
            );
            let mut sources = Sources::default();
            let mut stats = RegistryStats::default();
            // Step 1: Admit repackaged native snapshot (charged_bytes = byte_len).
            sources.commit(
                Admission {
                    new_file: Some((
                        path.clone(),
                        FileSnapshot::Repackaged {
                            stamp: FileStampProbe::Other,
                        },
                    )),
                    new_blob: Some(data.clone()),
                    physical: Some(PhysicalFace {
                        data: data.clone(),
                        index: 0,
                        metadata: Arc::clone(&metadata),
                        cmap_bytes,
                        owned_charged_bytes: 0,
                        last_used: 0,
                    }),
                    native: Some((
                        (Some(path.clone()), origin),
                        NativeEntry {
                            face: face.clone(),
                            owned_repackaged: Some((cmap_bytes, byte_len)),
                            last_used: 0,
                        },
                    )),
                    charged_bytes: byte_len,
                    metadata_bytes: size_of::<FaceMetadata>() + metadata.heap_bytes(),
                    ..Admission::default()
                },
                &catalog,
                &mut stats,
                1,
            );
            // Step 2: Admit whole file snapshot with IDENTICAL content digest (charged_bytes = byte_len).
            sources.commit(
                Admission {
                    new_file: Some((path.clone(), FileSnapshot::whole(data.clone(), None))),
                    physical: Some(PhysicalFace {
                        data: data.clone(),
                        index: 0,
                        metadata,
                        cmap_bytes,
                        owned_charged_bytes: 0,
                        last_used: 0,
                    }),
                    physical_path: Some((path.clone(), 0)),
                    charged_bytes: byte_len,
                    metadata_bytes: 0,
                    ..Admission::default()
                },
                &catalog,
                &mut stats,
                2,
            );
            assert_eq!(sources.snapshot_charged_bytes, byte_len * 2);
            assert_eq!(stats.resident_font_bytes, byte_len * 2);
            assert_eq!(stats.unique_resident_font_bytes, byte_len);

            if use_invalidate {
                let mut paths = HashSet::new();
                paths.insert(path.clone());
                assert!(
                    sources
                        .invalidate_paths(&paths, &mut stats, &catalog, None)
                        .unwrap()
                );
            } else {
                let _ = sources.evict_lru_to(0, &mut stats, &catalog);
            }
            assert!(sources.files.is_empty());
            assert!(sources.native_faces.is_empty());
            assert!(sources.blobs.is_empty());
            assert_eq!(sources.snapshot_charged_bytes, 0);
            assert_eq!(stats.resident_font_bytes, 0);
            assert_eq!(stats.unique_resident_font_bytes, 0);
        }
    }
}

#[cfg(all(test, feature = "system-scan", not(target_family = "wasm")))]
mod v051_scanned_tests {
    use super::*;
    use crate::{
        ColorTableFlags, FontLimits, FontQuery, FontRegistry, FontSource, MaterializeOptions,
        NoopCheckpoint, SystemScanner,
        test_font::{TempDir, font, sfnt, tables},
    };

    fn color_font(family: &str, glyph_char: char, pad: usize) -> Vec<u8> {
        let mut raw = tables(family, 400, &[(glyph_char, 1)]);
        raw.push((*b"sbix", vec![0u8; pad]));
        sfnt(&raw)
    }

    #[test]
    fn prepare_scanned_pruned_evict_lru_preserves_color_tables_and_explicit_file_limit() {
        let dir = TempDir::new();
        let bytes_a = color_font("PrunedColorA", 'A', 16_384);
        let bytes_b = color_font("PrunedColorB", 'B', 16_384);
        std::fs::write(dir.path().join("a.ttf"), &bytes_a).unwrap();
        std::fs::write(dir.path().join("b.ttf"), &bytes_b).unwrap();

        // Measure one pruned snapshot so `max_bytes` fits 1 pruned face (forcing LRU eviction on
        // the second face) while remaining far below the unpruned ~17 KiB font size.
        let sample_pruned = crate::materialize::assemble_from_bytes(
            &bytes_a,
            0,
            Path::new("a.ttf"),
            &crate::TableSnapshotFilter::ExternalOutlines,
            crate::BitmapStrikeFilter::All,
            FontByteBudget::new(ResourceKind::ResidentBytes, 0, usize::MAX),
            &NoopCheckpoint,
        )
        .unwrap();
        assert!(sample_pruned.len() < 4096);

        let limits = FontLimits {
            max_bytes: sample_pruned.len() + 256,
            ..FontLimits::default()
        };
        let catalog = Catalog::builder()
            .with_limits(limits)
            .with_system_scanner(SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let registry = FontRegistry::new(catalog)
            .with_default_materialize_options(MaterializeOptions::external_outlines_cached())
            .with_resident_eviction_policy(ResidentEvictionPolicy::EvictLru);

        let first = registry
            .resolve(&FontQuery::new(["PrunedColorA"]), &NoopCheckpoint)
            .unwrap()
            .expect("first pruned color face resolves");
        assert!(
            first
                .face
                .metadata()
                .color_tables
                .contains(ColorTableFlags::SBIX)
        );
        assert!(
            crate::sfnt::RawFace::parse(first.face.bytes(), 0)
                .unwrap()
                .table(b"sbix")
                .is_none()
        );

        let second = registry
            .resolve(&FontQuery::new(["PrunedColorB"]), &NoopCheckpoint)
            .unwrap()
            .expect("second pruned color face evicts first in a single pass");
        assert!(
            second
                .face
                .metadata()
                .color_tables
                .contains(ColorTableFlags::SBIX)
        );
        assert!(registry.resident_font_bytes() <= sample_pruned.len() + 256);

        // Explicit catalog file already accounted in `input_files == max_files`: admitting a
        // scanned face backed by `known_data` from that explicit file must NOT trip
        // `ResourceKind::SystemSnapshotFiles`.
        let dir_explicit = TempDir::new();
        let explicit_path = dir_explicit.path().join("explicit.ttf");
        std::fs::write(&explicit_path, font("ExplicitOne", 400, &[('X', 1)])).unwrap();
        let tight_files = FontLimits {
            max_files: 1,
            ..FontLimits::default()
        };
        let explicit_catalog = Catalog::builder()
            .with_limits(tight_files.clone())
            .with_source(FontSource::File(explicit_path.clone()))
            .with_system_scanner(crate::SystemScanner::from_roots(
                std::iter::empty::<PathBuf>(),
            ))
            .build(&NoopCheckpoint)
            .unwrap();
        assert_eq!(explicit_catalog.stats().input_files, 1);
        let canon = explicit_catalog
            .0
            .files
            .keys()
            .next()
            .expect("explicit file registered")
            .clone();
        let initial = &explicit_catalog.initial_faces()[0];
        let scanned_record = ScannedFace {
            stamp: None,
            probe: None,
            provenance: FaceProvenance::SystemScan(canon.clone()),
            face_index: 0,
            digest: ScannedDigest::Full(initial.content_digest()),
            metadata: Arc::new(initial.metadata().clone()),
            extra_post_script_names: Arc::from(Vec::<String>::new()),
            cmap: Arc::from(
                initial
                    .parser_face()
                    .and_then(|f| f.table(b"cmap"))
                    .unwrap_or_default(),
            ),
            glyph_count: initial
                .parser_face()
                .map_or(0, |parsed| parsed.number_of_glyphs()),
            #[cfg(feature = "cluster-fallback")]
            os2: None,
        };
        for policy in [
            ResidentEvictionPolicy::Reject,
            ResidentEvictionPolicy::EvictLru,
        ] {
            let mut state = State {
                limits: tight_files.clone(),
                resident_eviction: policy,
                stats: RegistryStats {
                    input_files: explicit_catalog.stats().input_files,
                    input_bytes: explicit_catalog.stats().input_bytes,
                    admitted_faces: explicit_catalog.stats().initial_faces,
                    resident_font_bytes: explicit_catalog.stats().initial_resident_bytes,
                    unique_resident_font_bytes: explicit_catalog.stats().initial_resident_bytes,
                    ..RegistryStats::default()
                },
                ..State::default()
            };
            let prepared = state
                .prepare_scanned_pruned(
                    &explicit_catalog,
                    &scanned_record,
                    &CandidateRequest::new(None, false),
                    false,
                    &MaterializeOptions::external_outlines_cached(),
                    &NoopCheckpoint,
                )
                .expect("explicit known_data must not falsely trip SystemSnapshotFiles")
                .expect("candidate prepared");
            assert!(
                prepared
                    .admission
                    .as_ref()
                    .and_then(|a| a.new_file.as_ref())
                    .is_none()
            );
        }
    }
}

#[cfg(all(
    test,
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        all(target_os = "linux", not(target_env = "ohos")),
        target_os = "freebsd",
        target_os = "android"
    )
))]
mod v051_platform_tests {
    use super::*;
    use crate::{
        ColorTableFlags, FamilyNameKind, FontClassification, FontStretch, FontStyle, FontWeight,
        LocalizedFamilyName, NoopCheckpoint, TableSnapshotFilter, test_font::font,
    };

    #[test]
    fn pruned_validation_helpers_round_trip_ttc_and_custom_filters() {
        assert!(filter_retains_metadata(&TableSnapshotFilter::All));
        assert!(filter_retains_metadata(
            &TableSnapshotFilter::ExternalOutlines
        ));
        assert!(filter_retains_metadata(&TableSnapshotFilter::SkipOutlines));
        assert!(filter_retains_metadata(
            &TableSnapshotFilter::MetricsAndShaping
        ));
        assert!(filter_retains_shaping(
            &TableSnapshotFilter::ExternalOutlines
        ));

        let minimal_custom = TableSnapshotFilter::Custom {
            include: Some(Vec::new()),
            exclude: Vec::new(),
        };
        assert!(!filter_retains_metadata(&minimal_custom));
        assert!(!filter_retains_shaping(&minimal_custom));

        let no_fvar = TableSnapshotFilter::Custom {
            include: None,
            exclude: vec![*b"fvar"],
        };
        assert!(!filter_retains_metadata(&no_fvar));
        assert!(filter_retains_shaping(&no_fvar));

        let sample = font("CustomHelperFam", 400, &[('A', 1)]);
        let parsed = crate::sfnt::ParsedFace::parse(&sample, 0).unwrap();
        let meta = FaceMetadata {
            families: vec![LocalizedFamilyName {
                name: "CustomHelperFam".to_owned(),
                language: Some("en-US".to_owned()),
                kind: FamilyNameKind::Typographic,
            }],
            post_script_name: Some("CustomHelperFam-Regular".to_owned()),
            weight: FontWeight::NORMAL,
            stretch: FontStretch::Normal,
            style: FontStyle::Normal,
            monospaced: false,
            classification: FontClassification::Sans,
            color_tables: ColorTableFlags::SBIX,
            variation_axes: Vec::new(),
        };
        let synth_name = encode_minimal_name_table(&meta);
        assert!(crate::names::has_family_name(
            &synth_name,
            "CustomHelperFam"
        ));
        assert!(crate::names::has_post_script_name(
            &synth_name,
            "CustomHelperFam-Regular"
        ));

        let tables = [
            (*b"head", parsed.table(b"head").unwrap()),
            (*b"hhea", parsed.table(b"hhea").unwrap()),
            (*b"maxp", parsed.table(b"maxp").unwrap()),
            (*b"name", synth_name.as_slice()),
        ];
        for index in [0u32, 2u32] {
            let wrapped =
                assemble_temp_sfnt(&tables, index, Path::new("synthetic.ttc"), &NoopCheckpoint)
                    .unwrap();
            let raw = crate::sfnt::RawFace::parse(&wrapped, index).unwrap();
            let name_tbl = raw.table(b"name").expect("name table preserved");
            assert!(crate::names::has_family_name(name_tbl, "CustomHelperFam"));
            assert!(crate::names::has_post_script_name(
                name_tbl,
                "CustomHelperFam-Regular"
            ));
            let reparsed = crate::sfnt::ParsedFace::parse(&wrapped, index).unwrap();
            assert!(reparsed.table(b"name").is_some());
        }
    }
}
