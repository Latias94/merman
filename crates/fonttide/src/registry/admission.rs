//! Validates a discovered source and prepares immutable bytes before publishing it.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{CandidateRequest, Pending, RegistryStats, State};
#[cfg(all(
    feature = "platform-query",
    not(target_family = "wasm"),
    any(
        windows,
        target_vendor = "apple",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    )
))]
use crate::platform::FontCandidate;
#[cfg(all(
    any(feature = "system-scan", feature = "platform-query"),
    not(target_family = "wasm")
))]
use crate::source::FileStamp;
use crate::{
    budget::{FontByteBudget, FontLimits, ResourceKind, check_limit, checked_cmap_bytes},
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
        target_os = "linux",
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
    blobs: HashMap<ContentDigest, FontData>,
    aliases: HashMap<PathBuf, PathBuf>,
    files: HashMap<PathBuf, FileSnapshot>,
    path_faces: HashMap<(PathBuf, u32), PhysicalFace>,
    snapshot_charged_bytes: usize,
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
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    Repackaged { stamp: Option<FileStamp> },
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
            stamp: FileStamp::of(path),
        }
    }

    #[cfg(feature = "platform-query")]
    fn stamp(&self) -> Option<FileStamp> {
        match self {
            Self::Whole { stamp, .. } => *stamp,
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Self::Repackaged { stamp } => *stamp,
        }
    }

    fn as_whole(&self) -> Option<&FontData> {
        match self {
            Self::Whole { data, .. } => Some(data),
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Self::Repackaged { .. } => None,
        }
    }

    fn last_used(&self) -> Option<u64> {
        match self {
            Self::Whole { last_used, .. } => Some(*last_used),
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Self::Repackaged { .. } => None,
        }
    }

    fn touch(&mut self, tick: u64) {
        match self {
            Self::Whole { last_used, .. } => *last_used = tick,
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Self::Repackaged { .. } => {}
        }
    }
}

pub(super) struct EvictedSources {
    pub(super) paths: HashSet<PathBuf>,
    pub(super) faces: HashSet<FaceKey>,
}

#[derive(Clone)]
struct PhysicalFace {
    data: FontData,
    index: u32,
    metadata: Arc<FaceMetadata>,
    cmap_bytes: usize,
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
    cmap_bytes: usize,
    metadata_bytes: usize,
}

impl Sources {
    pub(super) fn commit(&mut self, admission: Admission, stats: &mut RegistryStats, tick: u64) {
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
            stats.unique_resident_font_bytes += data.as_bytes().len();
            self.blobs.insert(data.content_digest(), data);
        }
        if let Some(face) = admission.physical {
            if let Some(key) = admission.physical_path {
                if let Some(snapshot) = self.files.get_mut(&key.0) {
                    snapshot.touch(tick);
                }
                self.path_faces.insert(key, face);
            }
            stats.admitted_faces += 1;
            stats.snapshot_cmap_bytes = admission.cmap_bytes;
            stats.snapshot_metadata_bytes += admission.metadata_bytes;
        }
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        if let Some((key, mut entry)) = admission.native {
            entry.last_used = tick;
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

    pub(super) fn clear(&mut self, stats: &mut RegistryStats, catalog: &Catalog) {
        *self = Self::default();
        let catalog_stats = catalog.stats();
        stats.snapshot_files = 0;
        stats.admitted_faces = catalog_stats.initial_faces;
        stats.resident_font_bytes = catalog_stats.initial_resident_bytes;
        stats.unique_resident_font_bytes = catalog_stats.initial_resident_bytes;
        stats.snapshot_cmap_bytes = 0;
        stats.snapshot_metadata_bytes = 0;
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
        };
        let floor = catalog.stats().initial_resident_bytes;
        if stats.resident_font_bytes <= target_resident_bytes || stats.resident_font_bytes <= floor
        {
            return evicted;
        }

        enum EvictUnit {
            File(PathBuf),
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            Native((Option<PathBuf>, NativeFace)),
        }

        let mut units: Vec<(u64, String, EvictUnit)> = Vec::new();
        for (path, snapshot) in &self.files {
            if let Some(last_used) = snapshot.last_used() {
                units.push((
                    last_used,
                    format!("f:{}", path.display()),
                    EvictUnit::File(path.clone()),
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
        units.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, _, unit) in units {
            if stats.resident_font_bytes <= target_resident_bytes {
                break;
            }
            match unit {
                EvictUnit::File(path) => {
                    let Some(snapshot) = self.files.remove(&path) else {
                        continue;
                    };
                    stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                    let mut removed_whole_digest = None;
                    if let Some(data) = snapshot.as_whole() {
                        self.snapshot_charged_bytes = self
                            .snapshot_charged_bytes
                            .saturating_sub(data.as_bytes().len());
                        removed_whole_digest = Some(data.content_digest());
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
                                source_path.as_deref() == Some(path.as_path())
                                    || origin.path.as_deref() == Some(path.as_path())
                            })
                            .cloned()
                            .collect();
                        for native_key in native_keys {
                            if let Some(entry) = self.native_faces.remove(&native_key) {
                                evicted.faces.insert(entry.face.face_key());
                                if let Some((cmap_bytes, charged_bytes)) = entry.owned_repackaged {
                                    stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                                    stats.snapshot_cmap_bytes =
                                        stats.snapshot_cmap_bytes.saturating_sub(cmap_bytes);
                                    stats.snapshot_metadata_bytes =
                                        stats.snapshot_metadata_bytes.saturating_sub(
                                            size_of::<FaceMetadata>()
                                                .saturating_add(entry.face.metadata().heap_bytes()),
                                        );
                                    if removed_whole_digest != Some(entry.face.content_digest()) {
                                        self.snapshot_charged_bytes = self
                                            .snapshot_charged_bytes
                                            .saturating_sub(charged_bytes);
                                    }
                                }
                            }
                        }
                        self.registered.retain(|face_key, origin| {
                            !evicted.faces.contains(face_key)
                                && origin.as_ref().and_then(|native| native.path.as_deref())
                                    != Some(path.as_path())
                        });
                    }
                    #[cfg(not(all(
                        feature = "platform-query",
                        not(target_family = "wasm"),
                        target_vendor = "apple"
                    )))]
                    let _ = removed_whole_digest;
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
                    if let Some((cmap_bytes, charged_bytes)) = entry.owned_repackaged {
                        stats.admitted_faces = stats.admitted_faces.saturating_sub(1);
                        stats.snapshot_cmap_bytes =
                            stats.snapshot_cmap_bytes.saturating_sub(cmap_bytes);
                        stats.snapshot_metadata_bytes =
                            stats.snapshot_metadata_bytes.saturating_sub(
                                size_of::<FaceMetadata>()
                                    .saturating_add(entry.face.metadata().heap_bytes()),
                            );
                        self.snapshot_charged_bytes =
                            self.snapshot_charged_bytes.saturating_sub(charged_bytes);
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
                        }
                    } else {
                        stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                    }
                    self.registered.remove(&face_key);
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
        self.blobs
            .retain(|digest, _| referenced_digests.contains(digest));
        let catalog_unique_bytes: usize = catalog
            .0
            .blobs
            .values()
            .map(|data| data.as_bytes().len())
            .sum();
        let snapshot_unique_bytes: usize =
            self.blobs.values().map(|data| data.as_bytes().len()).sum();
        stats.unique_resident_font_bytes =
            catalog_unique_bytes.saturating_add(snapshot_unique_bytes);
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
                let resolved = std::fs::canonicalize(alias).ok();
                (resolved.as_deref() != Some(target.as_path())).then(|| alias.clone())
            })
            .collect();
        for alias in stale_aliases {
            self.aliases.remove(&alias);
            changed = true;
        }

        let mut stale = HashSet::new();
        for (path, snapshot) in &self.files {
            let current = FileStamp::of(path);
            // Treat missing current metadata, unknown prior stamp, or changed stamp as stale.
            if current.is_none() || snapshot.stamp().is_none() || snapshot.stamp() != current {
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
                && FileStamp::of(path).is_none()
            {
                stale.insert(path.to_path_buf());
            }
        }
        if stale.is_empty() {
            return changed;
        }
        self.expand_aliases(&mut stale);
        changed | self.invalidate_paths(&stale, stats, catalog)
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

    pub(super) fn invalidate_paths(
        &mut self,
        paths: &HashSet<PathBuf>,
        stats: &mut RegistryStats,
        catalog: &Catalog,
    ) -> bool {
        let matches = |candidate: &Path| {
            paths.contains(candidate)
                || crate::catalog::canonicalize_or_parent(candidate)
                    .is_some_and(|canon| paths.contains(&canon))
        };
        let mut changed = false;

        let alias_before = self.aliases.len();
        self.aliases
            .retain(|alias, target| !matches(alias) && !matches(target));
        changed |= self.aliases.len() != alias_before;

        let mut removed_file_bytes = 0usize;
        let mut removed_whole_digests = HashSet::new();
        let file_keys: Vec<PathBuf> = self
            .files
            .keys()
            .filter(|file_path| matches(file_path))
            .cloned()
            .collect();
        for file_path in file_keys {
            if let Some(snapshot) = self.files.remove(&file_path) {
                changed = true;
                stats.snapshot_files = stats.snapshot_files.saturating_sub(1);
                if let Some(data) = snapshot.as_whole() {
                    removed_file_bytes = removed_file_bytes.saturating_add(data.as_bytes().len());
                    removed_whole_digests.insert(data.content_digest());
                }
            }
        }

        let mut removed_path_face_keys = HashSet::new();
        let path_face_keys: Vec<(PathBuf, u32)> = self
            .path_faces
            .keys()
            .filter(|(file_path, _)| matches(file_path))
            .cloned()
            .collect();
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
                    source_path.as_deref().is_some_and(matches)
                        || origin.path.as_deref().is_some_and(matches)
                })
                .cloned()
                .collect();
            let mut removed_native_entries = Vec::new();
            for key in native_keys {
                if let Some(entry) = self.native_faces.remove(&key) {
                    changed = true;
                    removed_native_entries.push(entry);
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
                    if !removed_whole_digests.contains(&entry.face.content_digest()) {
                        removed_file_bytes = removed_file_bytes.saturating_add(charged_bytes);
                    }
                }
            }
            let registered_before = self.registered.len();
            self.registered.retain(|_, origin| {
                !origin
                    .as_ref()
                    .and_then(|native| native.path.as_deref())
                    .is_some_and(matches)
            });
            changed |= self.registered.len() != registered_before;
        }
        #[cfg(not(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        )))]
        let _ = (&removed_path_face_keys, &removed_whole_digests);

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
        let mut removed_unique_bytes = 0usize;
        self.blobs.retain(|digest, data| {
            if referenced_digests.contains(digest) {
                true
            } else {
                removed_unique_bytes = removed_unique_bytes.saturating_add(data.as_bytes().len());
                false
            }
        });

        self.snapshot_charged_bytes = self
            .snapshot_charged_bytes
            .saturating_sub(removed_file_bytes);
        let floor = catalog.stats().initial_resident_bytes;
        stats.resident_font_bytes = floor.saturating_add(self.snapshot_charged_bytes);
        stats.unique_resident_font_bytes = stats
            .unique_resident_font_bytes
            .saturating_sub(removed_unique_bytes)
            .max(floor);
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
        }
        changed
    }

    pub(super) fn reconcile_catalog(
        &mut self,
        catalog: &Catalog,
        limits: &FontLimits,
        stats: &mut RegistryStats,
    ) -> Result<(), Error> {
        self.blobs
            .retain(|digest, _| !catalog.0.blobs.contains_key(digest));
        let catalog_unique_bytes: usize = catalog
            .0
            .blobs
            .values()
            .map(|data| data.as_bytes().len())
            .sum();
        let snapshot_unique_bytes: usize =
            self.blobs.values().map(|data| data.as_bytes().len()).sum();
        stats.unique_resident_font_bytes =
            catalog_unique_bytes.saturating_add(snapshot_unique_bytes);
        stats.resident_font_bytes = catalog
            .stats()
            .initial_resident_bytes
            .saturating_add(self.snapshot_charged_bytes);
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
            target_os = "linux",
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
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        ))]
        FileSnapshot::Repackaged { .. } => None,
    })
}

impl State {
    fn check_file_limit(&self, new: bool) -> Result<(), Error> {
        let actual = self
            .stats
            .input_files
            .saturating_add(self.stats.snapshot_files)
            .saturating_add(usize::from(new));
        check_limit(
            ResourceKind::SystemSnapshotFiles,
            actual,
            self.limits.max_files,
        )
    }

    fn check_face_limit(&self) -> Result<(), Error> {
        check_limit(
            ResourceKind::FontFaces,
            self.stats.admitted_faces.saturating_add(1),
            self.limits.max_faces,
        )
    }

    fn resident_budget(&self) -> FontByteBudget {
        FontByteBudget::new(
            ResourceKind::ResidentBytes,
            self.stats.resident_font_bytes,
            self.limits.max_bytes,
        )
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    fn read_metadata(
        &self,
        catalog: &Catalog,
        path: &Path,
        face: &ttf_parser::Face<'_>,
        control: &dyn Checkpoint,
    ) -> Result<Arc<FaceMetadata>, Error> {
        let used = self.stats.snapshot_metadata_bytes;
        let limit = self.limits.max_metadata_bytes;
        if catalog.0.primary_names {
            FaceMetadata::parse_primary(
                face.raw_face(),
                Some(face),
                used,
                limit,
                control,
                Stage::Load,
            )
        } else {
            FaceMetadata::parse(face, used, limit, control, Stage::Load)
        }?
        .map(Arc::new)
        .ok_or_else(|| source_changed(path, "selected face has no usable family name"))
    }

    fn set_new_face(
        &self,
        _catalog: &Catalog,
        parsed: &ttf_parser::Face<'_>,
        mut face: PhysicalFace,
        admission: &mut Admission,
        control: &dyn Checkpoint,
    ) -> Result<(), Error> {
        let limits = &self.limits;
        check_limit(
            ResourceKind::CollectionFaces,
            face_count(face.data.as_bytes()) as usize,
            limits.max_faces,
        )?;
        self.check_face_limit()?;
        admission.cmap_bytes = checked_cmap_bytes(
            cmap_table(parsed),
            control,
            Stage::Load,
            self.stats.snapshot_cmap_bytes,
            limits,
        )?;
        face.cmap_bytes = admission
            .cmap_bytes
            .saturating_sub(self.stats.snapshot_cmap_bytes);
        admission.metadata_bytes =
            size_of::<FaceMetadata>().saturating_add(face.metadata.heap_bytes());
        check_limit(
            ResourceKind::MetadataBytes,
            self.stats
                .snapshot_metadata_bytes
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
            self.check_file_limit(!self.sources.files.contains_key(path))?;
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
            crate::source::read_bounded_file(
                path,
                &mut file,
                length,
                self.resident_budget(),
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
            admission.new_blob = blob;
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
        self.set_new_face(catalog, &parsed, physical, &mut admission, control)?;
        admission.physical_path = Some(key);
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            target_os = "linux",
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
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        control.check(Stage::Load)?;
        match candidate {
            FontCandidate::Loaded(face) => {
                if request.supports(&face) {
                    Ok(
                        Pending::matched(face, MatchSource::Explicit, family_fallback_used)
                            .eligible(request),
                    )
                } else {
                    Ok(None)
                }
            }
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_os = "linux",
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
                control,
            ),
            #[cfg(target_vendor = "apple")]
            FontCandidate::Native(face) => {
                self.prepare_coretext(catalog, face, request, family_fallback_used, control)
            }
        }
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_os = "linux",
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    fn prepare_platform_file(
        &mut self,
        catalog: &Catalog,
        expected: &PlatformFace,
        (path, index): (&Path, u32),
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Pending>, Error> {
        let key = self
            .sources
            .source_key(catalog, path)
            .map_err(|error| io_error(path, error))?;
        let mut admission = Admission::default();
        let mut preflight = None;
        let data = if let Some(data) = self.sources.known_data(catalog, &key) {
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
                return Ok(None);
            };
            preflight = Some(axes);
            self.check_file_limit(true)?;
            let mut bytes = Vec::new();
            opened.rewind()?;
            crate::source::read_bounded_file(
                path,
                &mut opened.file,
                opened.len,
                self.resident_budget(),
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
            admission.new_blob = blob;
            admission.new_file =
                Some((key.clone(), FileSnapshot::whole(data.clone(), stamp_before)));
            data
        };
        let parsed = ttf_parser::Face::parse(data.as_bytes(), index)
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
            platform_file::validate_dwrite_metrics(identity, parsed.raw_face(), path)?;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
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
                    metadata: self.read_metadata(catalog, path, &parsed, control)?,
                    cmap_bytes: 0,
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
        if let Some(physical) = physical {
            self.set_new_face(catalog, &parsed, physical, &mut admission, control)?;
            admission.physical_path = Some(path_key);
        }
        if path != key {
            admission.alias = Some((path.to_owned(), key));
        }
        pending.admission = Some(admission);
        Ok(Some(pending))
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        target_vendor = "apple"
    ))]
    fn prepare_coretext(
        &mut self,
        catalog: &Catalog,
        candidate: NativeFace,
        request: &CandidateRequest<'_>,
        family_fallback_used: bool,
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
            pending.record.origin = Some(candidate.clone());
            Ok(pending)
        };
        let path = candidate.diagnostic_path();
        if let Some(entry) = self.sources.native_faces.get(&cache_key) {
            return Ok(if request.supports(&entry.face) {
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
        let mut physical = None;
        let mut cached = None;
        for ((source, origin), entry) in &self.sources.native_faces {
            control.check(Stage::Load)?;
            if source == key
                && origin.post_script_name == candidate.post_script_name
                && candidate.matches_data(entry.face.bytes(), entry.face.face_index(), control)?
            {
                cached = Some(entry.face.clone());
                break;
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
                    if candidate.matches_data(data.as_bytes(), index, control)? {
                        found = Some(index);
                        break;
                    }
                }
                let index = found.ok_or_else(|| {
                    source_changed(path, "native selection differs from admitted bytes")
                })?;
                (data, index, true)
            } else {
                let new_source = key
                    .as_ref()
                    .is_none_or(|key| !self.sources.files.contains_key(key));
                self.check_file_limit(new_source)?;
                let budget = self.resident_budget();
                let shared = if let Some(key) = key.as_ref().filter(|_| new_source) {
                    super::shared_collection::shared_collection(
                        candidate,
                        key,
                        budget,
                        &limits,
                        &mut self.stats.preflight_bytes,
                        control,
                    )?
                } else {
                    None
                };
                let is_collection = shared.is_some();
                let (bytes, index, stamp) = match shared {
                    Some(shared) => {
                        admission.retained_probe_bytes = shared.bytes.len();
                        (shared.bytes, shared.index, shared.stamp)
                    }
                    None => (candidate.snapshot(budget, control)?, 0, None),
                };
                let hash = digest(&bytes, control, Stage::Load)?;
                admission.charged_bytes = bytes.len();
                let (data, blob) = self.sources.intern(catalog, bytes, hash);
                admission.new_blob = blob;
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
                    let parsed = ttf_parser::Face::parse(data.as_bytes(), index)
                        .map_err(|error| source_changed(path, error))?;
                    let metadata = self.read_metadata(catalog, path, &parsed, control)?;
                    let new = PhysicalFace {
                        data,
                        index,
                        metadata,
                        cmap_bytes: 0,
                    };
                    let face = new.resolve(provenance);
                    physical = Some(new);
                    admission.physical_path = path_key;
                    face
                }
            }
        };
        candidate.validate(&face)?;
        if !request.supports(&face) {
            return Ok(None);
        }
        let Some(mut pending) = matched(&face)?.eligible(request) else {
            return Ok(None);
        };
        if let Some(physical) = physical {
            let parsed = face
                .parser_face()
                .ok_or_else(|| source_changed(path, "selected face is missing in snapshot"))?;
            self.set_new_face(catalog, &parsed, physical, &mut admission, control)?;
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
        target_os = "linux",
        target_os = "freebsd",
        target_os = "android"
    )
))]
fn file_axes(
    expected: &PlatformFace,
    face: &ttf_parser::Face<'_>,
    path: &Path,
    control: &dyn Checkpoint,
) -> Result<Vec<Variation>, Error> {
    let table = expected
        .has_variations()
        .then(|| face.raw_face().table(ttf_parser::Tag::from_bytes(b"fvar")))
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
        let mut sources = Sources::default();
        let mut stats = RegistryStats::default();
        let path = PathBuf::from("font.ttc");
        sources.commit(
            Admission {
                new_file: Some((path.clone(), FileSnapshot::repackaged(&path))),
                ..Admission::default()
            },
            &mut stats,
            1,
        );
        let data = FontData::new(vec![1, 2, 3], [42; 32]);
        sources.commit(
            Admission {
                new_file: Some((path.clone(), FileSnapshot::whole(data.clone(), None))),
                ..Admission::default()
            },
            &mut stats,
            2,
        );
        assert_eq!(stats.snapshot_files, 1);
        assert!(matches!(
            sources.files.get(&path),
            Some(FileSnapshot::Whole { data: stored, .. }) if stored.content_digest() == data.content_digest()
        ));
    }
}
