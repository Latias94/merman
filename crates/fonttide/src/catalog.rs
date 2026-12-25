//! Immutable catalogs of explicit font faces and optional discovery results.

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::collections::{BTreeMap, BTreeSet};
use std::collections::{HashMap, HashSet, hash_map::Entry};
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::ffi::OsString;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::path::Component;
use std::sync::Arc;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::{
    fs,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use unicase::UniCase;

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::budget::LimitExceeded;
use crate::budget::{FontLimits, ResourceKind, check_limit, checked_cmap_bytes};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{
    ContentDigest, FaceKey, FaceMetadata, FaceProvenance, FontData, FontStretch, FontStyle,
    FontWeight, ResolvedFace, digest,
};
#[cfg(feature = "platform-query")]
use crate::platform::PlatformCatalog;
#[cfg(feature = "system-scan")]
use crate::scan::SystemScanner;
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
use crate::scan::{
    ProbedFileSummary, ScanEntryKey, ScanHashes, ScanRootRecord, ScannedFace, ScannedFileEntry,
};
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::source::FileStamp;
use crate::source::FontSource;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::{
    budget::FontByteBudget,
    error::{io_error, source_changed, source_error},
    source::{DirectoryWalk, open_font_file, read_bounded_file, verify_font_file},
};

/// Acquisition and indexing counters captured when a catalog is built.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatalogStats {
    pub input_files: usize,
    pub input_bytes: usize,
    pub explicit_directory_entries: usize,
    pub initial_faces: usize,
    pub initial_resident_bytes: usize,
    pub system_files: usize,
    pub system_scan_bytes: usize,
    pub skipped_oversized_files: usize,
    pub system_directory_entries: usize,
    pub scanned_faces: usize,
    pub system_cmap_bytes: usize,
    pub metadata_bytes: usize,
}

/// An immutable, shareable catalog. Constructing an empty catalog is supported.
#[derive(Clone)]
pub struct Catalog(pub(crate) Arc<CatalogInner>);

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[derive(Clone)]
struct ExplicitFileSlot {
    raw_path: PathBuf,
    canonical_path: PathBuf,
    discovered: bool,
    present: bool,
    owns_canonical_path: bool,
    input_bytes: usize,
    digest: Option<ContentDigest>,
    stamp: Option<FileStamp>,
    faces: Vec<ResolvedFace>,
    retained_blob: Option<FontData>,
    unretained_shadowed: bool,
    skipped_as_duplicate_digest: bool,
    shadowed_descriptors: Vec<DescriptorDigest>,
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[derive(Clone)]
enum ExplicitSourceEntry {
    Memory {
        digest: ContentDigest,
        byte_len: usize,
        faces: Vec<ResolvedFace>,
        retained_blob: Option<FontData>,
        shadowed_descriptors: Vec<DescriptorDigest>,
    },
    File(ExplicitFileSlot),
    Directory {
        raw_root: PathBuf,
        canonical_root: Option<PathBuf>,
        entries: BTreeMap<Vec<OsString>, ExplicitFileSlot>,
        /// Relative subdirectories mapped to the count of non-font/skipped entries directly inside each.
        known_dirs: BTreeMap<Vec<OsString>, usize>,
        /// Relative paths of all non-directory, non-indexed-font entries (non-font files and
        /// symlinks) already accounted for in `entry_count` and their parent's `other_entries`.
        other_entry_names: BTreeSet<Vec<OsString>>,
        entry_count: usize,
    },
}

pub(crate) struct CatalogInner {
    pub(crate) limits: FontLimits,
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
    pub(crate) primary_names: bool,
    pub(crate) refresh_primary_names: bool,
    pub(crate) skip_explicit_cmap_preflight: bool,
    pub(crate) retain_memory_sources: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    reuse_paths: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    explicit_sources: Vec<ExplicitSourceEntry>,
    pub(crate) initial: Vec<ResolvedFace>,
    pub(crate) blobs: HashMap<ContentDigest, FontData>,
    #[cfg(any(
        all(feature = "fs", not(target_family = "wasm")),
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    #[cfg_attr(
        not(any(feature = "system-scan", feature = "platform-query")),
        allow(dead_code)
    )]
    pub(crate) files: HashMap<PathBuf, FontData>,
    #[cfg(all(
        feature = "fs",
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    pub(crate) file_stamps: HashMap<PathBuf, Option<FileStamp>>,
    #[cfg(any(
        all(feature = "fs", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    pub(crate) aliases: HashMap<PathBuf, PathBuf>,
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(crate) scanned: Arc<Vec<ScannedFace>>,
    #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
    lazy_scan: bool,
    #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
    scan_roots: Arc<Vec<ScanRootRecord>>,
    #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
    scanned_entries: Arc<BTreeMap<ScanEntryKey, ScannedFileEntry>>,
    family_index: HashMap<UniCase<String>, Vec<usize>>,
    post_script_index: HashMap<String, usize>,
    index_metadata_bytes: usize,
    #[cfg(feature = "platform-query")]
    pub(crate) platform: Option<PlatformCatalog>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) open_files: Arc<crate::io_pool::OpenFilePool>,
    initial_fingerprint: ContentDigest,
    scan_fingerprint: Option<ContentDigest>,
    fingerprint: ContentDigest,
    stats: CatalogStats,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog")
            .field("stats", &self.stats())
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

impl Catalog {
    pub fn builder() -> CatalogBuilder {
        CatalogBuilder::new()
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) fn location_file(&self, path: &Path) -> Option<(PathBuf, FileStamp)> {
        let matches =
            |slot: &ExplicitFileSlot| slot.raw_path == path || slot.canonical_path == path;
        self.0
            .explicit_sources
            .iter()
            .find_map(|source| match source {
                ExplicitSourceEntry::File(slot) if matches(slot) => {
                    slot.stamp.map(|stamp| (slot.canonical_path.clone(), stamp))
                }
                ExplicitSourceEntry::Directory { entries, .. } => entries
                    .values()
                    .find(|slot| matches(slot))
                    .and_then(|slot| slot.stamp.map(|stamp| (slot.canonical_path.clone(), stamp))),
                _ => None,
            })
    }

    pub fn initial_faces(&self) -> &[ResolvedFace] {
        &self.0.initial
    }

    /// Looks up a retained explicit blob by its content digest.
    pub fn initial_data(&self, digest: &ContentDigest) -> Option<&FontData> {
        self.0.blobs.get(digest)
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
    pub(crate) fn explicit_file_stamp(&self, key: &Path) -> Option<crate::source::FileStamp> {
        #[cfg(feature = "fs")]
        {
            self.0.file_stamps.get(key).copied().flatten()
        }
        #[cfg(not(feature = "fs"))]
        {
            let _ = key;
            None
        }
    }

    /// Enumerates explicit faces followed by indexed system faces in discovery order.
    /// Native query results become visible through the registry that selected them.
    pub fn faces(&self) -> impl ExactSizeIterator<Item = CatalogFace<'_>> + Clone {
        (0..self.face_count()).map(|position| CatalogFace {
            catalog: self,
            position,
        })
    }

    /// Gets a candidate by its position in [`Self::faces`].
    pub fn face(&self, position: usize) -> Option<CatalogFace<'_>> {
        (position < self.face_count()).then_some(CatalogFace {
            catalog: self,
            position,
        })
    }

    pub fn face_count(&self) -> usize {
        self.0.stats.initial_faces + self.0.stats.scanned_faces
    }

    pub fn stats(&self) -> CatalogStats {
        self.0.stats
    }

    pub fn limits(&self) -> &FontLimits {
        &self.0.limits
    }

    /// Fingerprint of the ordered explicit and scanned faces. Native service results
    /// have operation-local identity and do not participate in this digest.
    pub fn fingerprint(&self) -> ContentDigest {
        self.0.fingerprint
    }

    /// SHA-256 of each retained explicit face's blob digest and big-endian data index, in order.
    pub fn initial_fingerprint(&self) -> ContentDigest {
        self.0.initial_fingerprint
    }

    /// The corresponding ordered digest for metadata-only faces, if a scan was requested.
    pub fn scan_fingerprint(&self) -> Option<ContentDigest> {
        self.0.scan_fingerprint
    }

    #[cfg(feature = "platform-query")]
    pub fn platform(&self) -> Option<&PlatformCatalog> {
        self.0.platform.as_ref()
    }

    /// Serializes this catalog's system-scanned face index (paths, `FileStamp`s, metadata,
    /// `cmap`, and verification probes) into a compact SHA-256-verified binary snapshot that can
    /// be passed to [`CatalogBuilder::with_scan_cache`] or [`SystemScanner::with_index_cache`]
    /// on the next cold start.
    #[cfg(feature = "system-scan")]
    pub fn export_scan_cache(&self, control: &dyn Checkpoint) -> Result<Vec<u8>, Error> {
        #[cfg(not(target_family = "wasm"))]
        {
            crate::scan_cache::encode(
                &self.0.scanned_entries,
                self.0.lazy_scan,
                self.0.refresh_primary_names,
                control,
            )
        }
        #[cfg(target_family = "wasm")]
        {
            control.check(Stage::Discovery)?;
            Err(Error::FilesystemUnavailable)
        }
    }

    /// Creates a new immutable [`Catalog`] layering additional explicit [`FontSource`] items
    /// (for example embedded document or user-imported fonts) on top of this catalog while
    /// reusing any system scan results, open-file pool, and native platform service in O(1)
    /// without rescanning system directories.
    pub fn with_additional_sources(
        &self,
        sources: impl IntoIterator<Item = impl Into<FontSource>>,
        control: &dyn Checkpoint,
    ) -> Result<Catalog, Error> {
        control.check(Stage::Admission)?;
        let mut loaded = Loader::from_existing(self, control);
        loaded.load_sources(sources.into_iter().map(Into::into))?;

        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if loaded.stats.scanned_faces > 0 {
            check_limit(
                ResourceKind::SystemFaces,
                loaded
                    .stats
                    .initial_faces
                    .saturating_add(loaded.stats.scanned_faces),
                self.0.limits.max_system_faces,
            )?;
        }

        let initial_fingerprint: ContentDigest = loaded.fingerprint.finalize().into();
        let mut combined = Sha256::new();
        combined.update(initial_fingerprint);
        if let Some(scanned) = self.0.scan_fingerprint {
            combined.update(scanned);
        }

        let meta_before_indices = loaded.stats.metadata_bytes;
        let family_index = build_family_index(
            &loaded.faces,
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            &self.0.scanned,
            &mut loaded.stats.metadata_bytes,
            self.0.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        let post_script_index = build_post_script_index(
            &loaded.faces,
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            &self.0.scanned,
            &mut loaded.stats.metadata_bytes,
            self.0.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        let index_metadata_bytes = loaded
            .stats
            .metadata_bytes
            .saturating_sub(meta_before_indices);
        control.check(Stage::Admission)?;

        Ok(Catalog(Arc::new(CatalogInner {
            limits: self.0.limits.clone(),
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
            primary_names: self.0.primary_names,
            refresh_primary_names: self.0.refresh_primary_names,
            skip_explicit_cmap_preflight: self.0.skip_explicit_cmap_preflight,
            retain_memory_sources: self.0.retain_memory_sources,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            reuse_paths: self.0.reuse_paths,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            explicit_sources: loaded.explicit_sources,
            initial: loaded.faces,
            blobs: loaded.blobs,
            #[cfg(any(
                all(feature = "fs", not(target_family = "wasm")),
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            files: {
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                {
                    loaded.files
                }
                #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
                {
                    self.0.files.clone()
                }
            },
            #[cfg(all(
                feature = "fs",
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            file_stamps: loaded.file_stamps,
            #[cfg(any(
                all(feature = "fs", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            aliases: {
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                {
                    loaded.aliases
                }
                #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
                {
                    self.0.aliases.clone()
                }
            },
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            scanned: Arc::clone(&self.0.scanned),
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            lazy_scan: self.0.lazy_scan,
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            scan_roots: Arc::clone(&self.0.scan_roots),
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            scanned_entries: Arc::clone(&self.0.scanned_entries),
            family_index,
            post_script_index,
            index_metadata_bytes,
            #[cfg(feature = "platform-query")]
            platform: self.0.platform.clone(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            open_files: Arc::clone(&self.0.open_files),
            initial_fingerprint,
            scan_fingerprint: self.0.scan_fingerprint,
            fingerprint: combined.finalize().into(),
            stats: loaded.stats,
        })))
    }

    /// Releases rebuildable internal lookup caches on any attached native platform service
    /// and trims pooled open font file descriptors without altering this catalog's immutable
    /// explicit or scanned faces or dropping OS service handles.
    pub fn trim_caches(&self, aggressive: bool) {
        #[cfg(feature = "platform-query")]
        if let Some(platform) = &self.0.platform {
            platform.trim_caches(aggressive);
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        self.0.open_files.trim(aggressive);
        #[cfg(not(any(
            feature = "platform-query",
            all(feature = "fs", not(target_family = "wasm"))
        )))]
        let _ = aggressive;
    }

    /// Returns the number of distinct disk font file descriptors currently held open in this
    /// catalog's bounded open-file pool. Always `0` without `fs` or on WebAssembly.
    pub fn open_file_count(&self) -> usize {
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        {
            self.0.open_files.open_count()
        }
        #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
        {
            0
        }
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) fn open_files(&self) -> Arc<crate::io_pool::OpenFilePool> {
        Arc::clone(&self.0.open_files)
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) fn path_identities(&self) -> HashMap<&Path, PathIdentity> {
        let mut identities: HashMap<&Path, PathIdentity> = HashMap::new();
        for face in &self.0.initial {
            if let Some(path) = face.provenance().path() {
                let entry = identities.entry(path).or_default();
                let digest = face.content_digest();
                if !entry.explicit.contains(&digest) {
                    entry.explicit.push(digest);
                }
            }
        }
        // Include shadowed explicit files retained in `CatalogInner.files` so removing or
        // redirecting an explicit directory invalidates native `path_faces` that borrowed those
        // bytes without creating a paid `FileSnapshot`.
        for (path, data) in &self.0.files {
            let entry = identities.entry(path.as_path()).or_default();
            let digest = data.content_digest();
            if !entry.explicit.contains(&digest) {
                entry.explicit.push(digest);
            }
        }
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        for scanned in self.0.scanned_entries.values() {
            let entry = identities
                .entry(scanned.canonical_path.as_path())
                .or_default();
            let sig = (scanned.digest, scanned.digest_is_full, scanned.stamp);
            if !entry.scanned.contains(&sig) {
                entry.scanned.push(sig);
            }
        }
        identities
    }

    /// Finds explicit and scanned catalog faces matching any localized OpenType family name
    /// (typographic, legacy, or WWS) for `family`, case-insensitively in discovery order.
    pub fn faces_by_family(
        &self,
        family: &str,
    ) -> impl ExactSizeIterator<Item = CatalogFace<'_>> + Clone {
        let positions = self.family_positions(family);
        positions.iter().map(|&position| CatalogFace {
            catalog: self,
            position,
        })
    }

    pub(crate) fn family_positions(&self, family: &str) -> &[usize] {
        if family.is_empty() {
            return &[];
        }
        self.0
            .family_index
            .get(&UniCase::new(family.to_owned()))
            .map_or(&[], Vec::as_slice)
    }

    /// Finds the first explicit or scanned catalog face with the exact OpenType PostScript name.
    pub fn face_by_post_script_name(&self, post_script_name: &str) -> Option<CatalogFace<'_>> {
        if post_script_name.is_empty() {
            return None;
        }
        let &position = self.0.post_script_index.get(post_script_name)?;
        self.face(position)
    }

    /// Re-indexes a single font file path and returns an updated catalog without rescanning
    /// untouched files.
    ///
    /// If `path` was removed from disk, its stale faces are dropped from the returned catalog
    /// and any previously shadowed backup explicit or scanned faces are restored in deterministic
    /// discovery order. Existing [`Catalog`] handles and admitted [`ResolvedFace`] snapshots
    /// remain immutable.
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub fn refresh_path(&self, path: &Path, control: &dyn Checkpoint) -> Result<Catalog, Error> {
        self.refresh_path_detailed(path, control)
            .map(|(catalog, _)| catalog)
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) fn refresh_path_detailed(
        &self,
        path: &Path,
        control: &dyn Checkpoint,
    ) -> Result<(Catalog, bool), Error> {
        control.check(Stage::Admission)?;
        let file_exists = match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(source_error(path, "expected a regular font file"));
                }
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(io_error(path, error)),
        };

        let target_canon = canonicalize_or_parent(path);
        let dir_candidate: Option<PathBuf> = if file_exists && crate::source::is_font_path(path) {
            match fs::canonicalize(path) {
                Ok(canon) => match verify_font_file(&canon, control, Stage::Admission) {
                    Ok(()) => Some(canon),
                    Err(error @ Error::Aborted(_)) => return Err(error),
                    Err(_) => None,
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(io_error(path, error)),
            }
        } else {
            None
        };
        let other_dir_candidate: Option<PathBuf> =
            if file_exists && !crate::source::is_font_path(path) {
                match fs::canonicalize(path) {
                    Ok(canon) => match verify_font_file(&canon, control, Stage::Admission) {
                        Ok(()) => Some(canon),
                        Err(error @ Error::Aborted(_)) => return Err(error),
                        Err(_) => None,
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(io_error(path, error)),
                }
            } else {
                None
            };

        let limits = &self.0.limits;
        let prev_system_scan_bytes = self.0.stats.system_scan_bytes;
        let mut stats = CatalogStats {
            explicit_directory_entries: self.0.stats.explicit_directory_entries,
            system_directory_entries: self.0.stats.system_directory_entries,
            ..CatalogStats::default()
        };

        let mut explicit_sources = self.0.explicit_sources.clone();
        let mut forced_file_entries: HashSet<usize> = HashSet::new();
        let mut forced_dir_entries: HashSet<(usize, Vec<OsString>)> = HashSet::new();
        let mut matched_file_entries: Vec<usize> = Vec::new();
        let mut matched_dir_entries: Vec<(usize, Vec<OsString>)> = Vec::new();

        // Pass 1: Identify all explicit `Directory` registrations whose canonical root changed
        // (redirected, vanished, or reappeared) and subtract ALL of their old directory entry
        // counts upfront, AND pre-remove matching entries, vanished unretained shadowed backups,
        // and vanished dirs from non-redirected directories, so simultaneous redirects and
        // deletions never depend on registration order.
        let mut current_dir_canon_roots: Vec<Option<PathBuf>> = vec![None; explicit_sources.len()];
        let mut redirected_dir_sources: Vec<bool> = vec![false; explicit_sources.len()];
        for (idx, entry) in explicit_sources.iter().enumerate() {
            control.check(Stage::Admission)?;
            if let ExplicitSourceEntry::Directory {
                raw_root,
                canonical_root,
                ..
            } = entry
            {
                let current_canon_root = match fs::canonicalize(raw_root) {
                    Ok(canon) => Some(canon),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(io_error(raw_root, error)),
                };
                if *canonical_root != current_canon_root {
                    redirected_dir_sources[idx] = true;
                }
                current_dir_canon_roots[idx] = current_canon_root;
            }
        }
        let any_dir_redirected = redirected_dir_sources.iter().any(|&redirected| redirected);
        for (idx, entry) in explicit_sources.iter_mut().enumerate() {
            control.check(Stage::Admission)?;
            if let ExplicitSourceEntry::Directory {
                raw_root: _,
                canonical_root,
                entries,
                known_dirs,
                other_entry_names,
                entry_count,
            } = entry
            {
                let current_canon_root = current_dir_canon_roots[idx].clone();
                if redirected_dir_sources[idx] {
                    stats.explicit_directory_entries = stats
                        .explicit_directory_entries
                        .saturating_sub(*entry_count);
                    entries.clear();
                    known_dirs.clear();
                    other_entry_names.clear();
                    *canonical_root = current_canon_root;
                    *entry_count = 0;
                } else {
                    let canon_root = current_canon_root
                        .clone()
                        .or_else(|| canonical_root.clone());
                    let traverses_internal_symlink = file_exists
                        && canon_root
                            .as_deref()
                            .is_some_and(|root| path_traverses_symlink_inside_root(path, root));
                    let logical_rel = canon_root
                        .as_deref()
                        .and_then(|root| logical_rel_components_under_root(path, root));
                    let replaced_ancestors = logical_rel
                        .as_deref()
                        .map(|rel| replaced_ancestor_file_keys(canon_root.as_deref(), rel))
                        .unwrap_or_default();
                    let vanished_ancestor = logical_rel
                        .as_deref()
                        .and_then(|rel| shallowest_vanished_ancestor(canon_root.as_deref(), rel));
                    let existing_keys: Vec<Vec<OsString>> = entries
                        .iter()
                        .filter(|(rel_key, slot)| {
                            let prefix_match = logical_rel
                                .as_ref()
                                .is_some_and(|rel| rel_key.starts_with(rel));
                            let ancestor_replaced = replaced_ancestors.contains(rel_key);
                            let in_vanished_subtree = vanished_ancestor
                                .as_deref()
                                .is_some_and(|anc| rel_key.starts_with(anc));
                            if ancestor_replaced || in_vanished_subtree {
                                true
                            } else if traverses_internal_symlink {
                                // Only revoke an entry at the exact logical path when the input
                                // traverses an in-root symlink; never evict an untouched real file
                                // merely because the symlink alias targets its canonical path.
                                prefix_match
                            } else {
                                prefix_match
                                    || slot.raw_path == path
                                    || slot.canonical_path == path
                                    || target_canon
                                        .as_deref()
                                        .is_some_and(|target| slot.canonical_path == target)
                            }
                        })
                        .map(|(rel_key, _)| rel_key.clone())
                        .collect();
                    let mut removed_keys: HashSet<Vec<OsString>> = HashSet::new();
                    let rel_is_real_dir = logical_rel
                        .as_deref()
                        .is_some_and(|rel| is_existing_real_dir(canon_root.as_deref(), rel));
                    for key in existing_keys {
                        if entries.remove(&key).is_some() {
                            let became_dir = replaced_ancestors.contains(&key)
                                || (rel_is_real_dir
                                    && logical_rel.as_deref() == Some(key.as_slice()));
                            if became_dir && known_dirs.insert(key.clone(), 0).is_none() {
                                continue;
                            }
                            if !became_dir
                                && is_existing_skipped_entry(canon_root.as_deref(), &key)
                                && other_entry_names.insert(key.clone())
                            {
                                if key.len() > 1
                                    && let Some(parent_other) =
                                        known_dirs.get_mut(&key[..key.len() - 1])
                                {
                                    *parent_other = parent_other.saturating_add(1);
                                }
                                continue;
                            }
                            removed_keys.insert(key);
                        }
                    }
                    for anc in &replaced_ancestors {
                        if other_entry_names.remove(anc) {
                            if anc.len() > 1
                                && let Some(parent_other) =
                                    known_dirs.get_mut(&anc[..anc.len() - 1])
                            {
                                *parent_other = parent_other.saturating_sub(1);
                            }
                            if known_dirs.insert(anc.clone(), 0).is_some() {
                                removed_keys.insert(anc.clone());
                            }
                        }
                    }
                    if !file_exists
                        && let Some(rel) = logical_rel.as_ref()
                        && other_entry_names.remove(rel)
                    {
                        if rel.len() > 1
                            && let Some(parent_other) = known_dirs.get_mut(&rel[..rel.len() - 1])
                        {
                            *parent_other = parent_other.saturating_sub(1);
                        }
                        if !(rel_is_real_dir && known_dirs.insert(rel.clone(), 0).is_none()) {
                            removed_keys.insert(rel.clone());
                        }
                    }
                    if !file_exists || any_dir_redirected || !removed_keys.is_empty() {
                        // Proactively drop shadowed explicit directory backups that have already
                        // vanished from disk (regardless of `reuse_paths` / `retained_blob`)
                        // before Pass 2 enforces cumulative directory entry limits across redirects.
                        let mut vanished_backups = Vec::new();
                        for (rel_key, slot) in entries.iter() {
                            control.check(Stage::Admission)?;
                            if (slot.unretained_shadowed
                                || slot.faces.is_empty()
                                || !slot.shadowed_descriptors.is_empty())
                                && fs::symlink_metadata(&slot.raw_path)
                                    .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
                            {
                                vanished_backups.push(rel_key.clone());
                            }
                        }
                        for key in vanished_backups {
                            if entries.remove(&key).is_some() {
                                removed_keys.insert(key);
                            }
                        }
                    }
                    *entry_count = entry_count.saturating_sub(removed_keys.len());
                    stats.explicit_directory_entries = stats
                        .explicit_directory_entries
                        .saturating_sub(removed_keys.len());
                    for removed in &removed_keys {
                        let pruned = prune_removed_dirs(
                            canon_root.as_deref(),
                            removed,
                            known_dirs,
                            other_entry_names,
                            |prefix| entries.keys().any(|key| key.starts_with(prefix)),
                        );
                        *entry_count = entry_count.saturating_sub(pruned);
                        stats.explicit_directory_entries =
                            stats.explicit_directory_entries.saturating_sub(pruned);
                    }
                    if vanished_ancestor.is_some()
                        && let Some(rel) = logical_rel.as_deref()
                    {
                        let pruned = prune_removed_dirs(
                            canon_root.as_deref(),
                            rel,
                            known_dirs,
                            other_entry_names,
                            |prefix| entries.keys().any(|key| key.starts_with(prefix)),
                        );
                        *entry_count = entry_count.saturating_sub(pruned);
                        stats.explicit_directory_entries =
                            stats.explicit_directory_entries.saturating_sub(pruned);
                    }
                    if let Some(rel) = logical_rel.as_deref()
                        && known_dirs.contains_key(rel)
                    {
                        let pruned = prune_dir_prefix(
                            canon_root.as_deref(),
                            rel,
                            known_dirs,
                            other_entry_names,
                            |prefix| entries.keys().any(|key| key.starts_with(prefix)),
                        );
                        *entry_count = entry_count.saturating_sub(pruned);
                        stats.explicit_directory_entries =
                            stats.explicit_directory_entries.saturating_sub(pruned);
                    }
                }
            }
        }

        // Pass 2: Walk redirected directories in registration order and apply incremental additions
        // to non-redirected explicit `File` and `Directory` registrations.
        let mut redirected_explicit_paths: HashSet<PathBuf> = HashSet::new();
        for (idx, entry) in explicit_sources.iter_mut().enumerate() {
            control.check(Stage::Admission)?;
            match entry {
                ExplicitSourceEntry::Memory { .. } => {}
                ExplicitSourceEntry::File(slot) => {
                    if explicit_file_slot_matches(slot, path, target_canon.as_deref()) {
                        matched_file_entries.push(idx);
                    }
                }
                ExplicitSourceEntry::Directory {
                    raw_root,
                    canonical_root,
                    entries,
                    known_dirs,
                    other_entry_names,
                    entry_count,
                } => {
                    if redirected_dir_sources[idx] {
                        if let Some(new_canon_root) = current_dir_canon_roots[idx].as_ref() {
                            let before_entries = stats.explicit_directory_entries;
                            let mut walk = DirectoryWalk {
                                control,
                                stage: Stage::Admission,
                                max_entries: limits.max_directory_entries,
                                max_depth: limits.max_directory_depth,
                                entries: before_entries,
                            };
                            walk.visit_canonical_root_with_dirs(
                                new_canon_root,
                                false,
                                |dir_path, other_entries, other_paths| {
                                    let rel =
                                        dir_path.strip_prefix(new_canon_root).map_err(|_| {
                                            source_changed(
                                                dir_path,
                                                "directory root changed during traversal",
                                            )
                                        })?;
                                    let rel_components: Vec<OsString> = rel
                                        .components()
                                        .map(|c| c.as_os_str().to_owned())
                                        .collect();
                                    if !rel_components.is_empty() {
                                        known_dirs.insert(rel_components, other_entries);
                                    }
                                    for other_path in other_paths {
                                        let other_rel = other_path
                                            .strip_prefix(new_canon_root)
                                            .map_err(|_| {
                                                source_changed(
                                                    other_path,
                                                    "directory root changed during traversal",
                                                )
                                            })?;
                                        let other_components: Vec<OsString> = other_rel
                                            .components()
                                            .map(|c| c.as_os_str().to_owned())
                                            .collect();
                                        if !other_components.is_empty() {
                                            other_entry_names.insert(other_components);
                                        }
                                    }
                                    Ok(())
                                },
                                |file_path| {
                                    let rel =
                                        file_path.strip_prefix(new_canon_root).map_err(|_| {
                                            source_changed(
                                                file_path,
                                                "directory root changed during traversal",
                                            )
                                        })?;
                                    let rel_components: Vec<OsString> = rel
                                        .components()
                                        .map(|c| c.as_os_str().to_owned())
                                        .collect();
                                    redirected_explicit_paths.insert(file_path.to_path_buf());
                                    entries.insert(
                                        rel_components.clone(),
                                        ExplicitFileSlot {
                                            raw_path: file_path.to_path_buf(),
                                            canonical_path: file_path.to_path_buf(),
                                            discovered: true,
                                            present: true,
                                            owns_canonical_path: true,
                                            input_bytes: 0,
                                            digest: None,
                                            stamp: None,
                                            faces: Vec::new(),
                                            retained_blob: None,
                                            unretained_shadowed: true,
                                            skipped_as_duplicate_digest: false,
                                            shadowed_descriptors: Vec::new(),
                                        },
                                    );
                                    forced_dir_entries.insert((idx, rel_components));
                                    Ok(())
                                },
                            )?;
                            *entry_count = walk.entries.saturating_sub(before_entries);
                            stats.explicit_directory_entries = walk.entries;
                        }
                        continue;
                    }

                    let canon_root = current_dir_canon_roots[idx]
                        .clone()
                        .or_else(|| canonical_root.clone());

                    if let Some(canon_path) = dir_candidate.as_deref()
                        && let Some(rel_key) = matching_directory_key_for_root(
                            path,
                            canon_path,
                            raw_root,
                            canon_root.as_deref(),
                            limits.max_directory_depth,
                            ResourceKind::DirectoryDepth,
                            control,
                        )?
                    {
                        let (added_total, reclaimed_other) =
                            claim_directory_entry_for_file(&rel_key, known_dirs, other_entry_names);
                        *entry_count = entry_count
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        stats.explicit_directory_entries = stats
                            .explicit_directory_entries
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        check_limit(
                            ResourceKind::DirectoryEntries,
                            stats.explicit_directory_entries,
                            limits.max_directory_entries,
                        )?;
                        entries.insert(
                            rel_key.clone(),
                            ExplicitFileSlot {
                                raw_path: canon_path.to_path_buf(),
                                canonical_path: canon_path.to_path_buf(),
                                discovered: true,
                                present: true,
                                owns_canonical_path: true,
                                input_bytes: 0,
                                digest: None,
                                stamp: None,
                                faces: Vec::new(),
                                retained_blob: None,
                                unretained_shadowed: false,
                                skipped_as_duplicate_digest: false,
                                shadowed_descriptors: Vec::new(),
                            },
                        );
                        matched_dir_entries.push((idx, rel_key));
                    } else if let Some(canon_path) = other_dir_candidate.as_deref()
                        && let Some(rel_key) = matching_directory_key_for_root(
                            path,
                            canon_path,
                            raw_root,
                            canon_root.as_deref(),
                            limits.max_directory_depth,
                            ResourceKind::DirectoryDepth,
                            control,
                        )?
                    {
                        let (added_total, reclaimed_other) = claim_directory_entry_for_other(
                            &rel_key,
                            known_dirs,
                            other_entry_names,
                        );
                        *entry_count = entry_count
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        stats.explicit_directory_entries = stats
                            .explicit_directory_entries
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        check_limit(
                            ResourceKind::DirectoryEntries,
                            stats.explicit_directory_entries,
                            limits.max_directory_entries,
                        )?;
                    }
                }
            }
        }

        // Resolve all scan roots' current canonical paths ONCE upfront so explicit overlap checks
        // and scan Pass 1 / Pass 2 observe the exact same root targets without TOCTOU drift.
        #[cfg(feature = "system-scan")]
        let resolved_scan_canon_roots: Vec<Option<PathBuf>> =
            if self.0.scan_fingerprint.is_some() || !self.0.scanned_entries.is_empty() {
                let mut resolved = Vec::with_capacity(self.0.scan_roots.len());
                for root in self.0.scan_roots.iter() {
                    control.check(Stage::Admission)?;
                    let current = match fs::canonicalize(&root.raw) {
                        Ok(canon) => Some(canon),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                        Err(error)
                            if root.skip_unreadable
                                && error.kind() == std::io::ErrorKind::PermissionDenied =>
                        {
                            None
                        }
                        Err(error) => return Err(io_error(&root.raw, error)),
                    };
                    resolved.push(current);
                }
                resolved
            } else {
                Vec::new()
            };
        #[cfg(feature = "system-scan")]
        let redirecting_scan_canon_roots: Vec<PathBuf> = self
            .0
            .scan_roots
            .iter()
            .zip(resolved_scan_canon_roots.iter())
            .filter_map(|(root, current)| {
                let current = current.as_ref()?;
                (root.canonical.as_deref() != Some(current.as_path())).then(|| current.clone())
            })
            .collect();
        #[cfg(not(feature = "system-scan"))]
        let redirecting_scan_canon_roots: Vec<PathBuf> = Vec::new();
        // Collect every canonical path being refreshed by ANY explicit `File`, explicit
        // `Directory`, or `SystemScanner` root so overlapping roots (e.g. `[root, root/real]`
        // when `refresh_path(root/link/x.ttf)` crosses an interior symlink in `root` but resolves
        // cleanly inside `root/real`) never publish two versions of the same physical file.
        let mut refreshed_canon_paths: HashSet<PathBuf> = redirected_explicit_paths.clone();
        if file_exists {
            for &idx in &matched_file_entries {
                if let ExplicitSourceEntry::File(slot) = &explicit_sources[idx] {
                    if let Ok(canon) = fs::canonicalize(&slot.raw_path) {
                        refreshed_canon_paths.insert(canon);
                    } else if let Some(canon) = target_canon.as_ref() {
                        refreshed_canon_paths.insert(canon.clone());
                    }
                }
            }
            for (idx, rel_key) in &matched_dir_entries {
                if let ExplicitSourceEntry::Directory { entries, .. } = &explicit_sources[*idx]
                    && let Some(slot) = entries.get(rel_key)
                {
                    refreshed_canon_paths.insert(slot.canonical_path.clone());
                }
            }
            #[cfg(feature = "system-scan")]
            if let Some(canon_path) = dir_candidate.as_deref() {
                for (root, current_canon_root) in self
                    .0
                    .scan_roots
                    .iter()
                    .zip(resolved_scan_canon_roots.iter())
                {
                    let canon_root = current_canon_root.as_deref().or(root.canonical.as_deref());
                    if matching_directory_key_for_root(
                        path,
                        canon_path,
                        &root.raw,
                        canon_root,
                        limits.max_directory_depth,
                        ResourceKind::SystemDirectoryDepth,
                        control,
                    )?
                    .is_some()
                    {
                        refreshed_canon_paths.insert(canon_path.to_path_buf());
                        break;
                    }
                }
            }
        }
        if !refreshed_canon_paths.is_empty() || !redirecting_scan_canon_roots.is_empty() {
            for (idx, entry) in explicit_sources.iter_mut().enumerate() {
                control.check(Stage::Admission)?;
                match entry {
                    ExplicitSourceEntry::Memory { .. } => {}
                    ExplicitSourceEntry::File(slot) => {
                        if slot.present && !forced_file_entries.contains(&idx) {
                            // Re-resolve `slot.raw_path` rather than trusting stale
                            // `slot.canonical_path`: if a parent symlink of `slot.raw_path` was
                            // retargeted alongside a directory redirect, overlap MUST be judged on
                            // the current canonical target so unrelated files cannot poison
                            // `shared_reads`.
                            let current_canon = fs::canonicalize(&slot.raw_path).ok();
                            let overlaps = current_canon.as_deref().is_some_and(|canon| {
                                refreshed_canon_paths.contains(canon)
                                    || redirecting_scan_canon_roots.iter().any(|root| {
                                        slot_overlaps_redirected_root(
                                            canon,
                                            root,
                                            limits.max_directory_depth,
                                        )
                                    })
                            });
                            if overlaps {
                                if let Some(canon) = current_canon {
                                    slot.canonical_path = canon;
                                }
                                slot.input_bytes = 0;
                                slot.digest = None;
                                slot.faces.clear();
                                slot.retained_blob = None;
                                slot.unretained_shadowed = true;
                                slot.skipped_as_duplicate_digest = false;
                                slot.shadowed_descriptors.clear();
                                forced_file_entries.insert(idx);
                            }
                        }
                    }
                    ExplicitSourceEntry::Directory { entries, .. } => {
                        if redirected_dir_sources[idx] {
                            continue;
                        }
                        for (rel_key, slot) in entries.iter_mut() {
                            if slot.present
                                && !forced_dir_entries
                                    .iter()
                                    .any(|(i, k)| *i == idx && k == rel_key)
                                && (refreshed_canon_paths.contains(&slot.canonical_path)
                                    || redirecting_scan_canon_roots.iter().any(|root| {
                                        slot_overlaps_redirected_root(
                                            &slot.canonical_path,
                                            root,
                                            limits.max_directory_depth,
                                        )
                                    }))
                            {
                                slot.input_bytes = 0;
                                slot.digest = None;
                                slot.faces.clear();
                                slot.retained_blob = None;
                                slot.unretained_shadowed = true;
                                slot.skipped_as_duplicate_digest = false;
                                slot.shadowed_descriptors.clear();
                                forced_dir_entries.insert((idx, rel_key.clone()));
                            }
                        }
                    }
                }
            }
        }

        // Mark matched explicit refresh target slots as placeholders and defer the actual file
        // read into the registration-order replay loop so cumulative `max_files` and `max_bytes`
        // budgets are enforced before reading bytes from disk, while sharing the read bytes across
        // duplicate registrations of the same target.
        let mut target_file_entries: HashSet<usize> = HashSet::new();
        let mut target_dir_entries: HashSet<(usize, Vec<OsString>)> = HashSet::new();
        if !matched_file_entries.is_empty() || !matched_dir_entries.is_empty() {
            if file_exists {
                for &idx in &matched_file_entries {
                    if let ExplicitSourceEntry::File(slot) = &mut explicit_sources[idx] {
                        slot.present = true;
                        slot.input_bytes = 0;
                        slot.digest = None;
                        slot.faces.clear();
                        slot.retained_blob = None;
                        slot.unretained_shadowed = true;
                        slot.skipped_as_duplicate_digest = false;
                        slot.shadowed_descriptors.clear();
                        forced_file_entries.insert(idx);
                        target_file_entries.insert(idx);
                    }
                }
                for (idx, rel_key) in &matched_dir_entries {
                    if let ExplicitSourceEntry::Directory { entries, .. } =
                        &mut explicit_sources[*idx]
                        && let Some(slot) = entries.get_mut(rel_key)
                    {
                        slot.present = true;
                        slot.input_bytes = 0;
                        slot.digest = None;
                        slot.faces.clear();
                        slot.retained_blob = None;
                        slot.unretained_shadowed = true;
                        slot.skipped_as_duplicate_digest = false;
                        slot.shadowed_descriptors.clear();
                        forced_dir_entries.insert((*idx, rel_key.clone()));
                        target_dir_entries.insert((*idx, rel_key.clone()));
                    }
                }
            } else {
                for &idx in &matched_file_entries {
                    if let ExplicitSourceEntry::File(slot) = &mut explicit_sources[idx] {
                        slot.present = false;
                        slot.owns_canonical_path = false;
                        slot.input_bytes = 0;
                        slot.digest = None;
                        slot.faces.clear();
                        slot.retained_blob = None;
                        slot.unretained_shadowed = false;
                        slot.skipped_as_duplicate_digest = false;
                        slot.shadowed_descriptors.clear();
                    }
                }
            }
        }

        // Replay all explicit sources in exact registration order through unified digest and
        // descriptor arbitration so earlier sources retain strict precedence, duplicate
        // registrations preserve exact file/byte charges, and backup sources unshadow cleanly.
        // If an unshadowed backup reads a canonical path that overlaps an untouched earlier or
        // later explicit source, promote those overlapping slots and re-run replay reusing
        // `shared_reads` so one physical file never publishes two versions.
        let base_stats = stats;
        let base_explicit_sources = (explicit_sources.len() > 1).then(|| explicit_sources.clone());
        let mut shared_reads: HashMap<PathBuf, ExplicitFileRead> = HashMap::new();
        let mut seen: HashSet<ContentDigest>;
        let mut descriptors: HashSet<DescriptorDigest>;
        let mut blobs: HashMap<ContentDigest, FontData>;
        let mut files: HashMap<PathBuf, FontData>;
        #[cfg(any(
            feature = "system-scan",
            all(
                feature = "platform-query",
                any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ))]
        let mut file_stamps: HashMap<PathBuf, Option<FileStamp>>;
        let mut aliases: HashMap<PathBuf, PathBuf>;
        let mut kept_initial: Vec<ResolvedFace>;

        loop {
            stats = base_stats;
            seen = HashSet::new();
            let mut seen_dropped_memory: HashSet<ContentDigest> = HashSet::new();
            descriptors = HashSet::new();
            blobs = HashMap::new();
            files = HashMap::new();
            #[cfg(any(
                feature = "system-scan",
                all(
                    feature = "platform-query",
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            {
                file_stamps = HashMap::new();
            }
            aliases = HashMap::new();
            kept_initial = Vec::new();
            let mut unforced_canon_counts: HashMap<PathBuf, usize> = HashMap::new();
            let mut unforced_file_canons: HashMap<usize, PathBuf> = HashMap::new();
            if let Some(base_sources) = base_explicit_sources.as_ref() {
                for (idx, entry) in base_sources.iter().enumerate() {
                    match entry {
                        ExplicitSourceEntry::Memory { .. } => {}
                        ExplicitSourceEntry::File(slot) => {
                            if slot.present
                                && !forced_file_entries.contains(&idx)
                                && let Ok(canon) = fs::canonicalize(&slot.raw_path)
                            {
                                *unforced_canon_counts.entry(canon.clone()).or_insert(0) += 1;
                                unforced_file_canons.insert(idx, canon);
                            }
                        }
                        ExplicitSourceEntry::Directory { entries, .. } => {
                            if redirected_dir_sources[idx] {
                                continue;
                            }
                            for (rel_key, slot) in entries {
                                if slot.present
                                    && !forced_dir_entries
                                        .iter()
                                        .any(|(i, k)| *i == idx && k == rel_key)
                                {
                                    *unforced_canon_counts
                                        .entry(slot.canonical_path.clone())
                                        .or_insert(0) += 1;
                                }
                            }
                        }
                    }
                }
            }
            let mut restart_canons: HashSet<PathBuf> = HashSet::new();
            let mut aborted_early = false;
            let mut visited_unforced_canons: HashSet<PathBuf> = HashSet::new();
            let mut reached_entry_idx: usize = 0;
            let mut reached_dir_key: Option<Vec<OsString>> = None;

            let pass_result: Result<(), Error> = (|| {
                for (entry_idx, entry) in explicit_sources.iter_mut().enumerate() {
                    control.check(Stage::Admission)?;
                    reached_entry_idx = entry_idx;
                    reached_dir_key = None;
                    match entry {
                        ExplicitSourceEntry::Memory {
                            digest,
                            byte_len,
                            faces,
                            retained_blob,
                            shadowed_descriptors,
                        } => {
                            stats.input_files = stats.input_files.saturating_add(1);
                            check_limit(ResourceKind::Files, stats.input_files, limits.max_files)?;
                            let next_input_bytes =
                                stats.input_bytes.checked_add(*byte_len).ok_or_else(|| {
                                    Error::Limit(LimitExceeded {
                                        resource: ResourceKind::FontBytes,
                                        actual: usize::MAX,
                                        limit: limits.max_bytes,
                                    })
                                })?;
                            check_limit(
                                ResourceKind::FontBytes,
                                next_input_bytes,
                                limits.max_bytes,
                            )?;
                            stats.input_bytes = next_input_bytes;

                            if seen.contains(digest) || seen_dropped_memory.contains(digest) {
                                if self.0.retain_memory_sources
                                    && let Some(shared) = blobs.get(digest)
                                {
                                    *retained_blob = Some(shared.clone());
                                } else if !self.0.retain_memory_sources {
                                    *retained_blob = None;
                                }
                                faces.clear();
                                shadowed_descriptors.clear();
                                continue;
                            }

                            // If an earlier build dropped this memory blob when shadowed, recover the
                            // identical bytes from resident blobs if present; otherwise skip without
                            // claiming `seen` so later recoverable on-disk files can still unshadow.
                            let recovered_blob = if faces.is_empty() && retained_blob.is_none() {
                                match blobs.get(digest).or_else(|| self.0.blobs.get(digest)) {
                                    Some(existing) => Some(existing.clone()),
                                    None => {
                                        shadowed_descriptors.clear();
                                        seen_dropped_memory.insert(*digest);
                                        continue;
                                    }
                                }
                            } else {
                                retained_blob.clone()
                            };

                            let needs_reparse = recovered_blob.is_some()
                                && (faces.is_empty()
                                    || shadowed_descriptors
                                        .iter()
                                        .any(|desc| !descriptors.contains(desc)));
                            let (mut published, next_shadowed, blob_candidate) = if needs_reparse
                                && let Some(blob) = recovered_blob.as_ref()
                            {
                                let (published, next_shadowed) = parse_explicit_blob_into_catalog(
                                    blob,
                                    &FaceProvenance::Memory,
                                    stats.input_files,
                                    limits,
                                    self.0.refresh_primary_names,
                                    self.0.skip_explicit_cmap_preflight,
                                    &mut descriptors,
                                    &mut kept_initial,
                                    &mut stats,
                                    control,
                                )?;
                                (published, next_shadowed, Some(blob.clone()))
                            } else {
                                let mut published = Vec::new();
                                let mut next_shadowed = std::mem::take(shadowed_descriptors);
                                let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
                                let mut blob_candidate = recovered_blob;
                                for face in faces.iter() {
                                    control.check(Stage::Admission)?;
                                    if blob_candidate.is_none() {
                                        blob_candidate = Some(face.data().clone());
                                    }
                                    let desc = Descriptor::of(face.metadata()).digest();
                                    if descriptors.insert(desc) {
                                        check_limit(
                                            ResourceKind::FontFaces,
                                            kept_initial.len().saturating_add(1),
                                            limits.max_faces,
                                        )?;
                                        stats.metadata_bytes = stats
                                            .metadata_bytes
                                            .saturating_add(size_of::<FaceMetadata>())
                                            .saturating_add(face.metadata().heap_bytes());
                                        check_limit(
                                            ResourceKind::MetadataBytes,
                                            stats.metadata_bytes,
                                            limits.max_metadata_bytes,
                                        )?;
                                        local_published.insert(desc);
                                        let mut resolved = face.clone();
                                        if let Some(shared) = blobs.get(digest) {
                                            resolved.share_data(shared.clone());
                                        }
                                        published.push(resolved.clone());
                                        kept_initial.push(resolved);
                                    } else if !local_published.contains(&desc)
                                        && !next_shadowed.contains(&desc)
                                    {
                                        let overhead = next_shadowed
                                            .len()
                                            .saturating_add(1)
                                            .saturating_mul(size_of::<DescriptorDigest>());
                                        check_limit(
                                            ResourceKind::MetadataBytes,
                                            stats.metadata_bytes.saturating_add(overhead),
                                            limits.max_metadata_bytes,
                                        )?;
                                        next_shadowed.push(desc);
                                    }
                                }
                                (published, next_shadowed, blob_candidate)
                            };

                            let retain = !published.is_empty() || self.0.retain_memory_sources;
                            if retain && let Some(data) = blob_candidate {
                                seen.insert(*digest);
                                if !next_shadowed.is_empty() {
                                    stats.metadata_bytes = stats.metadata_bytes.saturating_add(
                                        next_shadowed
                                            .len()
                                            .saturating_mul(size_of::<DescriptorDigest>()),
                                    );
                                    check_limit(
                                        ResourceKind::MetadataBytes,
                                        stats.metadata_bytes,
                                        limits.max_metadata_bytes,
                                    )?;
                                }
                                let shared = match blobs.entry(*digest) {
                                    Entry::Occupied(entry) => entry.get().clone(),
                                    Entry::Vacant(entry) => {
                                        stats.initial_resident_bytes = stats
                                            .initial_resident_bytes
                                            .saturating_add(data.as_bytes().len());
                                        entry.insert(data).clone()
                                    }
                                };
                                for face in &mut published {
                                    face.share_data(shared.clone());
                                }
                                let start = kept_initial.len().saturating_sub(published.len());
                                for face in &mut kept_initial[start..] {
                                    face.share_data(shared.clone());
                                }
                                *retained_blob = Some(shared);
                                *faces = published;
                                *shadowed_descriptors = next_shadowed;
                            } else {
                                // Unretained shadowed memory source: release bytes and descriptors and do
                                // not claim `seen` so later recoverable on-disk files stay stable across
                                // consecutive refreshes.
                                seen_dropped_memory.insert(*digest);
                                faces.clear();
                                *retained_blob = None;
                                shadowed_descriptors.clear();
                            }
                        }
                        ExplicitSourceEntry::File(slot) => {
                            let forced = forced_file_entries.contains(&entry_idx);
                            if slot.present
                                && !forced
                                && let Some(canon) = unforced_file_canons.get(&entry_idx)
                            {
                                visited_unforced_canons.insert(canon.clone());
                            }
                            let target = target_file_entries
                                .contains(&entry_idx)
                                .then_some((path, target_canon.as_deref()));
                            if let ReplaySlotOutcome::RestartForOverlap(canon) =
                                replay_explicit_file_slot(
                                    slot,
                                    forced,
                                    target,
                                    &unforced_canon_counts,
                                    &mut shared_reads,
                                    &self.0.blobs,
                                    limits,
                                    self.0.refresh_primary_names,
                                    self.0.skip_explicit_cmap_preflight,
                                    self.0.reuse_paths,
                                    &mut seen,
                                    &mut descriptors,
                                    &mut blobs,
                                    &mut files,
                                    #[cfg(any(
                                        feature = "system-scan",
                                        all(
                                            feature = "platform-query",
                                            any(
                                                all(target_os = "linux", not(target_env = "ohos")),
                                                target_os = "freebsd",
                                                target_os = "android"
                                            )
                                        )
                                    ))]
                                    &mut file_stamps,
                                    &mut aliases,
                                    &mut kept_initial,
                                    &mut stats,
                                    control,
                                )?
                            {
                                restart_canons.insert(canon);
                                aborted_early = true;
                                break;
                            }
                        }
                        ExplicitSourceEntry::Directory {
                            raw_root,
                            canonical_root,
                            entries,
                            known_dirs,
                            other_entry_names,
                            entry_count,
                        } => {
                            let mut removed_missing_dir_keys: Vec<Vec<OsString>> = Vec::new();
                            let mut restart_for_overlap = false;
                            for (rel_key, slot) in entries.iter_mut() {
                                control.check(Stage::Admission)?;
                                reached_dir_key = Some(rel_key.clone());
                                let forced = forced_dir_entries
                                    .iter()
                                    .any(|(idx, key)| *idx == entry_idx && key == rel_key);
                                if slot.present && !forced {
                                    visited_unforced_canons.insert(slot.canonical_path.clone());
                                }
                                let is_target = target_dir_entries
                                    .iter()
                                    .any(|(idx, key)| *idx == entry_idx && key == rel_key);
                                let target = is_target.then_some((path, target_canon.as_deref()));
                                match replay_explicit_file_slot(
                                    slot,
                                    forced,
                                    target,
                                    &unforced_canon_counts,
                                    &mut shared_reads,
                                    &self.0.blobs,
                                    limits,
                                    self.0.refresh_primary_names,
                                    self.0.skip_explicit_cmap_preflight,
                                    self.0.reuse_paths,
                                    &mut seen,
                                    &mut descriptors,
                                    &mut blobs,
                                    &mut files,
                                    #[cfg(any(
                                        feature = "system-scan",
                                        all(
                                            feature = "platform-query",
                                            any(
                                                all(target_os = "linux", not(target_env = "ohos")),
                                                target_os = "freebsd",
                                                target_os = "android"
                                            )
                                        )
                                    ))]
                                    &mut file_stamps,
                                    &mut aliases,
                                    &mut kept_initial,
                                    &mut stats,
                                    control,
                                )? {
                                    ReplaySlotOutcome::Keep => {}
                                    ReplaySlotOutcome::DropMissing => {
                                        removed_missing_dir_keys.push(rel_key.clone());
                                    }
                                    ReplaySlotOutcome::RestartForOverlap(canon) => {
                                        restart_canons.insert(canon);
                                        aborted_early = true;
                                        restart_for_overlap = true;
                                        break;
                                    }
                                }
                            }
                            if restart_for_overlap {
                                break;
                            }
                            if !removed_missing_dir_keys.is_empty() {
                                for key in &removed_missing_dir_keys {
                                    entries.remove(key);
                                }
                                *entry_count =
                                    entry_count.saturating_sub(removed_missing_dir_keys.len());
                                stats.explicit_directory_entries = stats
                                    .explicit_directory_entries
                                    .saturating_sub(removed_missing_dir_keys.len());
                                for key in &removed_missing_dir_keys {
                                    let pruned = prune_removed_dirs(
                                        canonical_root.as_deref(),
                                        key,
                                        known_dirs,
                                        other_entry_names,
                                        |prefix| entries.keys().any(|k| k.starts_with(prefix)),
                                    );
                                    if pruned > 0 {
                                        *entry_count = entry_count.saturating_sub(pruned);
                                        stats.explicit_directory_entries =
                                            stats.explicit_directory_entries.saturating_sub(pruned);
                                    }
                                }
                            }
                            let dir_meta = directory_slot_metadata_bytes(
                                raw_root,
                                canonical_root.as_deref(),
                                known_dirs,
                                other_entry_names,
                            );
                            stats.metadata_bytes = stats.metadata_bytes.saturating_add(dir_meta);
                            check_limit(
                                ResourceKind::MetadataBytes,
                                stats.metadata_bytes,
                                limits.max_metadata_bytes,
                            )?;
                        }
                    }
                }
                Ok(())
            })();
            if let Err(err) = pass_result {
                if matches!(err, Error::Limit(_))
                    && let Some(base_sources) = base_explicit_sources.as_ref()
                {
                    // Before failing on a transient cumulative budget limit (such as `max_faces`
                    // or `max_bytes` caused by an untouched slot that will be superseded by an
                    // unshadowing backup sharing the same canonical path), run a pure in-memory
                    // dry-run over the unvisited tail starting from `(seen, descriptors)` so we
                    // distinguish genuinely unshadowing backups from still-shadowed unrelated
                    // duplicate registrations, and only promote overlaps that touch an already
                    // visited unforced canonical path (`0..=reached`).
                    let mut sim_seen = seen.clone();
                    let mut sim_descriptors = descriptors.clone();
                    let insert_slot_retained =
                        |slot: &ExplicitFileSlot,
                         sim_seen: &mut HashSet<ContentDigest>,
                         sim_descriptors: &mut HashSet<DescriptorDigest>| {
                            if let Some(d) = slot.digest {
                                sim_seen.insert(d);
                            }
                            for face in &slot.faces {
                                sim_descriptors.insert(Descriptor::of(face.metadata()).digest());
                            }
                        };
                    for (idx, entry) in base_sources.iter().enumerate() {
                        if idx < reached_entry_idx {
                            continue;
                        }
                        match entry {
                            ExplicitSourceEntry::Memory {
                                digest,
                                faces,
                                retained_blob,
                                ..
                            } => {
                                if !faces.is_empty() || retained_blob.is_some() {
                                    sim_seen.insert(*digest);
                                    for face in faces {
                                        sim_descriptors
                                            .insert(Descriptor::of(face.metadata()).digest());
                                    }
                                }
                            }
                            ExplicitSourceEntry::File(slot) => {
                                if !slot.present {
                                    continue;
                                }
                                let forced = forced_file_entries.contains(&idx);
                                if idx == reached_entry_idx {
                                    if !forced {
                                        insert_slot_retained(
                                            slot,
                                            &mut sim_seen,
                                            &mut sim_descriptors,
                                        );
                                    }
                                    continue;
                                }
                                if forced {
                                    insert_slot_retained(slot, &mut sim_seen, &mut sim_descriptors);
                                    continue;
                                }
                                let needs_reparse =
                                    slot.digest.is_none_or(|d| !sim_seen.contains(&d))
                                        && (slot.skipped_as_duplicate_digest
                                            || slot
                                                .shadowed_descriptors
                                                .iter()
                                                .any(|desc| !sim_descriptors.contains(desc)));
                                if needs_reparse {
                                    if slot.faces.is_empty()
                                        && let Some(canon) = unforced_file_canons.get(&idx)
                                        && visited_unforced_canons.contains(canon)
                                        && unforced_canon_counts.get(canon).copied().unwrap_or(0)
                                            > 1
                                    {
                                        restart_canons.insert(canon.clone());
                                    }
                                } else {
                                    insert_slot_retained(slot, &mut sim_seen, &mut sim_descriptors);
                                }
                            }
                            ExplicitSourceEntry::Directory { entries, .. } => {
                                if redirected_dir_sources[idx] {
                                    continue;
                                }
                                for (rel_key, slot) in entries {
                                    if idx == reached_entry_idx
                                        && let Some(rk) = reached_dir_key.as_ref()
                                    {
                                        if rel_key < rk {
                                            continue;
                                        }
                                        if rel_key == rk {
                                            let forced = forced_dir_entries
                                                .iter()
                                                .any(|(i, k)| *i == idx && k == rel_key);
                                            if slot.present && !forced {
                                                insert_slot_retained(
                                                    slot,
                                                    &mut sim_seen,
                                                    &mut sim_descriptors,
                                                );
                                            }
                                            continue;
                                        }
                                    }
                                    if !slot.present {
                                        continue;
                                    }
                                    let forced = forced_dir_entries
                                        .iter()
                                        .any(|(i, k)| *i == idx && k == rel_key);
                                    if forced {
                                        insert_slot_retained(
                                            slot,
                                            &mut sim_seen,
                                            &mut sim_descriptors,
                                        );
                                        continue;
                                    }
                                    let needs_reparse =
                                        slot.digest.is_none_or(|d| !sim_seen.contains(&d))
                                            && (slot.skipped_as_duplicate_digest
                                                || slot
                                                    .shadowed_descriptors
                                                    .iter()
                                                    .any(|desc| !sim_descriptors.contains(desc)));
                                    if needs_reparse {
                                        if slot.faces.is_empty()
                                            && visited_unforced_canons
                                                .contains(&slot.canonical_path)
                                            && unforced_canon_counts
                                                .get(&slot.canonical_path)
                                                .copied()
                                                .unwrap_or(0)
                                                > 1
                                        {
                                            restart_canons.insert(slot.canonical_path.clone());
                                        }
                                    } else {
                                        insert_slot_retained(
                                            slot,
                                            &mut sim_seen,
                                            &mut sim_descriptors,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if !restart_canons.is_empty() {
                        aborted_early = true;
                    } else {
                        return Err(err);
                    }
                } else {
                    return Err(err);
                }
            }
            for canon in shared_reads.keys() {
                restart_canons.insert(canon.clone());
            }
            if !restart_canons.is_empty()
                && let Some(base_sources) = base_explicit_sources.as_ref()
            {
                let mut newly_forced_files: Vec<(usize, PathBuf)> = Vec::new();
                let mut newly_forced_dirs: Vec<(usize, Vec<OsString>)> = Vec::new();
                for (idx, entry) in base_sources.iter().enumerate() {
                    control.check(Stage::Admission)?;
                    match entry {
                        ExplicitSourceEntry::Memory { .. } => {}
                        ExplicitSourceEntry::File(slot) => {
                            if slot.present && !forced_file_entries.contains(&idx) {
                                let current_canon = fs::canonicalize(&slot.raw_path).ok();
                                let matched = current_canon
                                    .as_ref()
                                    .filter(|c| restart_canons.contains(*c))
                                    .or_else(|| {
                                        unforced_file_canons
                                            .get(&idx)
                                            .filter(|c| restart_canons.contains(*c))
                                    });
                                if let Some(canon) = matched {
                                    newly_forced_files.push((idx, canon.clone()));
                                }
                            }
                        }
                        ExplicitSourceEntry::Directory { entries, .. } => {
                            if redirected_dir_sources[idx] {
                                continue;
                            }
                            for (rel_key, slot) in entries {
                                if slot.present
                                    && !forced_dir_entries
                                        .iter()
                                        .any(|(i, k)| *i == idx && k == rel_key)
                                    && restart_canons.contains(&slot.canonical_path)
                                {
                                    newly_forced_dirs.push((idx, rel_key.clone()));
                                }
                            }
                        }
                    }
                }
                if !newly_forced_files.is_empty() || !newly_forced_dirs.is_empty() {
                    for (idx, _) in &newly_forced_files {
                        forced_file_entries.insert(*idx);
                    }
                    for key in &newly_forced_dirs {
                        forced_dir_entries.insert(key.clone());
                    }
                    explicit_sources = base_sources.clone();
                    for &idx in &forced_file_entries {
                        if let ExplicitSourceEntry::File(slot) = &mut explicit_sources[idx] {
                            if let Ok(canon) = fs::canonicalize(&slot.raw_path) {
                                slot.canonical_path = canon;
                            } else if let Some(canon) = unforced_file_canons.get(&idx) {
                                slot.canonical_path = canon.clone();
                            }
                            slot.present = true;
                            slot.input_bytes = 0;
                            slot.digest = None;
                            slot.faces.clear();
                            slot.retained_blob = None;
                            slot.unretained_shadowed = true;
                            slot.skipped_as_duplicate_digest = false;
                            slot.shadowed_descriptors.clear();
                        }
                    }
                    for (idx, rel_key) in &forced_dir_entries {
                        if let ExplicitSourceEntry::Directory { entries, .. } =
                            &mut explicit_sources[*idx]
                            && let Some(slot) = entries.get_mut(rel_key)
                        {
                            slot.present = true;
                            slot.input_bytes = 0;
                            slot.digest = None;
                            slot.faces.clear();
                            slot.retained_blob = None;
                            slot.unretained_shadowed = true;
                            slot.skipped_as_duplicate_digest = false;
                            slot.shadowed_descriptors.clear();
                        }
                    }
                    continue;
                }
            }
            if aborted_early {
                // Never commit a partial explicit replay if paths changed concurrently after an
                // early overlap restart and no slots could be promoted to converge.
                return Err(source_changed(
                    path,
                    "explicit font path changed during replay convergence",
                ));
            }
            break;
        }
        stats.initial_faces = kept_initial.len();

        #[cfg(feature = "system-scan")]
        let mut reprobed_lazy_scanned = false;
        #[cfg(not(feature = "system-scan"))]
        let reprobed_lazy_scanned = false;

        #[cfg(feature = "system-scan")]
        let (kept_scanned, scan_roots, scanned_entries) = {
            let mut scan_roots = (*self.0.scan_roots).clone();
            let mut scanned_entries = (*self.0.scanned_entries).clone();
            let mut kept_scanned = Vec::new();
            if self.0.scan_fingerprint.is_some() || !scanned_entries.is_empty() {
                let mut scan_hashes = ScanHashes::default();
                for (&digest, blob) in &blobs {
                    scan_hashes.insert_full(digest, Some(blob.as_bytes().len() as u64));
                }
                if self.0.lazy_scan {
                    for blob in blobs.values() {
                        if let Some(probe) = crate::scan::compute_probe_digest_from_bytes(
                            blob.as_bytes(),
                            control,
                            Stage::Admission,
                        )? {
                            scan_hashes.probe.insert(probe);
                        }
                    }
                }

                // Pass 1: Reuse the upfront resolved canonical paths for every scan root, subtract
                // ALL redirecting roots' old entry counts upfront, AND pre-remove matching entries,
                // replaced-ancestor file slots, and vanished subtrees/dirs from non-redirected
                // roots so simultaneous redirects and deletions never depend on registration order.
                let mut current_scan_canon_roots: Vec<Option<PathBuf>> =
                    vec![None; scan_roots.len()];
                let mut redirected_scan_roots: Vec<bool> = vec![false; scan_roots.len()];
                for (root_idx, root) in scan_roots.iter().enumerate() {
                    let current_canon_root =
                        resolved_scan_canon_roots.get(root_idx).cloned().flatten();
                    if root.canonical != current_canon_root {
                        redirected_scan_roots[root_idx] = true;
                    }
                    current_scan_canon_roots[root_idx] = current_canon_root;
                }
                let any_scan_redirected =
                    redirected_scan_roots.iter().any(|&redirected| redirected);
                for (root_idx, root) in scan_roots.iter_mut().enumerate() {
                    control.check(Stage::Admission)?;
                    let current_canon_root = current_scan_canon_roots[root_idx].clone();
                    if redirected_scan_roots[root_idx] {
                        stats.system_directory_entries = stats
                            .system_directory_entries
                            .saturating_sub(root.entry_count);
                        scanned_entries.retain(|(r_idx, _), _| *r_idx != root_idx);
                        root.known_dirs.clear();
                        root.other_entry_names.clear();
                        root.canonical = current_canon_root;
                        root.entry_count = 0;
                    } else {
                        let canon_root = current_canon_root
                            .clone()
                            .or_else(|| root.canonical.clone());
                        let traverses_internal_symlink = file_exists
                            && canon_root
                                .as_deref()
                                .is_some_and(|r| path_traverses_symlink_inside_root(path, r));
                        let logical_rel = canon_root
                            .as_deref()
                            .and_then(|r| logical_rel_components_under_root(path, r));
                        let replaced_ancestors = logical_rel
                            .as_deref()
                            .map(|rel| replaced_ancestor_file_keys(canon_root.as_deref(), rel))
                            .unwrap_or_default();
                        let vanished_ancestor = logical_rel.as_deref().and_then(|rel| {
                            shallowest_vanished_ancestor(canon_root.as_deref(), rel)
                        });
                        let existing_keys: Vec<ScanEntryKey> = scanned_entries
                            .iter()
                            .filter(|((r_idx, rel_key), entry)| {
                                if *r_idx != root_idx {
                                    return false;
                                }
                                let prefix_match = logical_rel
                                    .as_ref()
                                    .is_some_and(|rel| rel_key.starts_with(rel));
                                let ancestor_replaced = replaced_ancestors.contains(rel_key);
                                let in_vanished_subtree = vanished_ancestor
                                    .as_deref()
                                    .is_some_and(|anc| rel_key.starts_with(anc));
                                if ancestor_replaced || in_vanished_subtree {
                                    true
                                } else if traverses_internal_symlink {
                                    prefix_match
                                } else {
                                    prefix_match
                                        || entry.canonical_path == path
                                        || target_canon
                                            .as_deref()
                                            .is_some_and(|target| entry.canonical_path == target)
                                }
                            })
                            .map(|(key, _)| key.clone())
                            .collect();
                        let mut removed_keys: HashSet<ScanEntryKey> = HashSet::new();
                        let rel_is_real_dir = logical_rel
                            .as_deref()
                            .is_some_and(|rel| is_existing_real_dir(canon_root.as_deref(), rel));
                        for key in existing_keys {
                            if scanned_entries.remove(&key).is_some() {
                                let became_dir = replaced_ancestors.contains(&key.1)
                                    || (rel_is_real_dir
                                        && logical_rel.as_deref() == Some(key.1.as_slice()));
                                if became_dir && root.known_dirs.insert(key.1.clone(), 0).is_none()
                                {
                                    continue;
                                }
                                if !became_dir
                                    && is_existing_skipped_entry(canon_root.as_deref(), &key.1)
                                    && root.other_entry_names.insert(key.1.clone())
                                {
                                    if key.1.len() > 1
                                        && let Some(parent_other) =
                                            root.known_dirs.get_mut(&key.1[..key.1.len() - 1])
                                    {
                                        *parent_other = parent_other.saturating_add(1);
                                    }
                                    continue;
                                }
                                removed_keys.insert(key);
                            }
                        }
                        for anc in &replaced_ancestors {
                            if root.other_entry_names.remove(anc) {
                                if anc.len() > 1
                                    && let Some(parent_other) =
                                        root.known_dirs.get_mut(&anc[..anc.len() - 1])
                                {
                                    *parent_other = parent_other.saturating_sub(1);
                                }
                                if root.known_dirs.insert(anc.clone(), 0).is_some() {
                                    removed_keys.insert((root_idx, anc.clone()));
                                }
                            }
                        }
                        if !file_exists
                            && let Some(rel) = logical_rel.as_ref()
                            && root.other_entry_names.remove(rel)
                        {
                            if rel.len() > 1
                                && let Some(parent_other) =
                                    root.known_dirs.get_mut(&rel[..rel.len() - 1])
                            {
                                *parent_other = parent_other.saturating_sub(1);
                            }
                            if !(rel_is_real_dir
                                && root.known_dirs.insert(rel.clone(), 0).is_none())
                            {
                                removed_keys.insert((root_idx, rel.clone()));
                            }
                        }
                        if !file_exists || any_scan_redirected || !removed_keys.is_empty() {
                            // Proactively drop shadowed scanned backups that have already vanished
                            // from disk (for example alongside a deleted subtree or cross-root
                            // redirect) before Pass 2 enforces cumulative system directory entry
                            // limits across redirects.
                            let mut vanished_backups = Vec::new();
                            for (key, entry) in scanned_entries.iter() {
                                if key.0 != root_idx {
                                    continue;
                                }
                                control.check(Stage::Admission)?;
                                if ((entry.published_faces.is_empty() && !entry.oversized)
                                    || !entry.shadowed_descriptors.is_empty())
                                    && fs::symlink_metadata(&entry.canonical_path).is_err_and(
                                        |err| err.kind() == std::io::ErrorKind::NotFound,
                                    )
                                {
                                    vanished_backups.push(key.clone());
                                }
                            }
                            for key in vanished_backups {
                                if scanned_entries.remove(&key).is_some() {
                                    removed_keys.insert(key);
                                }
                            }
                        }
                        root.entry_count = root.entry_count.saturating_sub(removed_keys.len());
                        stats.system_directory_entries = stats
                            .system_directory_entries
                            .saturating_sub(removed_keys.len());
                        for removed in &removed_keys {
                            let pruned = prune_removed_dirs(
                                canon_root.as_deref(),
                                &removed.1,
                                &mut root.known_dirs,
                                &mut root.other_entry_names,
                                |prefix| {
                                    scanned_entries
                                        .keys()
                                        .any(|(r, k)| *r == root_idx && k.starts_with(prefix))
                                },
                            );
                            root.entry_count = root.entry_count.saturating_sub(pruned);
                            stats.system_directory_entries =
                                stats.system_directory_entries.saturating_sub(pruned);
                        }
                        if vanished_ancestor.is_some()
                            && let Some(rel) = logical_rel.as_deref()
                        {
                            let pruned = prune_removed_dirs(
                                canon_root.as_deref(),
                                rel,
                                &mut root.known_dirs,
                                &mut root.other_entry_names,
                                |prefix| {
                                    scanned_entries
                                        .keys()
                                        .any(|(r, k)| *r == root_idx && k.starts_with(prefix))
                                },
                            );
                            root.entry_count = root.entry_count.saturating_sub(pruned);
                            stats.system_directory_entries =
                                stats.system_directory_entries.saturating_sub(pruned);
                        }
                        if let Some(rel) = logical_rel.as_deref()
                            && root.known_dirs.contains_key(rel)
                        {
                            let pruned = prune_dir_prefix(
                                canon_root.as_deref(),
                                rel,
                                &mut root.known_dirs,
                                &mut root.other_entry_names,
                                |prefix| {
                                    scanned_entries
                                        .keys()
                                        .any(|(r, k)| *r == root_idx && k.starts_with(prefix))
                                },
                            );
                            root.entry_count = root.entry_count.saturating_sub(pruned);
                            stats.system_directory_entries =
                                stats.system_directory_entries.saturating_sub(pruned);
                        }
                    }
                }

                // Pass 2: Re-walk redirected scan roots and apply incremental additions to
                // unchanged roots in registration order.
                let mut target_scan_keys: HashSet<ScanEntryKey> = HashSet::new();
                let mut redirected_scan_paths: HashSet<PathBuf> = redirected_explicit_paths;
                for (root_idx, root) in scan_roots.iter_mut().enumerate() {
                    control.check(Stage::Admission)?;
                    if redirected_scan_roots[root_idx] {
                        if let Some(new_canon_root) = current_scan_canon_roots[root_idx].as_ref() {
                            let before_entries = stats.system_directory_entries;
                            let mut walk = DirectoryWalk {
                                control,
                                stage: Stage::Discovery,
                                max_entries: limits.max_directory_entries,
                                max_depth: limits.max_directory_depth,
                                entries: before_entries,
                            };
                            walk.visit_canonical_root_with_dirs(
                                new_canon_root,
                                root.skip_unreadable,
                                |dir_path, other_entries, other_paths| {
                                    let rel =
                                        dir_path.strip_prefix(new_canon_root).map_err(|_| {
                                            source_changed(
                                                dir_path,
                                                "directory root changed during traversal",
                                            )
                                        })?;
                                    let rel_components: Vec<OsString> = rel
                                        .components()
                                        .map(|c| c.as_os_str().to_owned())
                                        .collect();
                                    if !rel_components.is_empty() {
                                        root.known_dirs.insert(rel_components, other_entries);
                                    }
                                    for other_path in other_paths {
                                        let other_rel = other_path
                                            .strip_prefix(new_canon_root)
                                            .map_err(|_| {
                                                source_changed(
                                                    other_path,
                                                    "directory root changed during traversal",
                                                )
                                            })?;
                                        let other_components: Vec<OsString> = other_rel
                                            .components()
                                            .map(|c| c.as_os_str().to_owned())
                                            .collect();
                                        if !other_components.is_empty() {
                                            root.other_entry_names.insert(other_components);
                                        }
                                    }
                                    Ok(())
                                },
                                |file_path| {
                                    let rel =
                                        file_path.strip_prefix(new_canon_root).map_err(|_| {
                                            source_changed(
                                                file_path,
                                                "directory root changed during traversal",
                                            )
                                        })?;
                                    let rel_components: Vec<OsString> = rel
                                        .components()
                                        .map(|c| c.as_os_str().to_owned())
                                        .collect();
                                    redirected_scan_paths.insert(file_path.to_path_buf());
                                    let scan_key = (root_idx, rel_components);
                                    scanned_entries.insert(
                                        scan_key.clone(),
                                        ScannedFileEntry {
                                            canonical_path: file_path.to_path_buf(),
                                            oversized: false,
                                            digest: None,
                                            digest_is_full: false,
                                            file_len: None,
                                            stamp: None,
                                            published_faces: Vec::new(),
                                            shadowed_descriptors: Vec::new(),
                                            skipped_as_duplicate_digest: false,
                                        },
                                    );
                                    target_scan_keys.insert(scan_key);
                                    Ok(())
                                },
                            )?;
                            root.entry_count = walk.entries.saturating_sub(before_entries);
                            stats.system_directory_entries = walk.entries;
                        }
                        continue;
                    }

                    let canon_root = current_scan_canon_roots[root_idx]
                        .clone()
                        .or_else(|| root.canonical.clone());

                    if let Some(canon_path) = dir_candidate.as_deref()
                        && let Some(rel_key) = matching_directory_key_for_root(
                            path,
                            canon_path,
                            &root.raw,
                            canon_root.as_deref(),
                            limits.max_directory_depth,
                            ResourceKind::SystemDirectoryDepth,
                            control,
                        )?
                    {
                        let scan_key = (root_idx, rel_key);
                        let (added_total, reclaimed_other) = claim_directory_entry_for_file(
                            &scan_key.1,
                            &mut root.known_dirs,
                            &mut root.other_entry_names,
                        );
                        root.entry_count = root
                            .entry_count
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        stats.system_directory_entries = stats
                            .system_directory_entries
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        check_limit(
                            ResourceKind::SystemDirectoryEntries,
                            stats.system_directory_entries,
                            limits.max_directory_entries,
                        )?;
                        scanned_entries.insert(
                            scan_key.clone(),
                            ScannedFileEntry {
                                canonical_path: canon_path.to_path_buf(),
                                oversized: false,
                                digest: None,
                                digest_is_full: false,
                                file_len: None,
                                stamp: None,
                                published_faces: Vec::new(),
                                shadowed_descriptors: Vec::new(),
                                skipped_as_duplicate_digest: false,
                            },
                        );
                        target_scan_keys.insert(scan_key);
                    } else if let Some(canon_path) = other_dir_candidate.as_deref()
                        && let Some(rel_key) = matching_directory_key_for_root(
                            path,
                            canon_path,
                            &root.raw,
                            canon_root.as_deref(),
                            limits.max_directory_depth,
                            ResourceKind::SystemDirectoryDepth,
                            control,
                        )?
                    {
                        let (added_total, reclaimed_other) = claim_directory_entry_for_other(
                            &rel_key,
                            &mut root.known_dirs,
                            &mut root.other_entry_names,
                        );
                        root.entry_count = root
                            .entry_count
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        stats.system_directory_entries = stats
                            .system_directory_entries
                            .saturating_sub(reclaimed_other)
                            .saturating_add(added_total);
                        check_limit(
                            ResourceKind::SystemDirectoryEntries,
                            stats.system_directory_entries,
                            limits.max_directory_entries,
                        )?;
                    }
                }

                // Force any existing scan entry whose canonical path is being refreshed by ANY
                // explicit source, redirected root, or overlapping scan root to re-probe through
                // the same shared `probed_targets` cache so two versions of one physical file can
                // never coexist regardless of root registration order.
                for canon in &refreshed_canon_paths {
                    redirected_scan_paths.insert(canon.clone());
                }
                for canon in shared_reads.keys() {
                    redirected_scan_paths.insert(canon.clone());
                }
                for key in &target_scan_keys {
                    if let Some(entry) = scanned_entries.get(key) {
                        redirected_scan_paths.insert(entry.canonical_path.clone());
                    }
                }
                if !redirected_scan_paths.is_empty() {
                    for (scan_key, entry) in &scanned_entries {
                        if redirected_scan_paths.contains(&entry.canonical_path) {
                            target_scan_keys.insert(scan_key.clone());
                        }
                    }
                }

                let mut probed_targets: HashMap<PathBuf, ProbedFileSummary> = HashMap::new();
                let mut removed_missing_keys: Vec<ScanEntryKey> = Vec::new();
                for (scan_key, entry) in &mut scanned_entries {
                    control.check(Stage::Admission)?;
                    if let Some(&summary) = probed_targets.get(&entry.canonical_path) {
                        crate::scan::apply_probed_file_summary(
                            entry,
                            summary,
                            self.0.lazy_scan,
                            limits,
                            &mut stats,
                            control,
                            Stage::Admission,
                        )?;
                        continue;
                    }
                    if target_scan_keys.contains(scan_key) {
                        if let Some(explicit_read) = shared_reads.get(&entry.canonical_path) {
                            let probed = crate::scan::scan_single_bytes_entry(
                                &entry.canonical_path,
                                &explicit_read.data,
                                explicit_read.stamp,
                                limits,
                                &mut stats,
                                &mut descriptors,
                                &mut scan_hashes,
                                self.0.refresh_primary_names,
                                self.0.lazy_scan,
                                kept_scanned.len(),
                                control,
                            )?;
                            probed_targets.insert(
                                entry.canonical_path.clone(),
                                ProbedFileSummary::from_entry(&probed),
                            );
                            kept_scanned.extend(probed.published_faces.iter().cloned());
                            *entry = probed;
                        } else if let Some(explicit_data) = files.get(&entry.canonical_path) {
                            let stamp = file_stamps
                                .get(&entry.canonical_path)
                                .copied()
                                .flatten()
                                .or_else(|| FileStamp::of(&entry.canonical_path));
                            let probed = crate::scan::scan_single_bytes_entry(
                                &entry.canonical_path,
                                explicit_data,
                                stamp,
                                limits,
                                &mut stats,
                                &mut descriptors,
                                &mut scan_hashes,
                                self.0.refresh_primary_names,
                                self.0.lazy_scan,
                                kept_scanned.len(),
                                control,
                            )?;
                            probed_targets.insert(
                                entry.canonical_path.clone(),
                                ProbedFileSummary::from_entry(&probed),
                            );
                            kept_scanned.extend(probed.published_faces.iter().cloned());
                            *entry = probed;
                        } else {
                            let probed = crate::scan::scan_single_file_entry(
                                &entry.canonical_path,
                                limits,
                                &mut stats,
                                &mut descriptors,
                                &mut scan_hashes,
                                self.0.refresh_primary_names,
                                self.0.lazy_scan,
                                kept_scanned.len(),
                                control,
                            )?;
                            probed_targets.insert(
                                entry.canonical_path.clone(),
                                ProbedFileSummary::from_entry(&probed),
                            );
                            if !probed.digest_is_full {
                                reprobed_lazy_scanned = true;
                            }
                            kept_scanned.extend(probed.published_faces.iter().cloned());
                            *entry = probed;
                        }
                        continue;
                    }

                    let needs_reprobe = !entry.oversized
                        && ((entry.skipped_as_duplicate_digest
                            && entry
                                .digest
                                .is_none_or(|d| !scan_hashes.contains(&d, entry.digest_is_full)))
                            || entry
                                .shadowed_descriptors
                                .iter()
                                .any(|desc| !descriptors.contains(desc)));
                    if needs_reprobe {
                        let saved_system_files = stats.system_files;
                        let reprobe =
                            if let Some(explicit_read) = shared_reads.get(&entry.canonical_path) {
                                crate::scan::scan_single_bytes_entry(
                                    &entry.canonical_path,
                                    &explicit_read.data,
                                    explicit_read.stamp,
                                    limits,
                                    &mut stats,
                                    &mut descriptors,
                                    &mut scan_hashes,
                                    self.0.refresh_primary_names,
                                    self.0.lazy_scan,
                                    kept_scanned.len(),
                                    control,
                                )
                            } else if let Some(explicit_data) = files.get(&entry.canonical_path) {
                                let stamp = file_stamps
                                    .get(&entry.canonical_path)
                                    .copied()
                                    .flatten()
                                    .or_else(|| FileStamp::of(&entry.canonical_path));
                                crate::scan::scan_single_bytes_entry(
                                    &entry.canonical_path,
                                    explicit_data,
                                    stamp,
                                    limits,
                                    &mut stats,
                                    &mut descriptors,
                                    &mut scan_hashes,
                                    self.0.refresh_primary_names,
                                    self.0.lazy_scan,
                                    kept_scanned.len(),
                                    control,
                                )
                            } else {
                                crate::scan::scan_single_file_entry(
                                    &entry.canonical_path,
                                    limits,
                                    &mut stats,
                                    &mut descriptors,
                                    &mut scan_hashes,
                                    self.0.refresh_primary_names,
                                    self.0.lazy_scan,
                                    kept_scanned.len(),
                                    control,
                                )
                            };
                        match reprobe {
                            Ok(probed) => {
                                probed_targets.insert(
                                    entry.canonical_path.clone(),
                                    ProbedFileSummary::from_entry(&probed),
                                );
                                kept_scanned.extend(probed.published_faces.iter().cloned());
                                *entry = probed;
                            }
                            Err(Error::Io { source, .. })
                                if source.kind() == std::io::ErrorKind::NotFound =>
                            {
                                stats.system_files = saved_system_files;
                                removed_missing_keys.push(scan_key.clone());
                            }
                            Err(error) => return Err(error),
                        }
                        continue;
                    }

                    stats.system_files = stats.system_files.saturating_add(1);
                    check_limit(
                        ResourceKind::SystemFiles,
                        stats.system_files,
                        limits.max_system_files,
                    )?;
                    if entry.oversized {
                        stats.skipped_oversized_files =
                            stats.skipped_oversized_files.saturating_add(1);
                        continue;
                    }
                    if let Some(digest_key) = entry.digest {
                        let inserted = if entry.digest_is_full {
                            scan_hashes.insert_full(digest_key, entry.file_len)
                        } else {
                            scan_hashes.probe.insert(digest_key)
                        };
                        if !inserted {
                            entry.skipped_as_duplicate_digest = true;
                            entry.published_faces.clear();
                            entry.shadowed_descriptors.clear();
                            continue;
                        }
                    }
                    if !entry.shadowed_descriptors.is_empty() {
                        stats.metadata_bytes = stats.metadata_bytes.saturating_add(
                            entry
                                .shadowed_descriptors
                                .len()
                                .saturating_mul(size_of::<DescriptorDigest>()),
                        );
                        check_limit(
                            ResourceKind::MetadataBytes,
                            stats.metadata_bytes,
                            limits.max_metadata_bytes,
                        )?;
                    }
                    let mut surviving = Vec::with_capacity(entry.published_faces.len());
                    let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
                    for face in std::mem::take(&mut entry.published_faces) {
                        control.check(Stage::Admission)?;
                        let desc = Descriptor::of(&face.metadata).digest();
                        if !descriptors.insert(desc) {
                            if !local_published.contains(&desc)
                                && !entry.shadowed_descriptors.contains(&desc)
                            {
                                stats.metadata_bytes = stats
                                    .metadata_bytes
                                    .saturating_add(size_of::<DescriptorDigest>());
                                check_limit(
                                    ResourceKind::MetadataBytes,
                                    stats.metadata_bytes,
                                    limits.max_metadata_bytes,
                                )?;
                                entry.shadowed_descriptors.push(desc);
                            }
                            continue;
                        }
                        check_limit(
                            ResourceKind::SystemFaces,
                            stats
                                .initial_faces
                                .saturating_add(kept_scanned.len())
                                .saturating_add(1),
                            limits.max_system_faces,
                        )?;
                        stats.system_cmap_bytes =
                            stats.system_cmap_bytes.saturating_add(face.cmap.len());
                        check_limit(
                            ResourceKind::SystemCmapBytes,
                            stats.system_cmap_bytes,
                            limits.max_system_cmap_bytes,
                        )?;
                        stats.metadata_bytes = stats
                            .metadata_bytes
                            .saturating_add(size_of::<FaceMetadata>())
                            .saturating_add(face.metadata.heap_bytes())
                            .saturating_add(face.extra_post_script_bytes());
                        check_limit(
                            ResourceKind::MetadataBytes,
                            stats.metadata_bytes,
                            limits.max_metadata_bytes,
                        )?;
                        local_published.insert(desc);
                        surviving.push(face.clone());
                        kept_scanned.push(face);
                    }
                    entry.published_faces = surviving;
                }
                for key in &removed_missing_keys {
                    scanned_entries.remove(key);
                    if let Some(root) = scan_roots.get_mut(key.0) {
                        root.entry_count = root.entry_count.saturating_sub(1);
                    }
                }
                stats.system_directory_entries = stats
                    .system_directory_entries
                    .saturating_sub(removed_missing_keys.len());
                // After removing deferred missing duplicate files, re-prune any ancestor/descendant
                // directories that are now empty and vanished on disk, then charge final scan-root
                // directory metadata in the same post-font-parsing order used by `SystemScanner::index`.
                for key in &removed_missing_keys {
                    if let Some(root) = scan_roots.get_mut(key.0) {
                        let pruned = prune_removed_dirs(
                            root.canonical.as_deref(),
                            &key.1,
                            &mut root.known_dirs,
                            &mut root.other_entry_names,
                            |prefix| {
                                scanned_entries
                                    .keys()
                                    .any(|(r, k)| *r == key.0 && k.starts_with(prefix))
                            },
                        );
                        if pruned > 0 {
                            root.entry_count = root.entry_count.saturating_sub(pruned);
                            stats.system_directory_entries =
                                stats.system_directory_entries.saturating_sub(pruned);
                        }
                    }
                }
                for root in &scan_roots {
                    stats.metadata_bytes =
                        stats
                            .metadata_bytes
                            .saturating_add(scan_root_metadata_bytes(
                                &root.raw,
                                root.canonical.as_deref(),
                                &root.known_dirs,
                                &root.other_entry_names,
                            ));
                    check_limit(
                        ResourceKind::MetadataBytes,
                        stats.metadata_bytes,
                        limits.max_metadata_bytes,
                    )?;
                }
                stats.scanned_faces = kept_scanned.len();
                check_limit(
                    ResourceKind::SystemFaces,
                    stats.initial_faces.saturating_add(stats.scanned_faces),
                    limits.max_system_faces,
                )?;
            }
            (kept_scanned, scan_roots, scanned_entries)
        };
        stats.system_scan_bytes = prev_system_scan_bytes.max(stats.system_scan_bytes);

        let mut initial_fingerprint = Sha256::new();
        for face in &kept_initial {
            initial_fingerprint.update(face.content_digest());
            initial_fingerprint.update(face.face_index().to_be_bytes());
        }
        let initial_digest: ContentDigest = initial_fingerprint.finalize().into();
        #[cfg(feature = "system-scan")]
        let scan_fingerprint = if self.0.scan_fingerprint.is_some() || !kept_scanned.is_empty() {
            let mut hasher = Sha256::new();
            for face in &kept_scanned {
                hasher.update(face.digest.fingerprint_digest());
                hasher.update(face.face_index.to_be_bytes());
            }
            Some(hasher.finalize().into())
        } else {
            None
        };
        #[cfg(not(feature = "system-scan"))]
        let scan_fingerprint = None;

        let mut combined = Sha256::new();
        combined.update(initial_digest);
        if let Some(scanned_digest) = scan_fingerprint {
            combined.update(scanned_digest);
        }
        let meta_before_indices = stats.metadata_bytes;
        let family_index = build_family_index(
            &kept_initial,
            #[cfg(feature = "system-scan")]
            &kept_scanned,
            &mut stats.metadata_bytes,
            self.0.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        let post_script_index = build_post_script_index(
            &kept_initial,
            #[cfg(feature = "system-scan")]
            &kept_scanned,
            &mut stats.metadata_bytes,
            self.0.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        let index_metadata_bytes = stats.metadata_bytes.saturating_sub(meta_before_indices);
        self.0.open_files.invalidate_path(path);
        control.check(Stage::Admission)?;
        Ok((
            Catalog(Arc::new(CatalogInner {
                limits: self.0.limits.clone(),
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
                primary_names: self.0.primary_names,
                refresh_primary_names: self.0.refresh_primary_names,
                skip_explicit_cmap_preflight: self.0.skip_explicit_cmap_preflight,
                retain_memory_sources: self.0.retain_memory_sources,
                reuse_paths: self.0.reuse_paths,
                explicit_sources,
                initial: kept_initial,
                blobs,
                files,
                #[cfg(all(
                    feature = "platform-query",
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                file_stamps,
                aliases,
                #[cfg(feature = "system-scan")]
                scanned: Arc::new(kept_scanned),
                #[cfg(feature = "system-scan")]
                lazy_scan: self.0.lazy_scan,
                #[cfg(feature = "system-scan")]
                scan_roots: Arc::new(scan_roots),
                #[cfg(feature = "system-scan")]
                scanned_entries: Arc::new(scanned_entries),
                family_index,
                post_script_index,
                index_metadata_bytes,
                #[cfg(feature = "platform-query")]
                platform: self.0.platform.clone(),
                open_files: Arc::clone(&self.0.open_files),
                initial_fingerprint: initial_digest,
                scan_fingerprint,
                fingerprint: combined.finalize().into(),
                stats,
            })),
            reprobed_lazy_scanned,
        ))
    }
}

/// A catalog-bound candidate that a host policy can pass to [`crate::FontRegistry::admit`].
/// Reading its metadata acquires no font bytes.
#[derive(Debug, Clone, Copy)]
pub struct CatalogFace<'a> {
    pub(crate) catalog: &'a Catalog,
    pub(crate) position: usize,
}

impl<'a> CatalogFace<'a> {
    pub fn initial_face(&self) -> Option<&'a ResolvedFace> {
        self.catalog.0.initial.get(self.position)
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(crate) fn scanned(&self) -> Option<&'a ScannedFace> {
        self.position
            .checked_sub(self.catalog.0.initial.len())
            .and_then(|position| self.catalog.0.scanned.get(position))
    }

    pub fn metadata(&self) -> &'a FaceMetadata {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return &face.metadata;
        }
        self.catalog.0.initial[self.position].metadata()
    }

    /// Returns the verified physical [`FaceKey`] for this catalog entry when its full-file SHA-256
    /// digest is known.
    ///
    /// Returns `None` for faces indexed with [`crate::SystemScanner::with_lazy_hashing`] until
    /// their first admission verifies the file and computes the full content digest. Once
    /// populated, the returned [`FaceKey`] never changes.
    pub fn face_key(&self) -> Option<FaceKey> {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return face.face_key();
        }
        Some(self.catalog.0.initial[self.position].face_key())
    }

    /// Zero-based collection face index of this catalog entry.
    pub fn face_index(&self) -> u32 {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return face.face_index;
        }
        self.catalog.0.initial[self.position].face_index()
    }

    /// Returns `true` when this face already carries a verified full-file SHA-256 content digest.
    ///
    /// Equivalent to `self.face_key().is_some()`. Returns `false` for faces indexed with
    /// [`crate::SystemScanner::with_lazy_hashing`] before their first admission.
    pub fn has_full_digest(&self) -> bool {
        self.face_key().is_some()
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) fn fingerprint_digest(&self) -> ContentDigest {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return face.digest.fingerprint_digest();
        }
        self.catalog.0.initial[self.position].content_digest()
    }

    pub fn provenance(&self) -> &'a FaceProvenance {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return &face.provenance;
        }
        self.catalog.0.initial[self.position].provenance()
    }

    /// Checks nominal scalar coverage without acquiring bytes from a discovered source.
    pub fn covers_scalar(&self, character: char) -> bool {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return face.covers_scalar(character);
        }
        crate::coverage::covers_scalar(&self.catalog.0.initial[self.position], character)
    }
}

/// Builds a catalog. System access is opt-in even when its features are enabled.
#[derive(Default)]
pub struct CatalogBuilder {
    sources: Vec<FontSource>,
    limits: FontLimits,
    primary_names: bool,
    skip_explicit_cmap_preflight: bool,
    retain_memory_sources: bool,
    #[cfg(feature = "system-scan")]
    scanner: Option<SystemScanner>,
    #[cfg(feature = "system-scan")]
    scan_cache: Option<Vec<u8>>,
    #[cfg(feature = "platform-query")]
    platform: Option<PlatformCatalog>,
}

impl CatalogBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(mut self, limits: FontLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_source(mut self, source: impl Into<FontSource>) -> Self {
        self.add_source(source);
        self
    }

    pub fn add_source(&mut self, source: impl Into<FontSource>) -> &mut Self {
        self.sources.push(source.into());
        self
    }

    /// Indexes the primary typographic or legacy family group of faces with a PostScript name.
    /// A system scan in this mode can index names before the outline and metrics are validated.
    pub fn with_primary_names(mut self) -> Self {
        self.primary_names = true;
        self
    }

    /// Controls cmap preflight on explicit inputs. Discovered faces keep their cmap ceilings.
    pub fn with_explicit_cmap_preflight(mut self, enabled: bool) -> Self {
        self.skip_explicit_cmap_preflight = !enabled;
        self
    }

    /// Retains explicit memory blobs even when every face in them is shadowed by an earlier input.
    pub fn with_retained_memory_sources(mut self) -> Self {
        self.retain_memory_sources = true;
        self
    }

    #[cfg(feature = "system-scan")]
    pub fn with_system_scanner(mut self, scanner: SystemScanner) -> Self {
        self.scanner = Some(scanner);
        self
    }

    /// Supplies a serialized scan index snapshot previously produced by
    /// [`Catalog::export_scan_cache`] to accelerate cold-start system scanning.
    #[cfg(feature = "system-scan")]
    pub fn with_scan_cache(mut self, bytes: Vec<u8>) -> Self {
        self.scan_cache = Some(bytes);
        self
    }

    #[cfg(feature = "platform-query")]
    pub fn with_platform(mut self, platform: PlatformCatalog) -> Self {
        self.platform = Some(platform);
        self
    }

    pub fn build(self, control: &dyn Checkpoint) -> Result<Catalog, Error> {
        self.build_with_sources(std::iter::empty::<FontSource>(), control)
    }

    /// Adds streaming sources after the configured sources, checking before each iterator item.
    pub fn build_with_sources(
        mut self,
        sources: impl IntoIterator<Item = impl Into<FontSource>>,
        control: &dyn Checkpoint,
    ) -> Result<Catalog, Error> {
        control.check(Stage::Admission)?;
        let sources = std::mem::take(&mut self.sources)
            .into_iter()
            .chain(sources.into_iter().map(Into::into));
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        let scan_cache = self.scan_cache.take();
        let mut loaded = Loader::new(&self, control);
        loaded.load_sources(sources)?;
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        let (scanned, scan_fingerprint, scan_roots, scanned_entries) =
            if let Some(mut scanner) = self.scanner.clone() {
                if !scanner.has_index_cache()
                    && let Some(cache_bytes) = scan_cache
                {
                    scanner = scanner.with_index_cache(cache_bytes);
                }
                let result = scanner.index(&mut loaded, control)?;
                (
                    result.faces,
                    Some(result.fingerprint),
                    result.scan_roots,
                    result.scanned_entries,
                )
            } else {
                (Vec::new(), None, Vec::new(), BTreeMap::new())
            };
        #[cfg(not(all(feature = "system-scan", not(target_family = "wasm"))))]
        let scan_fingerprint: Option<ContentDigest> = None;
        #[cfg(all(feature = "system-scan", target_family = "wasm"))]
        if self.scanner.is_some() {
            return Err(Error::FilesystemUnavailable);
        }
        let initial_fingerprint = loaded.fingerprint.finalize().into();
        let mut combined = Sha256::new();
        combined.update(initial_fingerprint);
        if let Some(scanned) = scan_fingerprint {
            combined.update(scanned);
        }
        let meta_before_indices = loaded.stats.metadata_bytes;
        let family_index = build_family_index(
            &loaded.faces,
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            &scanned,
            &mut loaded.stats.metadata_bytes,
            self.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        let post_script_index = build_post_script_index(
            &loaded.faces,
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            &scanned,
            &mut loaded.stats.metadata_bytes,
            self.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        let index_metadata_bytes = loaded
            .stats
            .metadata_bytes
            .saturating_sub(meta_before_indices);
        control.check(Stage::Admission)?;
        let catalog = CatalogInner {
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
            primary_names: loaded.primary_names,
            refresh_primary_names: loaded.primary_names,
            skip_explicit_cmap_preflight: loaded.skip_explicit_cmap_preflight,
            retain_memory_sources: loaded.retain_memory_sources,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            reuse_paths: loaded.reuse_paths,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            explicit_sources: loaded.explicit_sources,
            initial: loaded.faces,
            blobs: loaded.blobs,
            #[cfg(any(
                all(feature = "fs", not(target_family = "wasm")),
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            files: loaded.files,
            #[cfg(all(
                feature = "fs",
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            file_stamps: loaded.file_stamps,
            #[cfg(any(
                all(feature = "fs", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            aliases: {
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                {
                    loaded.aliases
                }
                #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
                {
                    HashMap::new()
                }
            },
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            scanned: Arc::new(scanned),
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            lazy_scan: self
                .scanner
                .as_ref()
                .is_some_and(SystemScanner::lazy_hashing),
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            scan_roots: Arc::new(scan_roots),
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            scanned_entries: Arc::new(scanned_entries),
            family_index,
            post_script_index,
            index_metadata_bytes,
            stats: loaded.stats,
            #[cfg(feature = "platform-query")]
            platform: self.platform,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            open_files: Arc::new(crate::io_pool::OpenFilePool::new()),
            initial_fingerprint,
            scan_fingerprint,
            fingerprint: combined.finalize().into(),
            limits: self.limits,
        };
        Ok(Catalog(Arc::new(catalog)))
    }
}

struct BytesLoadOutcome {
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    hash: ContentDigest,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    byte_len: usize,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    published_faces: Vec<ResolvedFace>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    retained_blob: Option<FontData>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    skipped_as_duplicate_digest: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    shadowed_descriptors: Vec<DescriptorDigest>,
}

pub(crate) struct Loader<'a> {
    pub(crate) limits: &'a FontLimits,
    pub(crate) stats: CatalogStats,
    pub(crate) descriptors: HashSet<DescriptorDigest>,
    pub(crate) blobs: HashMap<ContentDigest, FontData>,
    seen: HashSet<ContentDigest>,
    seen_dropped_memory: HashSet<ContentDigest>,
    pub(crate) primary_names: bool,
    skip_explicit_cmap_preflight: bool,
    retain_memory_sources: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    explicit_sources: Vec<ExplicitSourceEntry>,
    control: &'a dyn Checkpoint,
    fingerprint: Sha256,
    faces: Vec<ResolvedFace>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    reuse_paths: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) files: HashMap<PathBuf, FontData>,
    #[cfg(all(
        feature = "fs",
        any(
            feature = "system-scan",
            all(
                feature = "platform-query",
                any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            )
        ),
        not(target_family = "wasm")
    ))]
    pub(crate) file_stamps: HashMap<PathBuf, Option<FileStamp>>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    file_digests: HashMap<PathBuf, ContentDigest>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    aliases: HashMap<PathBuf, PathBuf>,
}

impl<'a> Loader<'a> {
    fn new(builder: &'a CatalogBuilder, control: &'a dyn Checkpoint) -> Self {
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let reuse_paths = builder.retain_memory_sources;
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        let reuse_paths = reuse_paths || builder.scanner.is_some();
        #[cfg(all(feature = "platform-query", not(target_family = "wasm")))]
        let reuse_paths = reuse_paths || builder.platform.is_some();
        Self {
            limits: &builder.limits,
            control,
            primary_names: builder.primary_names,
            skip_explicit_cmap_preflight: builder.skip_explicit_cmap_preflight,
            retain_memory_sources: builder.retain_memory_sources,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            explicit_sources: Vec::new(),
            stats: CatalogStats::default(),
            descriptors: HashSet::new(),
            blobs: HashMap::new(),
            seen: HashSet::new(),
            seen_dropped_memory: HashSet::new(),
            fingerprint: Sha256::new(),
            faces: Vec::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            reuse_paths,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            files: HashMap::new(),
            #[cfg(all(
                feature = "fs",
                any(
                    feature = "system-scan",
                    all(
                        feature = "platform-query",
                        any(
                            all(target_os = "linux", not(target_env = "ohos")),
                            target_os = "freebsd",
                            target_os = "android"
                        )
                    )
                ),
                not(target_family = "wasm")
            ))]
            file_stamps: HashMap::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            file_digests: HashMap::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            aliases: HashMap::new(),
        }
    }

    fn from_existing(catalog: &'a Catalog, control: &'a dyn Checkpoint) -> Self {
        let mut stats = catalog.0.stats;
        stats.metadata_bytes = stats
            .metadata_bytes
            .saturating_sub(catalog.0.index_metadata_bytes);
        let mut fingerprint = Sha256::new();
        let mut descriptors = HashSet::with_capacity(catalog.0.initial.len());
        for face in &catalog.0.initial {
            descriptors.insert(Descriptor::of(face.metadata()).digest());
            fingerprint.update(face.content_digest());
            fingerprint.update(face.face_index().to_be_bytes());
        }
        let seen: HashSet<ContentDigest> = catalog.0.blobs.keys().copied().collect();
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let file_digests: HashMap<PathBuf, ContentDigest> = catalog
            .0
            .files
            .iter()
            .map(|(path, data)| (path.clone(), data.content_digest()))
            .collect();
        Self {
            limits: &catalog.0.limits,
            control,
            primary_names: catalog.0.refresh_primary_names,
            skip_explicit_cmap_preflight: catalog.0.skip_explicit_cmap_preflight,
            retain_memory_sources: catalog.0.retain_memory_sources,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            explicit_sources: catalog.0.explicit_sources.clone(),
            stats,
            descriptors,
            blobs: catalog.0.blobs.clone(),
            seen,
            seen_dropped_memory: HashSet::new(),
            fingerprint,
            faces: catalog.0.initial.clone(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            reuse_paths: catalog.0.reuse_paths,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            files: catalog.0.files.clone(),
            #[cfg(all(
                feature = "fs",
                any(
                    feature = "system-scan",
                    all(
                        feature = "platform-query",
                        any(
                            all(target_os = "linux", not(target_env = "ohos")),
                            target_os = "freebsd",
                            target_os = "android"
                        )
                    )
                ),
                not(target_family = "wasm")
            ))]
            file_stamps: {
                #[cfg(all(
                    feature = "platform-query",
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                ))]
                {
                    catalog.0.file_stamps.clone()
                }
                #[cfg(not(all(
                    feature = "platform-query",
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )))]
                {
                    HashMap::new()
                }
            },
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            file_digests,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            aliases: catalog.0.aliases.clone(),
        }
    }

    fn load_sources(&mut self, mut sources: impl Iterator<Item = FontSource>) -> Result<(), Error> {
        let control = self.control;
        loop {
            control.check(Stage::Admission)?;
            let Some(source) = sources.next() else { break };
            match source {
                FontSource::Bytes(bytes) => {
                    self.begin_source()?;
                    let outcome = self.bytes(bytes, FaceProvenance::Memory)?;
                    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                    self.explicit_sources.push(ExplicitSourceEntry::Memory {
                        digest: outcome.hash,
                        byte_len: outcome.byte_len,
                        faces: outcome.published_faces,
                        retained_blob: outcome.retained_blob,
                        shadowed_descriptors: outcome.shadowed_descriptors,
                    });
                    #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
                    let _ = outcome;
                }
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                FontSource::File(path) => {
                    let slot = self.file_slot(&path, false)?;
                    self.explicit_sources.push(ExplicitSourceEntry::File(slot));
                }
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                FontSource::Directory(path) => {
                    control.check(Stage::Admission)?;
                    let canon_root =
                        fs::canonicalize(&path).map_err(|error| io_error(&path, error))?;
                    let header_meta = directory_slot_metadata_bytes(
                        &path,
                        Some(canon_root.as_path()),
                        &BTreeMap::new(),
                        &BTreeSet::new(),
                    );
                    self.stats.metadata_bytes =
                        self.stats.metadata_bytes.saturating_add(header_meta);
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes,
                        self.limits.max_metadata_bytes,
                    )?;
                    let before_entries = self.stats.explicit_directory_entries;
                    let mut walk = DirectoryWalk {
                        control,
                        stage: Stage::Admission,
                        max_entries: self.limits.max_directory_entries,
                        max_depth: self.limits.max_directory_depth,
                        entries: before_entries,
                    };
                    let mut dir_entries: BTreeMap<Vec<OsString>, ExplicitFileSlot> =
                        BTreeMap::new();
                    let mut known_dirs: BTreeMap<Vec<OsString>, usize> = BTreeMap::new();
                    let mut other_entry_names: BTreeSet<Vec<OsString>> = BTreeSet::new();
                    let mut dirs_meta_bytes = 0usize;
                    let max_metadata_bytes = self.limits.max_metadata_bytes;
                    walk.visit_canonical_root_with_dirs(
                        &canon_root,
                        false,
                        |dir_path, other_entries, other_paths| {
                            let rel = dir_path.strip_prefix(&canon_root).map_err(|_| {
                                source_changed(dir_path, "directory root changed during traversal")
                            })?;
                            let rel_components: Vec<OsString> =
                                rel.components().map(|c| c.as_os_str().to_owned()).collect();
                            if !rel_components.is_empty()
                                && known_dirs
                                    .insert(rel_components.clone(), other_entries)
                                    .is_none()
                            {
                                dirs_meta_bytes = dirs_meta_bytes
                                    .saturating_add(dir_components_metadata_bytes(&rel_components));
                                check_limit(
                                    ResourceKind::MetadataBytes,
                                    dirs_meta_bytes,
                                    max_metadata_bytes,
                                )?;
                            }
                            for other_path in other_paths {
                                let other_rel =
                                    other_path.strip_prefix(&canon_root).map_err(|_| {
                                        source_changed(
                                            other_path,
                                            "directory root changed during traversal",
                                        )
                                    })?;
                                let other_components: Vec<OsString> = other_rel
                                    .components()
                                    .map(|c| c.as_os_str().to_owned())
                                    .collect();
                                if !other_components.is_empty()
                                    && other_entry_names.insert(other_components.clone())
                                {
                                    dirs_meta_bytes = dirs_meta_bytes.saturating_add(
                                        dir_components_metadata_bytes(&other_components),
                                    );
                                    check_limit(
                                        ResourceKind::MetadataBytes,
                                        dirs_meta_bytes,
                                        max_metadata_bytes,
                                    )?;
                                }
                            }
                            Ok(())
                        },
                        |file_path| {
                            let rel = file_path.strip_prefix(&canon_root).map_err(|_| {
                                source_changed(file_path, "directory root changed during traversal")
                            })?;
                            let rel_components: Vec<OsString> =
                                rel.components().map(|c| c.as_os_str().to_owned()).collect();
                            let slot = self.file_slot(file_path, true)?;
                            dir_entries.insert(rel_components, slot);
                            Ok(())
                        },
                    )?;
                    self.stats.metadata_bytes =
                        self.stats.metadata_bytes.saturating_add(dirs_meta_bytes);
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes,
                        max_metadata_bytes,
                    )?;
                    let entry_count = walk.entries.saturating_sub(before_entries);
                    self.stats.explicit_directory_entries = walk.entries;
                    self.explicit_sources.push(ExplicitSourceEntry::Directory {
                        raw_root: path,
                        canonical_root: Some(canon_root),
                        entries: dir_entries,
                        known_dirs,
                        other_entry_names,
                        entry_count,
                    });
                }
                #[cfg(all(feature = "fs", target_family = "wasm"))]
                FontSource::File(_) | FontSource::Directory(_) => {
                    return Err(Error::FilesystemUnavailable);
                }
            }
        }
        Ok(())
    }

    fn begin_source(&mut self) -> Result<(), Error> {
        self.control.check(Stage::Admission)?;
        self.stats.input_files = self.stats.input_files.saturating_add(1);
        check_limit(
            ResourceKind::Files,
            self.stats.input_files,
            self.limits.max_files,
        )
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    fn file_slot(&mut self, path: &Path, discovered: bool) -> Result<ExplicitFileSlot, Error> {
        self.control.check(Stage::Admission)?;
        if discovered {
            verify_font_file(path, self.control, Stage::Admission)?;
        } else {
            let metadata = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
            if !metadata.is_file() {
                return Err(source_error(path, "expected a regular file, not a symlink"));
            }
        }
        // Pin canonical path BEFORE opening and verify opened file identity + post-read canonical
        // target so retargeting a parent symlink during `Stage::Admission` checkpoints can never
        // bind bytes read from A onto canonical path B.
        let key_before = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
        self.begin_source()?;
        let (mut file, len) = open_font_file(path)?;
        let stamp_opened = FileStamp::of_file(&file);
        if stamp_opened.is_none() || FileStamp::of(&key_before) != stamp_opened {
            return Err(source_changed(
                path,
                "explicit font path or contents changed during open",
            ));
        }
        let mut bytes = Vec::new();
        read_bounded_file(
            path,
            &mut file,
            len,
            FontByteBudget::new(
                ResourceKind::FontBytes,
                self.stats.input_bytes,
                self.limits.max_bytes,
            ),
            self.control,
            Stage::Admission,
            &mut bytes,
        )?;
        let key = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
        if key != key_before
            || FileStamp::of_file(&file) != stamp_opened
            || FileStamp::of(&key) != stamp_opened
        {
            return Err(source_changed(
                path,
                "explicit font path or contents changed during read",
            ));
        }
        let file_len = bytes.len();
        let outcome = self.bytes(bytes, FaceProvenance::File(path.to_owned()))?;
        let hash = outcome.hash;
        if self.aliases.get(path).is_some_and(|first| first != &key)
            || self
                .file_digests
                .get(&key)
                .is_some_and(|first| first != &hash)
        {
            return Err(source_changed(path, "explicit font changed between reads"));
        }
        self.aliases.insert(path.to_owned(), key.clone());
        self.file_digests.insert(key.clone(), hash);
        let retained_blob = if self.reuse_paths {
            self.blobs.get(&hash).cloned()
        } else {
            outcome.retained_blob
        };
        if self.reuse_paths
            && let Some(data) = &retained_blob
        {
            self.files.insert(key.clone(), data.clone());
            #[cfg(any(
                feature = "system-scan",
                all(
                    feature = "platform-query",
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            self.file_stamps.insert(key.clone(), stamp_opened);
        }
        Ok(ExplicitFileSlot {
            raw_path: path.to_owned(),
            canonical_path: key,
            discovered,
            present: true,
            owns_canonical_path: true,
            input_bytes: file_len,
            digest: Some(hash),
            stamp: stamp_opened,
            faces: outcome.published_faces,
            unretained_shadowed: retained_blob.is_none(),
            skipped_as_duplicate_digest: outcome.skipped_as_duplicate_digest,
            retained_blob,
            shadowed_descriptors: outcome.shadowed_descriptors,
        })
    }

    fn bytes(
        &mut self,
        bytes: Vec<u8>,
        provenance: FaceProvenance,
    ) -> Result<BytesLoadOutcome, Error> {
        self.control.check(Stage::Admission)?;
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let byte_len = bytes.len();
        let total = self.stats.input_bytes.saturating_add(bytes.len());
        check_limit(ResourceKind::FontBytes, total, self.limits.max_bytes)?;
        self.stats.input_bytes = total;
        let hash = digest(&bytes, self.control, Stage::Admission)?;
        let is_memory = matches!(provenance, FaceProvenance::Memory);
        if self.seen.contains(&hash) || (is_memory && self.seen_dropped_memory.contains(&hash)) {
            return Ok(BytesLoadOutcome {
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                hash,
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                byte_len,
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                published_faces: Vec::new(),
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                retained_blob: if self.retain_memory_sources && is_memory {
                    self.blobs.get(&hash).cloned()
                } else {
                    None
                },
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                skipped_as_duplicate_digest: true,
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                shadowed_descriptors: Vec::new(),
            });
        }
        let count = face_count(&bytes);
        // Check single-collection declared cardinality before iterating, and enforce the
        // cumulative `max_faces` ceiling per deduplicated face published below.
        check_limit(
            ResourceKind::FontFaces,
            count as usize,
            self.limits.max_faces,
        )?;
        let input_number = self.stats.input_files;
        let invalid = |message| Error::InvalidFont {
            path: Some(provenance.path().map_or_else(
                || format!("<memory-font-{input_number}>").into(),
                std::path::Path::to_owned,
            )),
            message,
        };
        if bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2") {
            return Err(invalid(
                "WOFF/WOFF2 web font detected. Supply a TTF or OTF version of the same font for native rendering.".into(),
            ));
        }
        let initial_count = self.faces.len();
        let retain_source = self.retain_memory_sources;
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let retain_source =
            retain_source || (self.reuse_paths && matches!(provenance, FaceProvenance::File(_)));
        // Reuse any already-interned FontData for identical bytes so physical storage is shared.
        let data = self
            .blobs
            .get(&hash)
            .cloned()
            .unwrap_or_else(|| FontData::new(bytes, hash));
        let mut usable = false;
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let mut shadowed_descriptors = Vec::new();
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
        for index in 0..count {
            self.control.check(Stage::Admission)?;
            let parsed = crate::sfnt::ParsedFace::parse(data.as_bytes(), index)
                .map_err(|error| invalid(format!("invalid OpenType face {index}: {error}")))?;
            if !self.skip_explicit_cmap_preflight {
                checked_cmap_bytes(
                    cmap_table(&parsed),
                    self.control,
                    Stage::Admission,
                    0,
                    self.limits,
                )?;
            }
            let Some(raw_face) = parsed.raw_face() else {
                continue;
            };
            let Some(metadata) = self.metadata(raw_face, Some(&parsed), Stage::Admission)? else {
                continue;
            };
            usable = true;
            let desc = Descriptor::of(&metadata).digest();
            if self.descriptors.insert(desc) {
                check_limit(
                    ResourceKind::FontFaces,
                    self.faces.len().saturating_add(1),
                    self.limits.max_faces,
                )?;
                self.stats.metadata_bytes += size_of::<FaceMetadata>() + metadata.heap_bytes();
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                local_published.insert(desc);
                self.faces.push(ResolvedFace::new(
                    data.clone(),
                    index,
                    Arc::new(metadata),
                    provenance.clone(),
                ));
                self.fingerprint.update(hash);
                self.fingerprint.update(index.to_be_bytes());
            } else {
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                if !local_published.contains(&desc) && !shadowed_descriptors.contains(&desc) {
                    let overhead = shadowed_descriptors
                        .len()
                        .saturating_add(1)
                        .saturating_mul(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes.saturating_add(overhead),
                        self.limits.max_metadata_bytes,
                    )?;
                    shadowed_descriptors.push(desc);
                }
            }
        }
        if !usable {
            return Err(invalid("no usable OpenType font faces".into()));
        }
        self.stats.initial_faces = self.faces.len();
        let retained = retain_source || self.faces.len() != initial_count;
        if is_memory && !retained {
            self.seen_dropped_memory.insert(hash);
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            shadowed_descriptors.clear();
        } else {
            self.seen.insert(hash);
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            if !shadowed_descriptors.is_empty() {
                self.stats.metadata_bytes = self.stats.metadata_bytes.saturating_add(
                    shadowed_descriptors
                        .len()
                        .saturating_mul(size_of::<DescriptorDigest>()),
                );
                check_limit(
                    ResourceKind::MetadataBytes,
                    self.stats.metadata_bytes,
                    self.limits.max_metadata_bytes,
                )?;
            }
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let mut retained_blob = None;
        if retained {
            let shared = match self.blobs.entry(hash) {
                Entry::Occupied(entry) => entry.get().clone(),
                Entry::Vacant(entry) => {
                    self.stats.initial_resident_bytes += data.as_bytes().len();
                    entry.insert(data).clone()
                }
            };
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            {
                retained_blob = Some(shared);
            }
            #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
            let _ = shared;
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let published_faces = self.faces[initial_count..].to_vec();
        Ok(BytesLoadOutcome {
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            hash,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            byte_len,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            published_faces,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            retained_blob,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            skipped_as_duplicate_digest: false,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            shadowed_descriptors,
        })
    }

    pub(crate) fn metadata(
        &self,
        raw: &crate::sfnt::RawFace<'_>,
        face: Option<&crate::sfnt::ParsedFace<'_>>,
        stage: Stage,
    ) -> Result<Option<FaceMetadata>, Error> {
        let used = self.stats.metadata_bytes;
        let limit = self.limits.max_metadata_bytes;
        if self.primary_names {
            FaceMetadata::parse_primary(raw, face, used, limit, self.control, stage)
        } else if let Some(face) = face {
            FaceMetadata::parse(face, used, limit, self.control, stage)
        } else {
            Ok(None)
        }
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn canonicalize_or_parent(path: &std::path::Path) -> Option<std::path::PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let name = path.file_name()?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => std::path::Path::new("."),
    };
    Some(std::fs::canonicalize(parent).ok()?.join(name))
}

pub(crate) fn face_count(bytes: &[u8]) -> u32 {
    crate::sfnt::fonts_in_collection(bytes).unwrap_or(1)
}

pub(crate) fn cmap_table<'a>(face: &crate::sfnt::ParsedFace<'a>) -> &'a [u8] {
    face.cmap_bytes().unwrap_or_default()
}

fn build_family_index(
    initial: &[ResolvedFace],
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))] scanned: &[ScannedFace],
    metadata_bytes: &mut usize,
    limit: usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<HashMap<UniCase<String>, Vec<usize>>, Error> {
    let mut index: HashMap<UniCase<String>, Vec<usize>> = HashMap::new();
    let mut used = *metadata_bytes;
    let mut insert = |position: usize, metadata: &FaceMetadata| -> Result<(), Error> {
        control.check(stage)?;
        for family in &metadata.families {
            if family.name.is_empty() {
                continue;
            }
            let key = UniCase::new(family.name.clone());
            let is_new = !index.contains_key(&key);
            let mut added = if is_new {
                size_of::<UniCase<String>>()
                    .saturating_add(size_of::<Vec<usize>>())
                    .saturating_add(family.name.len())
            } else {
                0
            };
            let push_pos = index
                .get(&key)
                .is_none_or(|positions| positions.last().copied() != Some(position));
            if push_pos {
                added = added.saturating_add(size_of::<usize>());
            }
            if added > 0 {
                used = used.saturating_add(added);
                check_limit(ResourceKind::MetadataBytes, used, limit)?;
            }
            let positions = index.entry(key).or_default();
            if push_pos {
                positions.push(position);
            }
        }
        Ok(())
    };
    for (position, face) in initial.iter().enumerate() {
        insert(position, face.metadata())?;
    }
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    {
        let base = initial.len();
        for (offset, face) in scanned.iter().enumerate() {
            insert(base + offset, &face.metadata)?;
        }
    }
    *metadata_bytes = used;
    Ok(index)
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[allow(clippy::too_many_arguments)]
fn parse_explicit_blob_into_catalog(
    data: &FontData,
    provenance: &FaceProvenance,
    input_number: usize,
    limits: &FontLimits,
    primary_names: bool,
    skip_explicit_cmap_preflight: bool,
    descriptors: &mut HashSet<DescriptorDigest>,
    kept_initial: &mut Vec<ResolvedFace>,
    stats: &mut CatalogStats,
    control: &dyn Checkpoint,
) -> Result<(Vec<ResolvedFace>, Vec<DescriptorDigest>), Error> {
    let bytes = data.as_bytes();
    let count = face_count(bytes);
    check_limit(ResourceKind::FontFaces, count as usize, limits.max_faces)?;
    let invalid = |message| Error::InvalidFont {
        path: Some(provenance.path().map_or_else(
            || format!("<memory-font-{input_number}>").into(),
            Path::to_owned,
        )),
        message,
    };
    if bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2") {
        return Err(invalid(
            "WOFF/WOFF2 web font detected. Supply a TTF or OTF version of the same font for native rendering.".into(),
        ));
    }
    let mut usable = false;
    let mut published = Vec::new();
    let mut shadowed_descriptors = Vec::new();
    let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
    for index in 0..count {
        control.check(Stage::Admission)?;
        let parsed = crate::sfnt::ParsedFace::parse(bytes, index)
            .map_err(|error| invalid(format!("invalid OpenType face {index}: {error}")))?;
        if !skip_explicit_cmap_preflight {
            checked_cmap_bytes(cmap_table(&parsed), control, Stage::Admission, 0, limits)?;
        }
        let metadata = if primary_names {
            let Some(raw_face) = parsed.raw_face() else {
                continue;
            };
            FaceMetadata::parse_primary(
                raw_face,
                Some(&parsed),
                stats.metadata_bytes,
                limits.max_metadata_bytes,
                control,
                Stage::Admission,
            )?
        } else {
            FaceMetadata::parse(
                &parsed,
                stats.metadata_bytes,
                limits.max_metadata_bytes,
                control,
                Stage::Admission,
            )?
        };
        let Some(meta) = metadata else {
            continue;
        };
        usable = true;
        let desc = Descriptor::of(&meta).digest();
        if descriptors.insert(desc) {
            check_limit(
                ResourceKind::FontFaces,
                kept_initial.len().saturating_add(1),
                limits.max_faces,
            )?;
            stats.metadata_bytes = stats
                .metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(meta.heap_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            local_published.insert(desc);
            let face = ResolvedFace::new(data.clone(), index, Arc::new(meta), provenance.clone());
            published.push(face.clone());
            kept_initial.push(face);
        } else if !local_published.contains(&desc) && !shadowed_descriptors.contains(&desc) {
            let overhead = shadowed_descriptors
                .len()
                .saturating_add(1)
                .saturating_mul(size_of::<DescriptorDigest>());
            check_limit(
                ResourceKind::MetadataBytes,
                stats.metadata_bytes.saturating_add(overhead),
                limits.max_metadata_bytes,
            )?;
            shadowed_descriptors.push(desc);
        }
    }
    if !usable {
        return Err(invalid("no usable OpenType font faces".into()));
    }
    Ok((published, shadowed_descriptors))
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[derive(Clone)]
struct ExplicitFileRead {
    canonical: PathBuf,
    data: FontData,
    stamp: Option<FileStamp>,
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn read_explicit_file_bytes(
    path: &Path,
    verify_regular: bool,
    verify_ancestors: bool,
    used_bytes: usize,
    existing_blobs: &HashMap<ContentDigest, FontData>,
    limits: &FontLimits,
    control: &dyn Checkpoint,
) -> Result<ExplicitFileRead, Error> {
    control.check(Stage::Admission)?;
    if verify_ancestors {
        verify_font_file(path, control, Stage::Admission)?;
    } else if verify_regular {
        let metadata = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
        if !metadata.is_file() {
            return Err(source_error(path, "expected a regular file, not a symlink"));
        }
    }
    let canonical_before = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
    let (mut file, len) = open_font_file(path)?;
    let stamp = FileStamp::of_file(&file);
    if stamp.is_none() || FileStamp::of(&canonical_before) != stamp {
        return Err(source_changed(
            path,
            "explicit font path or contents changed during open",
        ));
    }
    let mut bytes = Vec::new();
    read_bounded_file(
        path,
        &mut file,
        len,
        FontByteBudget::new(ResourceKind::FontBytes, used_bytes, limits.max_bytes),
        control,
        Stage::Admission,
        &mut bytes,
    )?;
    let canonical = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
    if canonical != canonical_before
        || FileStamp::of_file(&file) != stamp
        || FileStamp::of(&canonical) != stamp
    {
        return Err(source_changed(
            path,
            "explicit font path or contents changed during read",
        ));
    }
    let hash = digest(&bytes, control, Stage::Admission)?;
    let data = existing_blobs
        .get(&hash)
        .cloned()
        .unwrap_or_else(|| FontData::new(bytes, hash));
    Ok(ExplicitFileRead {
        canonical,
        data,
        stamp,
    })
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PathIdentity {
    pub(crate) explicit: Vec<ContentDigest>,
    #[cfg(feature = "system-scan")]
    pub(crate) scanned: Vec<(Option<ContentDigest>, bool, Option<FileStamp>)>,
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
enum ReplaySlotOutcome {
    Keep,
    DropMissing,
    RestartForOverlap(PathBuf),
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
#[allow(clippy::too_many_arguments)]
fn replay_explicit_file_slot(
    slot: &mut ExplicitFileSlot,
    force_reparse: bool,
    refresh_target: Option<(&Path, Option<&Path>)>,
    unforced_canon_counts: &HashMap<PathBuf, usize>,
    shared_reads: &mut HashMap<PathBuf, ExplicitFileRead>,
    old_blobs: &HashMap<ContentDigest, FontData>,
    limits: &FontLimits,
    refresh_primary_names: bool,
    skip_explicit_cmap_preflight: bool,
    reuse_paths: bool,
    seen: &mut HashSet<ContentDigest>,
    descriptors: &mut HashSet<DescriptorDigest>,
    blobs: &mut HashMap<ContentDigest, FontData>,
    files: &mut HashMap<PathBuf, FontData>,
    #[cfg(any(
        feature = "system-scan",
        all(
            feature = "platform-query",
            any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    file_stamps: &mut HashMap<PathBuf, Option<FileStamp>>,
    aliases: &mut HashMap<PathBuf, PathBuf>,
    kept_initial: &mut Vec<ResolvedFace>,
    stats: &mut CatalogStats,
    control: &dyn Checkpoint,
) -> Result<ReplaySlotOutcome, Error> {
    if !slot.present {
        return Ok(ReplaySlotOutcome::Keep);
    }
    let charge_input_file = |stats: &mut CatalogStats| -> Result<(), Error> {
        stats.input_files = stats.input_files.saturating_add(1);
        check_limit(ResourceKind::Files, stats.input_files, limits.max_files)
    };
    let check_input_bytes = |current: usize, add: usize| -> Result<usize, Error> {
        let next = current.checked_add(add).ok_or_else(|| {
            Error::Limit(LimitExceeded {
                resource: ResourceKind::FontBytes,
                actual: usize::MAX,
                limit: limits.max_bytes,
            })
        })?;
        check_limit(ResourceKind::FontBytes, next, limits.max_bytes)?;
        Ok(next)
    };

    let needs_reparse = force_reparse
        || (slot.digest.is_none_or(|d| !seen.contains(&d))
            && (slot.skipped_as_duplicate_digest
                || slot
                    .shadowed_descriptors
                    .iter()
                    .any(|desc| !descriptors.contains(desc))));

    let mut reparse_blob: Option<FontData> = None;
    let mut refreshed_from_disk = false;
    if needs_reparse {
        // Partially published collections (`!slot.faces.is_empty()`) already hold their active
        // snapshot bytes and may unshadow remaining faces from `slot.retained_blob`. Completely
        // shadowed backups (`slot.faces.is_empty()`), however, MUST always verify the current
        // on-disk file (regular file + non-symlink ancestors for discovered entries) and read
        // current bytes via `shared_reads` / `read_explicit_file_bytes` even when `reuse_paths`
        // retained old bytes, so mounting an unrelated scanner or platform service never
        // resurrects deleted, modified, or symlink-replaced backups.
        if !force_reparse
            && !slot.faces.is_empty()
            && let Some(blob) = slot.retained_blob.clone()
        {
            charge_input_file(stats)?;
            reparse_blob = Some(blob);
        } else if force_reparse {
            charge_input_file(stats)?;
            if !slot.discovered {
                // Verify the registered explicit `FontSource::File` still has a regular-file final
                // component (not replaced by a leaf symlink) before reusing or reading bytes.
                let metadata = fs::symlink_metadata(&slot.raw_path)
                    .map_err(|error| io_error(&slot.raw_path, error))?;
                if !metadata.is_file() {
                    return Err(source_error(
                        &slot.raw_path,
                        "expected a regular file, not a symlink",
                    ));
                }
            }
            let (refresh_target_path, expected_canon): (Option<&Path>, PathBuf) =
                match refresh_target {
                    Some((target_path, target_canon)) => (
                        Some(target_path),
                        target_canon
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| slot.canonical_path.clone()),
                    ),
                    None if !slot.discovered => (
                        None,
                        fs::canonicalize(&slot.raw_path)
                            .map_err(|error| io_error(&slot.raw_path, error))?,
                    ),
                    None => (None, slot.canonical_path.clone()),
                };
            let loaded = if let Some(cached) = shared_reads.get(&expected_canon) {
                cached.clone()
            } else {
                let read_path = refresh_target_path.unwrap_or(&slot.raw_path);
                let mut read = read_explicit_file_bytes(
                    read_path,
                    false,
                    refresh_target_path.is_none() && slot.discovered,
                    stats.input_bytes,
                    old_blobs,
                    limits,
                    control,
                )?;
                if read.canonical != expected_canon {
                    return Err(source_changed(
                        read_path,
                        "explicit font path changed during refresh",
                    ));
                }
                let shared = blobs
                    .get(&read.data.content_digest())
                    .or_else(|| old_blobs.get(&read.data.content_digest()))
                    .cloned()
                    .unwrap_or(read.data);
                read.data = shared;
                shared_reads.insert(read.canonical.clone(), read.clone());
                read
            };
            slot.canonical_path = loaded.canonical;
            slot.owns_canonical_path = true;
            slot.input_bytes = loaded.data.as_bytes().len();
            slot.digest = Some(loaded.data.content_digest());
            slot.stamp = loaded.stamp;
            reparse_blob = Some(loaded.data);
            refreshed_from_disk = true;
        } else {
            let mark_missing = |slot: &mut ExplicitFileSlot,
                                rollback_file_charge: bool,
                                stats: &mut CatalogStats|
             -> ReplaySlotOutcome {
                if rollback_file_charge {
                    stats.input_files = stats.input_files.saturating_sub(1);
                }
                if slot.discovered {
                    ReplaySlotOutcome::DropMissing
                } else {
                    slot.present = false;
                    slot.owns_canonical_path = false;
                    slot.input_bytes = 0;
                    slot.digest = None;
                    slot.faces.clear();
                    slot.retained_blob = None;
                    slot.unretained_shadowed = false;
                    slot.skipped_as_duplicate_digest = false;
                    slot.shadowed_descriptors.clear();
                    ReplaySlotOutcome::Keep
                }
            };
            let verify_result = if slot.discovered {
                verify_font_file(&slot.raw_path, control, Stage::Admission)
            } else {
                fs::symlink_metadata(&slot.raw_path)
                    .map_err(|error| io_error(&slot.raw_path, error))
                    .and_then(|metadata| {
                        if metadata.is_file() {
                            Ok(())
                        } else {
                            Err(source_error(
                                &slot.raw_path,
                                "expected a regular file, not a symlink",
                            ))
                        }
                    })
            };
            match verify_result {
                Ok(()) => {}
                Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(mark_missing(slot, false, stats));
                }
                Err(error) => return Err(error),
            }
            let current_canon = match fs::canonicalize(&slot.raw_path) {
                Ok(canon) => canon,
                Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(mark_missing(slot, false, stats));
                }
                Err(error) => return Err(io_error(&slot.raw_path, error)),
            };
            if unforced_canon_counts
                .get(&current_canon)
                .copied()
                .unwrap_or(0)
                > 1
            {
                // Another untouched explicit slot shares this canonical path: restart replay
                // BEFORE charging `max_files` or reading bytes so the superseded old snapshot is
                // promoted first.
                return Ok(ReplaySlotOutcome::RestartForOverlap(current_canon));
            }
            // Existence and overlap checks passed without reading font bytes; enforce `max_files`
            // strictly before reading bytes from disk.
            charge_input_file(stats)?;
            let loaded = if let Some(cached) = shared_reads.get(&current_canon) {
                cached.clone()
            } else {
                match read_explicit_file_bytes(
                    &slot.raw_path,
                    !slot.discovered,
                    slot.discovered,
                    stats.input_bytes,
                    old_blobs,
                    limits,
                    control,
                ) {
                    Ok(mut read) => {
                        if read.canonical != current_canon {
                            return Err(source_changed(
                                &slot.raw_path,
                                "explicit font path changed during refresh",
                            ));
                        }
                        let shared = blobs
                            .get(&read.data.content_digest())
                            .or_else(|| old_blobs.get(&read.data.content_digest()))
                            .cloned()
                            .unwrap_or(read.data);
                        read.data = shared;
                        shared_reads.insert(read.canonical.clone(), read.clone());
                        read
                    }
                    Err(Error::Io { source, .. })
                        if source.kind() == std::io::ErrorKind::NotFound =>
                    {
                        return Ok(mark_missing(slot, true, stats));
                    }
                    Err(error) => return Err(error),
                }
            };
            slot.canonical_path = loaded.canonical;
            slot.owns_canonical_path = true;
            slot.input_bytes = loaded.data.as_bytes().len();
            slot.digest = Some(loaded.data.content_digest());
            slot.stamp = loaded.stamp;
            reparse_blob = Some(loaded.data);
            refreshed_from_disk = true;
        }
    } else {
        charge_input_file(stats)?;
    }

    stats.input_bytes = check_input_bytes(stats.input_bytes, slot.input_bytes)?;
    // Once an untouched explicit `FontSource::File`'s raw path moves away from its captured
    // canonical target (e.g., parent directory symlink `L` moves `A -> B`), persistently revoke
    // its canonical-path ownership until this slot is explicitly re-read from disk. That way even
    // a subsequent `B -> A` retarget during an unrelated refresh cannot re-register stale bytes
    // under `files[A/x.ttf]`, `file_stamps[A/x.ttf]`, or `aliases[L/x.ttf]`.
    if !slot.discovered && !refreshed_from_disk && slot.owns_canonical_path {
        let still_points_here = canonicalize_or_parent(&slot.raw_path)
            .as_deref()
            .is_some_and(|current| current == slot.canonical_path.as_path());
        if !still_points_here {
            slot.owns_canonical_path = false;
        }
    }
    let owns_canonical_path = slot.discovered || slot.owns_canonical_path;
    if owns_canonical_path {
        aliases.insert(slot.raw_path.clone(), slot.canonical_path.clone());
    }

    let Some(hash) = slot.digest else {
        return Ok(ReplaySlotOutcome::Keep);
    };
    if !seen.insert(hash) {
        if reuse_paths && let Some(shared) = blobs.get(&hash) {
            if owns_canonical_path {
                files.insert(slot.canonical_path.clone(), shared.clone());
                #[cfg(any(
                    feature = "system-scan",
                    all(
                        feature = "platform-query",
                        any(
                            all(target_os = "linux", not(target_env = "ohos")),
                            target_os = "freebsd",
                            target_os = "android"
                        )
                    )
                ))]
                file_stamps.insert(slot.canonical_path.clone(), slot.stamp);
            }
            slot.retained_blob = Some(shared.clone());
            slot.unretained_shadowed = false;
        } else {
            slot.retained_blob = None;
            slot.unretained_shadowed = true;
        }
        slot.skipped_as_duplicate_digest = true;
        slot.faces.clear();
        slot.shadowed_descriptors.clear();
        return Ok(ReplaySlotOutcome::Keep);
    }

    let (mut published, next_shadowed, blob_candidate) = if let Some(blob) = reparse_blob {
        let (published, next_shadowed) = parse_explicit_blob_into_catalog(
            &blob,
            &FaceProvenance::File(slot.raw_path.clone()),
            stats.input_files,
            limits,
            refresh_primary_names,
            skip_explicit_cmap_preflight,
            descriptors,
            kept_initial,
            stats,
            control,
        )?;
        if !next_shadowed.is_empty() {
            stats.metadata_bytes = stats.metadata_bytes.saturating_add(
                next_shadowed
                    .len()
                    .saturating_mul(size_of::<DescriptorDigest>()),
            );
            check_limit(
                ResourceKind::MetadataBytes,
                stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
        }
        (published, next_shadowed, Some(blob))
    } else {
        let mut published = Vec::new();
        let mut next_shadowed = std::mem::take(&mut slot.shadowed_descriptors);
        if !next_shadowed.is_empty() {
            stats.metadata_bytes = stats.metadata_bytes.saturating_add(
                next_shadowed
                    .len()
                    .saturating_mul(size_of::<DescriptorDigest>()),
            );
            check_limit(
                ResourceKind::MetadataBytes,
                stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
        }
        let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
        let mut blob_candidate = slot.retained_blob.clone();
        for face in slot.faces.iter() {
            control.check(Stage::Admission)?;
            if blob_candidate.is_none() {
                blob_candidate = Some(face.data().clone());
            }
            let desc = Descriptor::of(face.metadata()).digest();
            if descriptors.insert(desc) {
                check_limit(
                    ResourceKind::FontFaces,
                    kept_initial.len().saturating_add(1),
                    limits.max_faces,
                )?;
                stats.metadata_bytes = stats
                    .metadata_bytes
                    .saturating_add(size_of::<FaceMetadata>())
                    .saturating_add(face.metadata().heap_bytes());
                check_limit(
                    ResourceKind::MetadataBytes,
                    stats.metadata_bytes,
                    limits.max_metadata_bytes,
                )?;
                local_published.insert(desc);
                let mut resolved = face.clone();
                if let Some(shared) = blobs.get(&hash) {
                    resolved.share_data(shared.clone());
                }
                published.push(resolved.clone());
                kept_initial.push(resolved);
            } else if !local_published.contains(&desc) && !next_shadowed.contains(&desc) {
                stats.metadata_bytes = stats
                    .metadata_bytes
                    .saturating_add(size_of::<DescriptorDigest>());
                check_limit(
                    ResourceKind::MetadataBytes,
                    stats.metadata_bytes,
                    limits.max_metadata_bytes,
                )?;
                next_shadowed.push(desc);
            }
        }
        (published, next_shadowed, blob_candidate)
    };

    let retain = !published.is_empty() || reuse_paths;
    if retain && let Some(data) = blob_candidate {
        let shared = match blobs.entry(hash) {
            Entry::Occupied(entry) => entry.get().clone(),
            Entry::Vacant(entry) => {
                stats.initial_resident_bytes = stats
                    .initial_resident_bytes
                    .saturating_add(data.as_bytes().len());
                entry.insert(data).clone()
            }
        };
        for face in &mut published {
            face.share_data(shared.clone());
        }
        let start = kept_initial.len().saturating_sub(published.len());
        for face in &mut kept_initial[start..] {
            face.share_data(shared.clone());
        }
        if reuse_paths && owns_canonical_path {
            files.insert(slot.canonical_path.clone(), shared.clone());
            #[cfg(any(
                feature = "system-scan",
                all(
                    feature = "platform-query",
                    any(
                        all(target_os = "linux", not(target_env = "ohos")),
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            file_stamps.insert(slot.canonical_path.clone(), slot.stamp);
        }
        slot.retained_blob = Some(shared);
        slot.faces = published;
        slot.unretained_shadowed = false;
    } else {
        slot.faces.clear();
        slot.retained_blob = None;
        slot.unretained_shadowed = true;
    }
    slot.skipped_as_duplicate_digest = false;
    slot.shadowed_descriptors = next_shadowed;
    Ok(ReplaySlotOutcome::Keep)
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) fn dir_components_metadata_bytes(components: &[OsString]) -> usize {
    components.iter().fold(
        size_of::<Vec<OsString>>().saturating_add(size_of::<usize>()),
        |acc, part| {
            acc.saturating_add(size_of::<OsString>())
                .saturating_add(part.len())
        },
    )
}

#[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
pub(crate) fn scan_root_metadata_bytes(
    raw_root: &Path,
    canonical_root: Option<&Path>,
    known_dirs: &BTreeMap<Vec<OsString>, usize>,
    other_entry_names: &BTreeSet<Vec<OsString>>,
) -> usize {
    let mut bytes = size_of::<ScanRootRecord>()
        .saturating_add(raw_root.as_os_str().len())
        .saturating_add(canonical_root.map_or(0, |p| p.as_os_str().len()));
    for dir in known_dirs.keys() {
        bytes = bytes.saturating_add(dir_components_metadata_bytes(dir));
    }
    for entry in other_entry_names {
        bytes = bytes.saturating_add(dir_components_metadata_bytes(entry));
    }
    bytes
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn directory_slot_metadata_bytes(
    raw_root: &Path,
    canonical_root: Option<&Path>,
    known_dirs: &BTreeMap<Vec<OsString>, usize>,
    other_entry_names: &BTreeSet<Vec<OsString>>,
) -> usize {
    let mut bytes = size_of::<ExplicitSourceEntry>()
        .saturating_add(raw_root.as_os_str().len())
        .saturating_add(canonical_root.map_or(0, |p| p.as_os_str().len()));
    for dir in known_dirs.keys() {
        bytes = bytes.saturating_add(dir_components_metadata_bytes(dir));
    }
    for entry in other_entry_names {
        bytes = bytes.saturating_add(dir_components_metadata_bytes(entry));
    }
    bytes
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn count_new_ancestor_dirs(
    rel_key: &[OsString],
    known_dirs: &mut BTreeMap<Vec<OsString>, usize>,
) -> usize {
    let mut added = 0usize;
    for depth in 1..rel_key.len() {
        let prefix = rel_key[..depth].to_vec();
        if let std::collections::btree_map::Entry::Vacant(vacant) = known_dirs.entry(prefix) {
            vacant.insert(0);
            added = added.saturating_add(1);
        }
    }
    added
}

/// Claims directory entry accounting when a regular font file is inserted at `rel_key`.
/// Returns `(added_entries, reclaimed_other_entries)`.
/// Reuses the existing slot charge if `rel_key` previously held a non-font/skipped entry
/// (such as a symlink) or a replaced directory of the same name.
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn claim_directory_entry_for_file(
    rel_key: &[OsString],
    known_dirs: &mut BTreeMap<Vec<OsString>, usize>,
    other_entry_names: &mut BTreeSet<Vec<OsString>>,
) -> (usize, usize) {
    if other_entry_names.remove(rel_key) {
        if rel_key.len() > 1
            && let Some(parent_other) = known_dirs.get_mut(&rel_key[..rel_key.len() - 1])
        {
            *parent_other = parent_other.saturating_sub(1);
        }
        return (count_new_ancestor_dirs(rel_key, known_dirs), 0);
    }
    if known_dirs.contains_key(rel_key) {
        let mut reclaimed_other = 0usize;
        known_dirs.retain(|dir, other_entries| {
            if dir.starts_with(rel_key) {
                if dir.as_slice() == rel_key {
                    // Keep the 1 entry slot for `rel_key` itself; reclaim only its old children.
                    reclaimed_other = reclaimed_other.saturating_add(*other_entries);
                } else {
                    reclaimed_other = reclaimed_other
                        .saturating_add(1)
                        .saturating_add(*other_entries);
                }
                false
            } else {
                true
            }
        });
        other_entry_names.retain(|entry| !entry.starts_with(rel_key));
        return (
            count_new_ancestor_dirs(rel_key, known_dirs),
            reclaimed_other,
        );
    }
    (
        count_new_ancestor_dirs(rel_key, known_dirs).saturating_add(1),
        0,
    )
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn claim_directory_entry_for_other(
    rel_key: &[OsString],
    known_dirs: &mut BTreeMap<Vec<OsString>, usize>,
    other_entry_names: &mut BTreeSet<Vec<OsString>>,
) -> (usize, usize) {
    if other_entry_names.contains(rel_key) {
        return (0, 0);
    }
    let (added_total, reclaimed_other) = if known_dirs.contains_key(rel_key) {
        let mut reclaimed_other = 0usize;
        known_dirs.retain(|dir, other_entries| {
            if dir.starts_with(rel_key) {
                if dir.as_slice() == rel_key {
                    reclaimed_other = reclaimed_other.saturating_add(*other_entries);
                } else {
                    reclaimed_other = reclaimed_other
                        .saturating_add(1)
                        .saturating_add(*other_entries);
                }
                false
            } else {
                true
            }
        });
        other_entry_names.retain(|entry| !entry.starts_with(rel_key));
        (
            count_new_ancestor_dirs(rel_key, known_dirs),
            reclaimed_other,
        )
    } else {
        (
            count_new_ancestor_dirs(rel_key, known_dirs).saturating_add(1),
            0,
        )
    };
    other_entry_names.insert(rel_key.to_vec());
    if rel_key.len() > 1
        && let Some(parent_other) = known_dirs.get_mut(&rel_key[..rel_key.len() - 1])
    {
        *parent_other = parent_other.saturating_add(1);
    }
    (added_total, reclaimed_other)
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn slot_overlaps_redirected_root(
    canonical_path: &Path,
    redirected_canon_root: &Path,
    max_depth: usize,
) -> bool {
    let Ok(rel) = canonical_path.strip_prefix(redirected_canon_root) else {
        return false;
    };
    let components = rel.components().count();
    if components == 0 || components.saturating_sub(1) > max_depth {
        return false;
    }
    if !crate::source::is_font_path(canonical_path) {
        return false;
    }
    fs::symlink_metadata(canonical_path).is_ok_and(|meta| meta.is_file())
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn is_existing_skipped_entry(canon_root: Option<&Path>, rel: &[OsString]) -> bool {
    let Some(root) = canon_root else {
        return false;
    };
    if rel.is_empty() {
        return false;
    }
    let mut path = root.to_path_buf();
    for part in rel {
        path.push(part);
    }
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            crate::source::is_link(&meta) || (!meta.is_dir() && !crate::source::is_font_path(&path))
        }
        Err(_) => false,
    }
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn is_existing_real_dir(canon_root: Option<&Path>, rel: &[OsString]) -> bool {
    let Some(root) = canon_root else {
        return false;
    };
    if rel.is_empty() {
        return false;
    }
    let mut path = root.to_path_buf();
    for part in rel {
        path.push(part);
    }
    fs::symlink_metadata(&path).is_ok_and(|meta| !crate::source::is_link(&meta) && meta.is_dir())
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn replaced_ancestor_file_keys(canon_root: Option<&Path>, rel: &[OsString]) -> Vec<Vec<OsString>> {
    let Some(root) = canon_root else {
        return Vec::new();
    };
    let mut ancestors = Vec::new();
    for depth in 1..rel.len() {
        let mut ancestor_path = root.to_path_buf();
        for part in &rel[..depth] {
            ancestor_path.push(part);
        }
        if fs::symlink_metadata(&ancestor_path)
            .is_ok_and(|meta| !crate::source::is_link(&meta) && meta.is_dir())
        {
            ancestors.push(rel[..depth].to_vec());
        }
    }
    ancestors
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn shallowest_vanished_ancestor(
    canon_root: Option<&Path>,
    rel: &[OsString],
) -> Option<Vec<OsString>> {
    let root = canon_root?;
    for depth in 1..rel.len() {
        let mut dir_path = root.to_path_buf();
        for part in &rel[..depth] {
            dir_path.push(part);
        }
        match fs::symlink_metadata(&dir_path) {
            Ok(meta) if !crate::source::is_link(&meta) && meta.is_dir() => continue,
            Ok(_) => return Some(rel[..depth].to_vec()),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Some(rel[..depth].to_vec());
            }
            Err(_) => return None,
        }
    }
    None
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn prune_dir_prefix(
    canon_root: Option<&Path>,
    prefix: &[OsString],
    known_dirs: &mut BTreeMap<Vec<OsString>, usize>,
    other_entry_names: &mut BTreeSet<Vec<OsString>>,
    has_prefix: impl Fn(&[OsString]) -> bool,
) -> usize {
    let Some(root) = canon_root else {
        return 0;
    };
    if prefix.is_empty() || has_prefix(prefix) {
        return 0;
    }
    let mut dir_path = root.to_path_buf();
    for part in prefix {
        dir_path.push(part);
    }
    let existing_non_dir = match fs::symlink_metadata(&dir_path) {
        Ok(meta) if !crate::source::is_link(&meta) && meta.is_dir() => return 0,
        Ok(meta) if meta.is_file() && crate::source::is_font_path(&dir_path) => {
            // Directory was replaced by a regular font file: reclaim the old directory entry
            // completely so Pass 2's `claim_directory_entry_for_file` accounts for the new
            // file slot exactly once.
            None
        }
        Ok(meta) => Some(meta),
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            None
        }
        Err(_) => return 0,
    };
    let mut removed_count = 0usize;
    let had_prefix = known_dirs.contains_key(prefix);
    if !had_prefix {
        // `prefix` was not a tracked directory (for example, it is a skipped symlink or non-font
        // entry recorded in `other_entry_names`). Never delete a still-existing non-dir record;
        // only reclaim its 1 slot if it has actually vanished from disk.
        if existing_non_dir.is_none() && other_entry_names.remove(prefix) {
            if prefix.len() > 1
                && let Some(parent_other) = known_dirs.get_mut(&prefix[..prefix.len() - 1])
            {
                *parent_other = parent_other.saturating_sub(1);
            }
            return 1;
        }
        return 0;
    }
    known_dirs.retain(|dir, other_entries| {
        if dir.starts_with(prefix) {
            if existing_non_dir.is_some() && dir.as_slice() == prefix {
                // The directory itself was replaced by a non-directory entry (file or symlink):
                // reclaim its former children, but keep the 1 slot occupied by `prefix`.
                removed_count = removed_count.saturating_add(*other_entries);
            } else {
                removed_count = removed_count
                    .saturating_add(1)
                    .saturating_add(*other_entries);
            }
            false
        } else {
            true
        }
    });
    other_entry_names.retain(|entry| !entry.starts_with(prefix));
    if existing_non_dir.is_some() {
        if prefix.len() > 1
            && let Some(parent_other) = known_dirs.get_mut(&prefix[..prefix.len() - 1])
        {
            *parent_other = parent_other.saturating_add(1);
        }
        other_entry_names.insert(prefix.to_vec());
    }
    removed_count
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn prune_removed_dirs(
    canon_root: Option<&Path>,
    removed_file_key: &[OsString],
    known_dirs: &mut BTreeMap<Vec<OsString>, usize>,
    other_entry_names: &mut BTreeSet<Vec<OsString>>,
    has_prefix: impl Fn(&[OsString]) -> bool,
) -> usize {
    let mut pruned = 0usize;
    for depth in (1..removed_file_key.len()).rev() {
        pruned = pruned.saturating_add(prune_dir_prefix(
            canon_root,
            &removed_file_key[..depth],
            known_dirs,
            other_entry_names,
            &has_prefix,
        ));
    }
    pruned
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn explicit_file_slot_matches(
    slot: &ExplicitFileSlot,
    path: &Path,
    target_canon: Option<&Path>,
) -> bool {
    if slot.raw_path == path {
        return true;
    }
    if let Some(current_raw_canon) = canonicalize_or_parent(&slot.raw_path) {
        return target_canon.is_some_and(|target| current_raw_canon == target)
            || current_raw_canon == path;
    }
    slot.owns_canonical_path
        && (slot.canonical_path == path
            || target_canon.is_some_and(|target| slot.canonical_path == target))
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn logical_rel_components_under_root(path: &Path, canon_root: &Path) -> Option<Vec<OsString>> {
    let components: Vec<Component<'_>> = path.components().collect();
    let mut current = PathBuf::new();
    let mut matched_idx: Option<usize> = None;
    let mut initial_rel: Vec<OsString> = Vec::new();

    let starts_relative = !matches!(
        components.first(),
        Some(Component::Prefix(_) | Component::RootDir)
    );
    if starts_relative && let Ok(cwd) = fs::canonicalize(".") {
        if cwd == canon_root {
            matched_idx = Some(0);
        } else if let Ok(rel_cwd) = cwd.strip_prefix(canon_root) {
            let mut parts = Vec::new();
            let mut ok = true;
            for c in rel_cwd.components() {
                match c {
                    Component::Normal(part) => parts.push(part.to_owned()),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                initial_rel = parts;
                matched_idx = Some(0);
            }
        }
    }

    let mut non_traversable_idx: Option<usize> = None;
    for (idx, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => current.push(component.as_os_str()),
            Component::CurDir => {
                if current.as_os_str().is_empty() {
                    current.push(".");
                }
            }
            Component::ParentDir => current.push(".."),
            Component::Normal(part) => current.push(part),
        }
        if matched_idx.is_some() && matches!(component, Component::Normal(_)) {
            match fs::symlink_metadata(&current) {
                Ok(meta) if !crate::source::is_link(&meta) && meta.is_dir() => {}
                Ok(_) | Err(_) => {
                    // Once inside `canon_root`, stop updating the root boundary at any internal
                    // symlink, non-directory, or missing component so:
                    // - backlink symlinks (`root/link -> root`) preserve `link/...` instead of
                    //   collapsing onto real files directly under root; and
                    // - any trailing `ParentDir` (`root/link/../a.ttf`, `root/missing/../a.ttf`,
                    //   or `root/file.ttf/../a.ttf`) is refused rather than lexically folding onto
                    //   an unrelated sibling file, while missing leaf paths (`root/deleted.ttf`)
                    //   without trailing `..` still match their exact logical key.
                    non_traversable_idx = Some(idx);
                    break;
                }
            }
        }
        if let Ok(canon) = fs::canonicalize(&current) {
            if canon == canon_root {
                initial_rel.clear();
                matched_idx = Some(idx + 1);
            } else if matches!(component, Component::ParentDir) && !canon.starts_with(canon_root) {
                initial_rel.clear();
                matched_idx = None;
            }
        }
    }

    let start = matched_idx?;
    let mut rel = initial_rel;
    for (offset, component) in components[start..].iter().enumerate() {
        let comp_idx = start + offset;
        match component {
            Component::Normal(part) => rel.push((*part).to_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                if non_traversable_idx.is_some_and(|bound_idx| comp_idx > bound_idx) {
                    // Refuse to lexically fold `..` across an internal symlink, non-directory,
                    // or non-existent intermediate component.
                    return None;
                }
                rel.pop()?;
            }
            Component::Prefix(_) | Component::RootDir => return None,
        }
    }
    (!rel.is_empty()).then_some(rel)
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn matching_directory_key_for_root(
    path: &Path,
    canon_path: &Path,
    raw_root: &Path,
    canonical_root: Option<&Path>,
    max_depth: usize,
    depth_kind: ResourceKind,
    control: &dyn Checkpoint,
) -> Result<Option<Vec<OsString>>, Error> {
    control.check(Stage::Admission)?;
    let Some(canon_root) = canonical_root
        .map(Path::to_path_buf)
        .or_else(|| fs::canonicalize(raw_root).ok())
    else {
        return Ok(None);
    };
    let Ok(rel) = canon_path.strip_prefix(&canon_root) else {
        return Ok(None);
    };
    let mut rel_components = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(name) => rel_components.push(name.to_owned()),
            _ => return Ok(None),
        }
    }
    if rel_components.is_empty() {
        return Ok(None);
    }
    if path_traverses_symlink_inside_root(path, &canon_root) {
        return Ok(None);
    }
    let subdir_depth = rel_components.len().saturating_sub(1);
    check_limit(depth_kind, subdir_depth, max_depth)?;
    Ok(Some(rel_components))
}

#[cfg(all(feature = "fs", not(target_family = "wasm")))]
fn path_traverses_symlink_inside_root(path: &Path, canon_root: &Path) -> bool {
    let mut current = PathBuf::new();
    let starts_relative = !matches!(
        path.components().next(),
        Some(Component::Prefix(_) | Component::RootDir)
    );
    let mut inside_root = starts_relative
        && fs::canonicalize(".")
            .ok()
            .is_some_and(|cwd| cwd.starts_with(canon_root));

    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                current.push(component.as_os_str());
            }
            Component::CurDir => {
                if current.as_os_str().is_empty() {
                    current.push(".");
                }
            }
            Component::ParentDir => {
                current.push("..");
                inside_root = fs::canonicalize(&current)
                    .ok()
                    .is_some_and(|canon| canon.starts_with(canon_root));
                continue;
            }
            Component::Normal(part) => {
                current.push(part);
            }
        }
        if inside_root
            && fs::symlink_metadata(&current).is_ok_and(|meta| crate::source::is_link(&meta))
        {
            return true;
        }
        if let Ok(canon) = fs::canonicalize(&current) {
            inside_root = canon.starts_with(canon_root);
        }
    }
    false
}

fn build_post_script_index(
    initial: &[ResolvedFace],
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))] scanned: &[ScannedFace],
    metadata_bytes: &mut usize,
    limit: usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<HashMap<String, usize>, Error> {
    fn insert_name(
        index: &mut HashMap<String, usize>,
        used: &mut usize,
        limit: usize,
        position: usize,
        name: &str,
    ) -> Result<(), Error> {
        if name.is_empty() || index.contains_key(name) {
            return Ok(());
        }
        let added = size_of::<String>()
            .saturating_add(size_of::<usize>())
            .saturating_add(name.len());
        *used = used.saturating_add(added);
        check_limit(ResourceKind::MetadataBytes, *used, limit)?;
        index.insert(name.to_owned(), position);
        Ok(())
    }

    let mut index: HashMap<String, usize> = HashMap::new();
    let mut used = *metadata_bytes;
    for (position, face) in initial.iter().enumerate() {
        control.check(stage)?;
        if let Some(primary) = face.metadata().post_script_name.as_deref() {
            insert_name(&mut index, &mut used, limit, position, primary)?;
        }
        if let Some(name_table) = face.parser_face().and_then(|parsed| parsed.table(b"name"))
            && let Some(records) = crate::names::Records::parse(name_table)
        {
            let mut scratch = 0usize;
            let extras = records.extra_post_script_names(
                face.metadata().post_script_name.as_deref(),
                &mut scratch,
                limit,
                control,
                stage,
            )?;
            for extra in extras.iter() {
                insert_name(&mut index, &mut used, limit, position, extra)?;
            }
        }
    }
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    {
        let base = initial.len();
        for (offset, face) in scanned.iter().enumerate() {
            control.check(stage)?;
            let position = base + offset;
            if let Some(primary) = face.metadata.post_script_name.as_deref() {
                insert_name(&mut index, &mut used, limit, position, primary)?;
            }
            for extra in face.extra_post_script_names.iter() {
                insert_name(&mut index, &mut used, limit, position, extra)?;
            }
        }
    }
    *metadata_bytes = used;
    Ok(index)
}

pub(crate) type DescriptorDigest = ContentDigest;

/// Earlier inputs take precedence for equal family, style, and variation-axis descriptors.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Descriptor {
    names: Vec<String>,
    weight: FontWeight,
    stretch: FontStretch,
    style: FontStyle,
    variation_axes: Vec<crate::face::VariationAxis>,
}

impl Descriptor {
    pub(crate) fn of(face: &FaceMetadata) -> Self {
        let primary = face.families.first().map(|family| family.kind);
        let mut names: Vec<_> = face
            .families
            .iter()
            .filter(|family| Some(family.kind) == primary)
            .map(|family| family.name.to_lowercase())
            .collect();
        names.sort_unstable();
        names.dedup();
        let mut variation_axes = face.variation_axes.clone();
        variation_axes.sort_unstable_by_key(|axis| axis.canonical_key());
        variation_axes.dedup();
        Self {
            names,
            weight: face.weight,
            stretch: face.stretch,
            style: face.style,
            variation_axes,
        }
    }

    pub(crate) fn digest(&self) -> DescriptorDigest {
        let mut hasher = Sha256::new();
        hasher.update(b"fonttide-descriptor-v1\0");
        hasher.update((self.names.len() as u64).to_be_bytes());
        for name in &self.names {
            hasher.update((name.len() as u64).to_be_bytes());
            hasher.update(name.as_bytes());
        }
        hasher.update(self.weight.0.to_be_bytes());
        hasher.update(self.stretch.to_number().to_be_bytes());
        let style_tag: u8 = match self.style {
            FontStyle::Normal => 0,
            FontStyle::Italic => 1,
            FontStyle::Oblique => 2,
        };
        hasher.update([style_tag]);
        hasher.update((self.variation_axes.len() as u64).to_be_bytes());
        for axis in &self.variation_axes {
            let (tag, min_bits, def_bits, max_bits) = axis.canonical_key();
            hasher.update(tag);
            hasher.update(min_bits.to_be_bytes());
            hasher.update(def_bits.to_be_bytes());
            hasher.update(max_bits.to_be_bytes());
        }
        hasher.finalize().into()
    }
}
