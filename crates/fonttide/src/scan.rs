//! Bounded static discovery from font directories.

use std::path::PathBuf;

/// Requests metadata and cmap indexing from standard or caller-supplied roots.
#[derive(Debug, Clone, Default)]
pub struct SystemScanner {
    roots: Option<Vec<PathBuf>>,
    lazy_hashing: bool,
    index_cache: Option<std::sync::Arc<[u8]>>,
}

impl SystemScanner {
    /// On each build, look in the target's standard font directories.
    pub fn standard_roots() -> Self {
        Self::default()
    }

    /// Visit the supplied roots in order. Missing roots are skipped.
    pub fn from_roots(roots: impl IntoIterator<Item = impl Into<PathBuf>>) -> Self {
        Self {
            roots: Some(roots.into_iter().map(Into::into).collect()),
            lazy_hashing: false,
            index_cache: None,
        }
    }

    /// Supplies a serialized scan index snapshot previously produced by
    /// [`crate::Catalog::export_scan_cache`] to accelerate cold-start discovery.
    ///
    /// During discovery, each file whose `(path, FileStamp)` matches the cached entry reuses its
    /// probed metadata and `cmap` without opening or reading the font file. Modified or new files
    /// are probed normally; deleted files are pruned; corrupt, mismatched, or truncated caches
    /// fall back gracefully to a full scan.
    pub fn with_index_cache(mut self, bytes: Vec<u8>) -> Self {
        self.index_cache = Some(std::sync::Arc::from(bytes));
        self
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn has_index_cache(&self) -> bool {
        self.index_cache.is_some()
    }

    /// Avoids eager full-file reads and SHA-256 hashing during [`crate::CatalogBuilder::build`].
    ///
    /// When enabled, indexing seek-reads only the OpenType metadata and `cmap` tables
    /// (`head`, `hhea`, `maxp`, `hmtx`, `name`, `OS/2`, `post`, `fvar`, `cmap`) and defers
    /// full-file reads and SHA-256 hashing until a face is first admitted.
    pub fn with_lazy_hashing(mut self, enabled: bool) -> Self {
        self.lazy_hashing = enabled;
        self
    }

    /// Whether directory indexing defers full-file reads and SHA-256 hashing until first admission.
    pub fn lazy_hashing(&self) -> bool {
        self.lazy_hashing
    }

    /// The roots that will be scanned. Standard roots are evaluated in the current environment.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.roots.clone().unwrap_or_else(standard_roots)
    }
}

#[cfg(not(target_family = "wasm"))]
use crate::{
    budget::{FontByteBudget, FontLimits, ResourceKind, check_limit, checked_cmap_bytes},
    catalog::{CatalogStats, Descriptor, DescriptorDigest, Loader, cmap_table, face_count},
    control::{Checkpoint, Stage},
    error::{Error, io_error, source_changed},
    face::{ContentDigest, FaceKey, FaceMetadata, FaceProvenance, digest},
    source::{DirectoryWalk, FileStamp, open_font_file, read_bounded_file, verify_font_file},
};
#[cfg(not(target_family = "wasm"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_family = "wasm"))]
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsString,
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, OnceLock},
};

#[cfg(not(target_family = "wasm"))]
const LAZY_PROBE_DOMAIN: &[u8] = b"fonttide-lazy-probe-v2\0";
#[cfg(not(target_family = "wasm"))]
const MAX_PROBED_NAME_BYTES: usize = 2 * 1024 * 1024;
#[cfg(not(target_family = "wasm"))]
const MAX_PROBED_CMAP_BYTES: usize = 16 * 1024 * 1024;
#[cfg(not(target_family = "wasm"))]
const MAX_PROBED_HMTX_BYTES: usize = 4 * (u16::MAX as usize);
#[cfg(not(target_family = "wasm"))]
const MAX_PROBED_FVAR_BYTES: usize = 256 * 1024;

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub(crate) enum ScannedDigest {
    Full(ContentDigest),
    Lazy {
        probe_digest: ContentDigest,
        stamp: Option<FileStamp>,
        resolved: Arc<OnceLock<ContentDigest>>,
    },
}

#[cfg(not(target_family = "wasm"))]
impl ScannedDigest {
    pub(crate) fn full_digest(&self) -> Option<ContentDigest> {
        match self {
            Self::Full(digest) => Some(*digest),
            Self::Lazy { resolved, .. } => resolved.get().copied(),
        }
    }

    pub(crate) fn fingerprint_digest(&self) -> ContentDigest {
        match self {
            Self::Full(digest) => *digest,
            Self::Lazy { probe_digest, .. } => *probe_digest,
        }
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) type ScanEntryKey = (usize, Vec<OsString>);

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub(crate) struct ScanRootRecord {
    pub(crate) raw: PathBuf,
    pub(crate) canonical: Option<PathBuf>,
    pub(crate) skip_unreadable: bool,
    /// Relative subdirectories mapped to the count of non-font/skipped entries directly inside each.
    pub(crate) known_dirs: BTreeMap<Vec<OsString>, usize>,
    /// Relative paths of all non-directory, non-indexed-font entries (non-font files and symlinks)
    /// already accounted for in `entry_count` and their parent directory's `other_entries`.
    pub(crate) other_entry_names: std::collections::BTreeSet<Vec<OsString>>,
    pub(crate) entry_count: usize,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
pub(crate) struct ProbedFileSummary {
    pub(crate) oversized: bool,
    pub(crate) digest: Option<ContentDigest>,
    pub(crate) digest_is_full: bool,
    pub(crate) file_len: Option<u64>,
    pub(crate) stamp: Option<FileStamp>,
}

#[cfg(not(target_family = "wasm"))]
impl ProbedFileSummary {
    pub(crate) fn from_entry(entry: &ScannedFileEntry) -> Self {
        Self {
            oversized: entry.oversized,
            digest: entry.digest,
            digest_is_full: entry.digest_is_full,
            file_len: entry.file_len,
            stamp: entry.stamp,
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
pub(crate) struct ScanHashes {
    pub(crate) full: HashSet<ContentDigest>,
    pub(crate) full_lens: HashSet<u64>,
    pub(crate) probe: HashSet<ContentDigest>,
}

#[cfg(not(target_family = "wasm"))]
impl ScanHashes {
    pub(crate) fn insert_full(&mut self, digest: ContentDigest, file_len: Option<u64>) -> bool {
        if let Some(len) = file_len {
            self.full_lens.insert(len);
        }
        self.full.insert(digest)
    }

    pub(crate) fn contains(&self, digest: &ContentDigest, is_full: bool) -> bool {
        if is_full {
            self.full.contains(digest)
        } else {
            self.probe.contains(digest)
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub(crate) struct ScannedFileEntry {
    pub(crate) canonical_path: PathBuf,
    pub(crate) oversized: bool,
    pub(crate) digest: Option<ContentDigest>,
    pub(crate) digest_is_full: bool,
    pub(crate) file_len: Option<u64>,
    pub(crate) stamp: Option<FileStamp>,
    pub(crate) published_faces: Vec<ScannedFace>,
    pub(crate) shadowed_descriptors: Vec<DescriptorDigest>,
    pub(crate) skipped_as_duplicate_digest: bool,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub(crate) struct ScannedFace {
    pub(crate) stamp: Option<FileStamp>,
    pub(crate) probe: Option<Arc<FaceProbe>>,
    pub(crate) provenance: FaceProvenance,
    pub(crate) face_index: u32,
    pub(crate) digest: ScannedDigest,
    pub(crate) metadata: Arc<FaceMetadata>,
    pub(crate) extra_post_script_names: Arc<[String]>,
    pub(crate) cmap: Arc<[u8]>,
    pub(crate) glyph_count: u16,
    #[cfg(feature = "cluster-fallback")]
    pub(crate) os2: Option<[u8; 78]>,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn extra_post_script_bytes(names: &[String]) -> usize {
    names
        .iter()
        .fold(std::mem::size_of_val(names), |acc, name| {
            acc.saturating_add(name.len())
        })
}

#[cfg(not(target_family = "wasm"))]
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct FaceProbe {
    pub(crate) directory: ContentDigest,
    pub(crate) tables: Vec<([u8; 4], usize, ContentDigest)>,
}

#[cfg(not(target_family = "wasm"))]
impl ScannedFace {
    pub(crate) fn face_key(&self) -> Option<FaceKey> {
        Some(FaceKey {
            content_digest: self.digest.full_digest()?,
            face_index: self.face_index,
        })
    }

    pub(crate) fn extra_post_script_bytes(&self) -> usize {
        extra_post_script_bytes(&self.extra_post_script_names)
    }

    pub(crate) fn covers_scalar(&self, character: char) -> bool {
        crate::sfnt::parse_cmap(&self.cmap).is_some_and(|table| {
            crate::coverage::cmap_covers_character(&table, self.glyph_count, character)
        })
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) struct ScanIndexResult {
    pub(crate) faces: Vec<ScannedFace>,
    pub(crate) fingerprint: ContentDigest,
    pub(crate) scan_roots: Vec<ScanRootRecord>,
    pub(crate) scanned_entries: BTreeMap<ScanEntryKey, ScannedFileEntry>,
}

#[cfg(not(target_family = "wasm"))]
impl SystemScanner {
    pub(crate) fn index(
        &self,
        loader: &mut Loader<'_>,
        control: &dyn Checkpoint,
    ) -> Result<ScanIndexResult, Error> {
        let mut walk = DirectoryWalk {
            control,
            stage: Stage::Discovery,
            max_entries: loader.limits.max_directory_entries,
            max_depth: loader.limits.max_directory_depth,
            entries: 0,
        };
        let mut hashes = ScanHashes::default();
        for (&digest, blob) in loader.blobs.iter() {
            hashes.insert_full(digest, Some(blob.as_bytes().len() as u64));
        }
        if self.lazy_hashing {
            for blob in loader.blobs.values() {
                if let Some(probe) =
                    compute_probe_digest_from_bytes(blob.as_bytes(), control, Stage::Discovery)?
                {
                    hashes.probe.insert(probe);
                }
            }
        }
        let mut decoded_cache = match self.index_cache.as_deref() {
            Some(bytes) => crate::scan_cache::decode(
                bytes,
                self.lazy_hashing,
                loader.primary_names,
                loader.limits,
                control,
            )?,
            None => None,
        };
        let mut scanned_entries: BTreeMap<ScanEntryKey, ScannedFileEntry> = BTreeMap::new();
        let skip_unreadable = self.roots.is_none();
        let raw_roots = self.roots();
        let mut scan_roots = Vec::new();
        let explicit_files = &loader.files;
        let explicit_stamps = &loader.file_stamps;
        let mut probed_paths: HashMap<PathBuf, ProbedFileSummary> = HashMap::new();
        let mut scan = Scan {
            limits: loader.limits,
            stats: &mut loader.stats,
            descriptors: &mut loader.descriptors,
            primary_names: loader.primary_names,
            hashes: &mut hashes,
            control,
            lazy_hashing: self.lazy_hashing,
            faces: Vec::new(),
            existing_scanned_faces: 0,
            fingerprint: Sha256::new(),
            buffer: Vec::new(),
        };
        for (root_idx, raw_root) in raw_roots.into_iter().enumerate() {
            control.check(Stage::Discovery)?;
            let canon_root = match fs::canonicalize(&raw_root) {
                Ok(canon) => Some(canon),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error)
                    if skip_unreadable && error.kind() == std::io::ErrorKind::PermissionDenied =>
                {
                    None
                }
                Err(error) => return Err(io_error(&raw_root, error)),
            };
            let header_meta = crate::catalog::scan_root_metadata_bytes(
                &raw_root,
                canon_root.as_deref(),
                &BTreeMap::new(),
                &std::collections::BTreeSet::new(),
            );
            scan.stats.metadata_bytes = scan.stats.metadata_bytes.saturating_add(header_meta);
            check_limit(
                ResourceKind::MetadataBytes,
                scan.stats.metadata_bytes,
                scan.limits.max_metadata_bytes,
            )?;
            let before_entries = walk.entries;
            let mut known_dirs: BTreeMap<Vec<OsString>, usize> = BTreeMap::new();
            let mut other_entry_names: std::collections::BTreeSet<Vec<OsString>> =
                std::collections::BTreeSet::new();
            let mut dirs_meta_bytes = 0usize;
            let max_metadata_bytes = scan.limits.max_metadata_bytes;
            if let Some(root) = canon_root.as_deref() {
                walk.visit_canonical_root_with_dirs(
                    root,
                    skip_unreadable,
                    |dir_path, other_entries, other_paths| {
                        let rel = dir_path.strip_prefix(root).map_err(|_| {
                            source_changed(dir_path, "directory root changed during traversal")
                        })?;
                        let rel_components: Vec<OsString> =
                            rel.components().map(|c| c.as_os_str().to_owned()).collect();
                        if !rel_components.is_empty()
                            && known_dirs
                                .insert(rel_components.clone(), other_entries)
                                .is_none()
                        {
                            let added =
                                crate::catalog::dir_components_metadata_bytes(&rel_components);
                            dirs_meta_bytes = dirs_meta_bytes.saturating_add(added);
                            check_limit(
                                ResourceKind::MetadataBytes,
                                dirs_meta_bytes,
                                max_metadata_bytes,
                            )?;
                        }
                        for other_path in other_paths {
                            let other_rel = other_path.strip_prefix(root).map_err(|_| {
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
                                let added = crate::catalog::dir_components_metadata_bytes(
                                    &other_components,
                                );
                                dirs_meta_bytes = dirs_meta_bytes.saturating_add(added);
                                check_limit(
                                    ResourceKind::MetadataBytes,
                                    dirs_meta_bytes,
                                    max_metadata_bytes,
                                )?;
                            }
                        }
                        Ok(())
                    },
                    |path| {
                        let rel = path.strip_prefix(root).map_err(|_| {
                            source_changed(path, "directory root changed during traversal")
                        })?;
                        let rel_components: Vec<OsString> =
                            rel.components().map(|c| c.as_os_str().to_owned()).collect();
                        let entry = if let Some(&summary) = probed_paths.get(path) {
                            scan.entry_from_probed_summary(path, summary)?
                        } else {
                            let probed = if let Some(explicit_data) = explicit_files.get(path) {
                                let stamp = explicit_stamps.get(path).copied().flatten();
                                scan.file_from_explicit_bytes(path, explicit_data, stamp)?
                            } else if let Some(cached) = decoded_cache
                                .as_mut()
                                .and_then(|cache| cache.entries.remove(path))
                            {
                                let live_stamp = FileStamp::of(path);
                                let limit_u64 = scan.limits.max_single_source_bytes as u64;
                                let stamp_matches = live_stamp == Some(cached.stamp);
                                // Re-probe if a previously oversized file now fits under a raised
                                // `max_single_source_bytes` limit.
                                let still_valid_oversized =
                                    !cached.oversized || cached.stamp.len > limit_u64;
                                if stamp_matches && still_valid_oversized {
                                    scan.replay_cached_entry(path, cached)?
                                } else {
                                    scan.file_entry(path)?
                                }
                            } else {
                                scan.file_entry(path)?
                            };
                            probed_paths
                                .insert(path.to_path_buf(), ProbedFileSummary::from_entry(&probed));
                            probed
                        };
                        scanned_entries.insert((root_idx, rel_components), entry);
                        Ok(())
                    },
                )?;
            }
            scan.stats.metadata_bytes = scan.stats.metadata_bytes.saturating_add(dirs_meta_bytes);
            check_limit(
                ResourceKind::MetadataBytes,
                scan.stats.metadata_bytes,
                max_metadata_bytes,
            )?;
            let entry_count = walk.entries.saturating_sub(before_entries);
            scan_roots.push(ScanRootRecord {
                raw: raw_root,
                canonical: canon_root,
                skip_unreadable,
                known_dirs,
                other_entry_names,
                entry_count,
            });
        }
        scan.stats.system_directory_entries = walk.entries;
        scan.stats.scanned_faces = scan.faces.len();
        check_limit(
            ResourceKind::SystemFaces,
            scan.stats
                .initial_faces
                .saturating_add(scan.stats.scanned_faces),
            scan.limits.max_system_faces,
        )?;
        control.check(Stage::Discovery)?;
        Ok(ScanIndexResult {
            faces: scan.faces,
            fingerprint: scan.fingerprint.finalize().into(),
            scan_roots,
            scanned_entries,
        })
    }
}

#[cfg(not(target_family = "wasm"))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_single_bytes_entry(
    canonical_path: &Path,
    data: &crate::face::FontData,
    stamp: Option<FileStamp>,
    limits: &FontLimits,
    stats: &mut CatalogStats,
    descriptors: &mut HashSet<DescriptorDigest>,
    hashes: &mut ScanHashes,
    primary_names: bool,
    lazy_hashing: bool,
    existing_scanned_faces: usize,
    control: &dyn Checkpoint,
) -> Result<ScannedFileEntry, Error> {
    let mut scan = Scan {
        limits,
        stats,
        descriptors,
        primary_names,
        hashes,
        control,
        lazy_hashing,
        faces: Vec::new(),
        existing_scanned_faces,
        fingerprint: Sha256::new(),
        buffer: Vec::new(),
    };
    scan.file_from_explicit_bytes(canonical_path, data, stamp)
}

#[cfg(not(target_family = "wasm"))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_single_file_entry(
    canonical_path: &Path,
    limits: &FontLimits,
    stats: &mut CatalogStats,
    descriptors: &mut HashSet<DescriptorDigest>,
    hashes: &mut ScanHashes,
    primary_names: bool,
    lazy_hashing: bool,
    existing_scanned_faces: usize,
    control: &dyn Checkpoint,
) -> Result<ScannedFileEntry, Error> {
    let mut scan = Scan {
        limits,
        stats,
        descriptors,
        primary_names,
        hashes,
        control,
        lazy_hashing,
        faces: Vec::new(),
        existing_scanned_faces,
        fingerprint: Sha256::new(),
        buffer: Vec::new(),
    };
    scan.file_entry(canonical_path)
}

#[cfg(not(target_family = "wasm"))]
struct Scan<'a> {
    limits: &'a FontLimits,
    stats: &'a mut CatalogStats,
    descriptors: &'a mut HashSet<DescriptorDigest>,
    primary_names: bool,
    control: &'a dyn Checkpoint,
    lazy_hashing: bool,
    faces: Vec<ScannedFace>,
    existing_scanned_faces: usize,
    hashes: &'a mut ScanHashes,
    fingerprint: Sha256,
    buffer: Vec<u8>,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn apply_probed_file_summary(
    entry: &mut ScannedFileEntry,
    summary: ProbedFileSummary,
    lazy_hashing: bool,
    limits: &FontLimits,
    stats: &mut CatalogStats,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<(), Error> {
    control.check(stage)?;
    stats.system_files = stats.system_files.saturating_add(1);
    check_limit(
        ResourceKind::SystemFiles,
        stats.system_files,
        limits.max_system_files,
    )?;
    if summary.oversized {
        stats.skipped_oversized_files = stats.skipped_oversized_files.saturating_add(1);
        entry.oversized = true;
        entry.digest = None;
        entry.digest_is_full = false;
        entry.file_len = summary.file_len;
        entry.stamp = summary.stamp;
        entry.published_faces.clear();
        entry.shadowed_descriptors.clear();
        entry.skipped_as_duplicate_digest = false;
        return Ok(());
    }
    if !lazy_hashing && let Some(len) = summary.file_len {
        let byte_len = usize::try_from(len).unwrap_or(usize::MAX);
        let next_scan_bytes = stats.system_scan_bytes.saturating_add(byte_len);
        check_limit(
            ResourceKind::SystemScanBytes,
            next_scan_bytes,
            limits.max_system_scan_bytes,
        )?;
        stats.system_scan_bytes = next_scan_bytes;
    }
    entry.oversized = false;
    entry.digest = summary.digest;
    entry.digest_is_full = summary.digest_is_full;
    entry.file_len = summary.file_len;
    entry.stamp = summary.stamp;
    entry.published_faces.clear();
    entry.shadowed_descriptors.clear();
    entry.skipped_as_duplicate_digest = summary.digest.is_some();
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
impl Scan<'_> {
    fn metadata(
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

    fn file_entry(&mut self, path: &Path) -> Result<ScannedFileEntry, Error> {
        if self.lazy_hashing {
            self.file_lazy(path)
        } else {
            self.file_eager(path)
        }
    }

    fn replay_cached_entry(
        &mut self,
        path: &Path,
        cached: crate::scan_cache::CachedFileEntry,
    ) -> Result<ScannedFileEntry, Error> {
        self.control.check(Stage::Discovery)?;
        verify_font_file(path, self.control, Stage::Discovery)?;
        self.stats.system_files = self.stats.system_files.saturating_add(1);
        check_limit(
            ResourceKind::SystemFiles,
            self.stats.system_files,
            self.limits.max_system_files,
        )?;
        let limit_u64 = self.limits.max_single_source_bytes as u64;
        if cached.oversized || cached.stamp.len > limit_u64 {
            self.stats.skipped_oversized_files =
                self.stats.skipped_oversized_files.saturating_add(1);
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: true,
                digest: None,
                digest_is_full: false,
                file_len: Some(cached.stamp.len),
                stamp: Some(cached.stamp),
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        }
        if let Some(digest_key) = cached.digest {
            let inserted = if cached.digest_is_full {
                self.hashes.insert_full(digest_key, cached.file_len)
            } else {
                self.hashes.probe.insert(digest_key)
            };
            if !inserted {
                return Ok(ScannedFileEntry {
                    canonical_path: path.to_owned(),
                    oversized: false,
                    digest: Some(digest_key),
                    digest_is_full: cached.digest_is_full,
                    file_len: cached.file_len,
                    stamp: Some(cached.stamp),
                    published_faces: Vec::new(),
                    shadowed_descriptors: Vec::new(),
                    skipped_as_duplicate_digest: true,
                });
            }
        }
        let mut published_faces = Vec::with_capacity(cached.faces.len());
        let mut shadowed_descriptors = Vec::new();
        let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
        for face in cached.faces {
            self.control.check(Stage::Discovery)?;
            let desc = Descriptor::of(&face.metadata).digest();
            if !self.descriptors.insert(desc) {
                if !local_published.contains(&desc) && !shadowed_descriptors.contains(&desc) {
                    self.stats.metadata_bytes = self
                        .stats
                        .metadata_bytes
                        .saturating_add(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes,
                        self.limits.max_metadata_bytes,
                    )?;
                    shadowed_descriptors.push(desc);
                }
                continue;
            }
            check_limit(
                ResourceKind::SystemFaces,
                self.stats
                    .initial_faces
                    .saturating_add(self.existing_scanned_faces)
                    .saturating_add(self.faces.len())
                    .saturating_add(1),
                self.limits.max_system_faces,
            )?;
            self.stats.system_cmap_bytes = checked_cmap_bytes(
                &face.cmap,
                self.control,
                Stage::Discovery,
                self.stats.system_cmap_bytes,
                self.limits,
            )?;
            self.stats.metadata_bytes = self
                .stats
                .metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(face.metadata.heap_bytes())
                .saturating_add(face.extra_post_script_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                self.stats.metadata_bytes,
                self.limits.max_metadata_bytes,
            )?;
            self.fingerprint.update(face.digest.fingerprint_digest());
            self.fingerprint.update(face.face_index.to_be_bytes());
            local_published.insert(desc);
            published_faces.push(face.clone());
            self.faces.push(face);
        }
        Ok(ScannedFileEntry {
            canonical_path: path.to_owned(),
            oversized: false,
            digest: cached.digest,
            digest_is_full: cached.digest_is_full,
            file_len: cached.file_len,
            stamp: Some(cached.stamp),
            published_faces,
            shadowed_descriptors,
            skipped_as_duplicate_digest: false,
        })
    }

    fn entry_from_probed_summary(
        &mut self,
        path: &Path,
        summary: ProbedFileSummary,
    ) -> Result<ScannedFileEntry, Error> {
        let mut entry = ScannedFileEntry {
            canonical_path: path.to_owned(),
            oversized: false,
            digest: None,
            digest_is_full: false,
            file_len: None,
            stamp: None,
            published_faces: Vec::new(),
            shadowed_descriptors: Vec::new(),
            skipped_as_duplicate_digest: false,
        };
        apply_probed_file_summary(
            &mut entry,
            summary,
            self.lazy_hashing,
            self.limits,
            self.stats,
            self.control,
            Stage::Discovery,
        )?;
        Ok(entry)
    }

    fn file_eager(&mut self, path: &Path) -> Result<ScannedFileEntry, Error> {
        self.control.check(Stage::Discovery)?;
        verify_font_file(path, self.control, Stage::Discovery)?;
        self.stats.system_files = self.stats.system_files.saturating_add(1);
        check_limit(
            ResourceKind::SystemFiles,
            self.stats.system_files,
            self.limits.max_system_files,
        )?;
        let (file, len) = open_font_file(path)?;
        self.file_eager_opened(path, file, len)
    }

    fn file_from_explicit_bytes(
        &mut self,
        path: &Path,
        data: &crate::face::FontData,
        stamp: Option<FileStamp>,
    ) -> Result<ScannedFileEntry, Error> {
        self.control.check(Stage::Discovery)?;
        self.stats.system_files = self.stats.system_files.saturating_add(1);
        check_limit(
            ResourceKind::SystemFiles,
            self.stats.system_files,
            self.limits.max_system_files,
        )?;
        let bytes = data.as_bytes();
        let len = bytes.len() as u64;
        if len > self.limits.max_single_source_bytes as u64 {
            self.stats.skipped_oversized_files =
                self.stats.skipped_oversized_files.saturating_add(1);
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: true,
                digest: None,
                digest_is_full: false,
                file_len: Some(len),
                stamp,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        }
        if !self.lazy_hashing {
            let next_scan_bytes = self.stats.system_scan_bytes.saturating_add(bytes.len());
            check_limit(
                ResourceKind::SystemScanBytes,
                next_scan_bytes,
                self.limits.max_system_scan_bytes,
            )?;
            self.stats.system_scan_bytes = next_scan_bytes;
        }
        let hash = data.content_digest();
        self.index_bytes(path, bytes, hash, stamp)
    }

    fn file_eager_opened(
        &mut self,
        path: &Path,
        mut file: fs::File,
        len: u64,
    ) -> Result<ScannedFileEntry, Error> {
        const EAGER_STREAM_THRESHOLD_BYTES: u64 = 2 * 1024 * 1024;
        let limits = self.limits;
        let stamp = FileStamp::of_file(&file);
        if len > limits.max_single_source_bytes as u64 {
            self.stats.skipped_oversized_files =
                self.stats.skipped_oversized_files.saturating_add(1);
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: true,
                digest: None,
                digest_is_full: false,
                file_len: Some(len),
                stamp,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        }
        if len > EAGER_STREAM_THRESHOLD_BYTES {
            return self.file_eager_streamed(path, file, len, stamp);
        }
        let max_scan_remaining = limits
            .max_system_scan_bytes
            .saturating_sub(self.stats.system_scan_bytes);
        let single_limit = limits.max_single_source_bytes.min(max_scan_remaining);
        let single_capped = limits.max_single_source_bytes < max_scan_remaining;
        let read_budget = FontByteBudget::new(
            ResourceKind::SystemScanBytes,
            if single_capped {
                0
            } else {
                self.stats.system_scan_bytes
            },
            if single_capped {
                single_limit
            } else {
                limits.max_system_scan_bytes
            },
        );
        match read_bounded_file(
            path,
            &mut file,
            len,
            read_budget,
            self.control,
            Stage::Discovery,
            &mut self.buffer,
        ) {
            Ok(()) => {}
            Err(Error::Limit(limit))
                if single_capped
                    && limit.resource == ResourceKind::SystemScanBytes
                    && limit.limit == single_limit =>
            {
                // Charge any bytes already read before the growing file exceeded the single-file cap.
                self.stats.system_scan_bytes = self
                    .stats
                    .system_scan_bytes
                    .saturating_add(self.buffer.len());
                self.stats.skipped_oversized_files =
                    self.stats.skipped_oversized_files.saturating_add(1);
                return Ok(ScannedFileEntry {
                    canonical_path: path.to_owned(),
                    oversized: true,
                    digest: None,
                    digest_is_full: false,
                    file_len: Some(len),
                    stamp,
                    published_faces: Vec::new(),
                    shadowed_descriptors: Vec::new(),
                    skipped_as_duplicate_digest: false,
                });
            }
            Err(error) => return Err(error),
        }
        self.stats.system_scan_bytes += self.buffer.len();
        let hash = digest(&self.buffer, self.control, Stage::Discovery)?;
        let buffer = std::mem::take(&mut self.buffer);
        let result = self.index_bytes(path, &buffer, hash, stamp);
        if buffer.capacity() <= EAGER_STREAM_THRESHOLD_BYTES as usize {
            self.buffer = buffer;
        }
        result
    }

    /// Streams a large (`> 2 MiB`) font during eager scanning using a fixed 64 KiB SHA-256 buffer
    /// plus bounded positional metadata/cmap table reads so multi-hundred-megabyte collections
    /// (such as 183 MiB `Apple Color Emoji.ttc`) never spike peak RAM while producing bit-for-bit
    /// identical full digests, face descriptors, and scan-byte accounting.
    fn file_eager_streamed(
        &mut self,
        path: &Path,
        mut file: fs::File,
        len: u64,
        stamp: Option<FileStamp>,
    ) -> Result<ScannedFileEntry, Error> {
        let limits = self.limits;
        let max_scan_remaining = limits
            .max_system_scan_bytes
            .saturating_sub(self.stats.system_scan_bytes);
        let single_capped = limits.max_single_source_bytes < max_scan_remaining;
        if !single_capped && len > max_scan_remaining as u64 {
            let actual = usize::try_from(len).map_or(usize::MAX, |bytes| {
                self.stats.system_scan_bytes.saturating_add(bytes)
            });
            return Err(Error::Limit(crate::budget::LimitExceeded {
                resource: ResourceKind::SystemScanBytes,
                actual,
                limit: limits.max_system_scan_bytes,
            }));
        }

        // Stream full-file SHA-256 through a fixed 64 KiB stack buffer.
        file.seek(SeekFrom::Start(0))
            .map_err(|error| io_error(path, error))?;
        let mut hasher = Sha256::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut total_read = 0usize;
        loop {
            self.control.check(Stage::Discovery)?;
            let read = match file.read(&mut chunk) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_error(path, error)),
            };
            if read == 0 {
                break;
            }
            let next_total = total_read.saturating_add(read);
            if next_total > limits.max_single_source_bytes {
                if single_capped {
                    self.stats.system_scan_bytes =
                        self.stats.system_scan_bytes.saturating_add(total_read);
                    self.stats.skipped_oversized_files =
                        self.stats.skipped_oversized_files.saturating_add(1);
                    return Ok(ScannedFileEntry {
                        canonical_path: path.to_owned(),
                        oversized: true,
                        digest: None,
                        digest_is_full: false,
                        file_len: Some(len),
                        stamp,
                        published_faces: Vec::new(),
                        shadowed_descriptors: Vec::new(),
                        skipped_as_duplicate_digest: false,
                    });
                }
                let actual = self.stats.system_scan_bytes.saturating_add(next_total);
                return Err(Error::Limit(crate::budget::LimitExceeded {
                    resource: ResourceKind::SystemScanBytes,
                    actual,
                    limit: limits.max_system_scan_bytes,
                }));
            }
            let next_scan = self.stats.system_scan_bytes.saturating_add(next_total);
            check_limit(
                ResourceKind::SystemScanBytes,
                next_scan,
                limits.max_system_scan_bytes,
            )?;
            hasher.update(&chunk[..read]);
            total_read = next_total;
        }
        self.stats.system_scan_bytes = self.stats.system_scan_bytes.saturating_add(total_read);
        let actual_len = total_read as u64;
        let hash: ContentDigest = hasher.finalize().into();

        if stamp.is_none() || FileStamp::of_file(&file) != stamp {
            return Err(source_changed(
                path,
                "font changed while hashing during discovery",
            ));
        }

        if !self.hashes.insert_full(hash, Some(actual_len)) {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: Some(hash),
                digest_is_full: true,
                file_len: Some(actual_len),
                stamp,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: true,
            });
        }

        if actual_len < 12 {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: Some(hash),
                digest_is_full: true,
                file_len: Some(actual_len),
                stamp,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        }

        // Probe only compact metadata and cmap tables using a local counter capped at the
        // file's length (already charged to `system_scan_bytes` above).
        let mut probed_bytes = 0usize;
        let mut reader = LazyFileReader {
            path,
            file: &mut file,
            len: actual_len,
            scan_bytes: &mut probed_bytes,
            max_scan_bytes: limits.max_single_source_bytes,
            control: self.control,
        };
        let mut header = [0u8; 12];
        reader.read_at(0, &mut header)?;
        let face_offsets: Vec<u64> = if &header[..4] == b"ttcf" {
            let info = match crate::sfnt::read_ttc_directory_header(&header, actual_len, |pos| {
                let mut word = [0u8; 4];
                reader.read_at(pos, &mut word)?;
                Ok(be_u32(&word))
            }) {
                Ok(info) => info,
                Err(crate::sfnt::TtcError::Invalid(_)) => {
                    return Ok(ScannedFileEntry {
                        canonical_path: path.to_owned(),
                        oversized: false,
                        digest: Some(hash),
                        digest_is_full: true,
                        file_len: Some(actual_len),
                        stamp,
                        published_faces: Vec::new(),
                        shadowed_descriptors: Vec::new(),
                        skipped_as_duplicate_digest: false,
                    });
                }
                Err(crate::sfnt::TtcError::Reader(err)) => return Err(err),
            };
            check_limit(
                ResourceKind::SystemFaces,
                info.count as usize,
                limits.max_system_faces,
            )?;
            let offsets_len = (info.count as usize).saturating_mul(4);
            if info.count == 0 || info.offsets_start.saturating_add(offsets_len as u64) > actual_len
            {
                return Ok(ScannedFileEntry {
                    canonical_path: path.to_owned(),
                    oversized: false,
                    digest: Some(hash),
                    digest_is_full: true,
                    file_len: Some(actual_len),
                    stamp,
                    published_faces: Vec::new(),
                    shadowed_descriptors: Vec::new(),
                    skipped_as_duplicate_digest: false,
                });
            }
            let offset_bytes = reader.read_vec(info.offsets_start, offsets_len)?;
            let mut offsets = Vec::new();
            offsets
                .try_reserve_exact(info.count as usize)
                .map_err(|error| crate::error::source_error(path, error))?;
            for word in offset_bytes.as_chunks::<4>().0 {
                offsets.push(u64::from(u32::from_be_bytes(*word)));
            }
            offsets
        } else if is_sfnt_tag(&header[..4]) {
            check_limit(ResourceKind::SystemFaces, 1, limits.max_system_faces)?;
            vec![0]
        } else {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: Some(hash),
                digest_is_full: true,
                file_len: Some(actual_len),
                stamp,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        };

        enum ProbedEagerCmap {
            Absent,
            Loaded {
                offset: u64,
                bytes: Arc<[u8]>,
            },
            Oversized {
                len: usize,
                resource: ResourceKind,
                limit: usize,
            },
        }

        #[derive(Clone, Copy)]
        struct EagerCmapLimitExceeded {
            resource: ResourceKind,
            table_len: usize,
            limit: usize,
        }

        struct PendingEagerFace {
            index: u32,
            metadata: FaceMetadata,
            extra_post_script_names: Arc<[String]>,
            cmap: Arc<[u8]>,
            cmap_exceeded: Option<EagerCmapLimitExceeded>,
            glyph_count: u16,
            #[cfg(feature = "cluster-fallback")]
            os2: Option<[u8; 78]>,
        }

        enum CachedProbedTable {
            Absent,
            Present(Arc<[u8]>),
            TooLarge,
        }

        struct ProbedTableCache {
            entries: HashMap<(u64, usize), Arc<[u8]>>,
            cached_bytes: usize,
            max_cache_bytes: usize,
        }

        impl ProbedTableCache {
            fn read_range(
                &mut self,
                reader: &mut LazyFileReader<'_>,
                offset: u64,
                len: usize,
            ) -> Result<Arc<[u8]>, Error> {
                let key = (offset, len);
                if let Some(cached) = self.entries.get(&key) {
                    return Ok(Arc::clone(cached));
                }
                let bytes: Arc<[u8]> = Arc::from(reader.read_vec(offset, len)?);
                if self.cached_bytes.saturating_add(len) <= self.max_cache_bytes {
                    self.cached_bytes = self.cached_bytes.saturating_add(len);
                    self.entries.insert(key, Arc::clone(&bytes));
                }
                Ok(bytes)
            }

            fn read_table_prefix(
                &mut self,
                reader: &mut LazyFileReader<'_>,
                dir: &[u8],
                tag: &[u8; 4],
                max_len: usize,
            ) -> Result<Option<Arc<[u8]>>, Error> {
                let Some((offset, table_len)) = find_table(dir, tag) else {
                    return Ok(None);
                };
                let to_read = table_len.min(max_len);
                if to_read == 0 || offset.saturating_add(to_read as u64) > reader.len {
                    return Ok(None);
                }
                self.read_range(reader, offset, to_read).map(Some)
            }

            fn read_table_bounded(
                &mut self,
                reader: &mut LazyFileReader<'_>,
                dir: &[u8],
                tag: &[u8; 4],
                max_len: usize,
            ) -> Result<CachedProbedTable, Error> {
                let Some((offset, table_len)) = find_table(dir, tag) else {
                    return Ok(CachedProbedTable::Absent);
                };
                if table_len > max_len {
                    return Ok(CachedProbedTable::TooLarge);
                }
                if table_len == 0 || offset.saturating_add(table_len as u64) > reader.len {
                    return Ok(CachedProbedTable::Absent);
                }
                self.read_range(reader, offset, table_len)
                    .map(CachedProbedTable::Present)
            }
        }

        let primary_names = self.primary_names;
        let base_cmap_bytes = self.stats.system_cmap_bytes;
        let mut pending = Vec::new();
        let mut pending_descriptors: HashSet<DescriptorDigest> = HashSet::new();
        let mut shadowed_descriptors: Vec<DescriptorDigest> = Vec::new();
        let mut pending_cmap_bytes = 0usize;
        let mut pending_metadata_bytes = 0usize;
        let mut fallback_to_full_buffer = false;
        let mut shared_cmaps: HashMap<(u64, usize), Arc<[u8]>> = HashMap::new();
        let mut table_cache = ProbedTableCache {
            entries: HashMap::new(),
            cached_bytes: 0,
            max_cache_bytes: limits.max_single_source_bytes.min(16 * 1024 * 1024),
        };

        for (idx, face_offset) in face_offsets.into_iter().enumerate() {
            self.control.check(Stage::Discovery)?;
            let index = idx as u32;
            if face_offset.saturating_add(12) > actual_len {
                continue;
            }
            let mut sfnt_header = [0u8; 12];
            reader.read_at(face_offset, &mut sfnt_header)?;
            if !is_sfnt_tag(&sfnt_header[..4]) {
                continue;
            }
            let num_tables = usize::from(u16::from_be_bytes([sfnt_header[4], sfnt_header[5]]));
            let dir_len = num_tables.saturating_mul(16);
            if face_offset
                .saturating_add(12)
                .saturating_add(dir_len as u64)
                > actual_len
            {
                continue;
            }
            let dir = table_cache.read_range(&mut reader, face_offset + 12, dir_len)?;
            // Avoid eagerly allocating a Vec for cmap tables exceeding either the single-table
            // or cumulative cmap budgets (mirroring `file_lazy`).
            let probed_cmap = match find_table(&dir, b"cmap") {
                Some((_, table_len)) if table_len > MAX_PROBED_CMAP_BYTES => {
                    fallback_to_full_buffer = true;
                    break;
                }
                Some((offset, table_len))
                    if table_len > 0 && offset.saturating_add(table_len as u64) <= actual_len =>
                {
                    let projected = base_cmap_bytes
                        .saturating_add(pending_cmap_bytes)
                        .saturating_add(table_len);
                    let exceeded = if table_len > limits.max_system_cmap_table_bytes {
                        Some((
                            ResourceKind::SystemCmapTableBytes,
                            limits.max_system_cmap_table_bytes,
                        ))
                    } else if projected > limits.max_system_cmap_bytes {
                        Some((ResourceKind::SystemCmapBytes, limits.max_system_cmap_bytes))
                    } else {
                        None
                    };
                    if let Some((resource, limit)) = exceeded {
                        ProbedEagerCmap::Oversized {
                            len: table_len,
                            resource,
                            limit,
                        }
                    } else {
                        let bytes = if let Some(cached) = shared_cmaps.get(&(offset, table_len)) {
                            Arc::clone(cached)
                        } else {
                            table_cache.read_range(&mut reader, offset, table_len)?
                        };
                        ProbedEagerCmap::Loaded { offset, bytes }
                    }
                }
                _ => ProbedEagerCmap::Absent,
            };
            let head = table_cache.read_table_prefix(&mut reader, &dir, b"head", 54)?;
            let hhea = table_cache.read_table_prefix(&mut reader, &dir, b"hhea", 36)?;
            let maxp = table_cache.read_table_prefix(&mut reader, &dir, b"maxp", 32)?;
            let hmtx = match table_cache.read_table_bounded(
                &mut reader,
                &dir,
                b"hmtx",
                MAX_PROBED_HMTX_BYTES,
            )? {
                CachedProbedTable::Absent => None,
                CachedProbedTable::Present(t) => Some(t),
                CachedProbedTable::TooLarge => {
                    fallback_to_full_buffer = true;
                    break;
                }
            };
            let name = match table_cache.read_table_bounded(
                &mut reader,
                &dir,
                b"name",
                MAX_PROBED_NAME_BYTES,
            )? {
                CachedProbedTable::Absent => None,
                CachedProbedTable::Present(t) => Some(t),
                CachedProbedTable::TooLarge => {
                    fallback_to_full_buffer = true;
                    break;
                }
            };
            let os2 = table_cache.read_table_prefix(&mut reader, &dir, b"OS/2", 100)?;
            let post = table_cache.read_table_prefix(&mut reader, &dir, b"post", 32)?;
            let fvar = match table_cache.read_table_bounded(
                &mut reader,
                &dir,
                b"fvar",
                MAX_PROBED_FVAR_BYTES,
            )? {
                CachedProbedTable::Absent => None,
                CachedProbedTable::Present(t) => Some(t),
                CachedProbedTable::TooLarge => {
                    fallback_to_full_buffer = true;
                    break;
                }
            };
            let cmap_loaded = match &probed_cmap {
                ProbedEagerCmap::Loaded { bytes, .. } => Some(bytes.as_ref()),
                ProbedEagerCmap::Absent | ProbedEagerCmap::Oversized { .. } => None,
            };
            let parsed = match (head.as_deref(), hhea.as_deref(), maxp.as_deref()) {
                (Some(head), Some(hhea), Some(maxp)) => crate::sfnt::ParsedFace::from_raw_tables(
                    head,
                    hhea,
                    maxp,
                    hmtx.as_deref(),
                    cmap_loaded,
                    os2.as_deref(),
                    post.as_deref(),
                )
                .ok(),
                _ => None,
            };
            let Some(metadata) = FaceMetadata::parse_probed(
                primary_names,
                parsed.as_ref(),
                head.as_deref(),
                name.as_deref(),
                os2.as_deref(),
                post.as_deref(),
                fvar.as_deref(),
                crate::face::ColorTableFlags::from_raw_directory(&dir),
                self.stats
                    .metadata_bytes
                    .saturating_add(pending_metadata_bytes),
                limits.max_metadata_bytes,
                self.control,
                Stage::Discovery,
            )?
            else {
                continue;
            };
            let desc = Descriptor::of(&metadata).digest();
            if pending_descriptors.contains(&desc) {
                continue;
            }
            if self.descriptors.contains(&desc) {
                if !shadowed_descriptors.contains(&desc) {
                    let next_meta = self
                        .stats
                        .metadata_bytes
                        .saturating_add(pending_metadata_bytes)
                        .saturating_add(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        next_meta,
                        limits.max_metadata_bytes,
                    )?;
                    pending_metadata_bytes = next_meta.saturating_sub(self.stats.metadata_bytes);
                    shadowed_descriptors.push(desc);
                }
                continue;
            }
            pending_descriptors.insert(desc);
            let mut meta_used = self
                .stats
                .metadata_bytes
                .saturating_add(pending_metadata_bytes)
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(metadata.heap_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                meta_used,
                limits.max_metadata_bytes,
            )?;
            let extra_post_script_names = name
                .as_deref()
                .and_then(crate::names::Records::parse)
                .map(|records| {
                    records.extra_post_script_names(
                        metadata.post_script_name.as_deref(),
                        &mut meta_used,
                        limits.max_metadata_bytes,
                        self.control,
                        Stage::Discovery,
                    )
                })
                .transpose()?
                .unwrap_or_default();
            pending_metadata_bytes = meta_used.saturating_sub(self.stats.metadata_bytes);
            let glyph_count = parsed
                .as_ref()
                .map_or(0, crate::sfnt::ParsedFace::number_of_glyphs);
            let has_parsed = parsed.is_some();
            let (cmap, cmap_exceeded) = if has_parsed {
                match probed_cmap {
                    ProbedEagerCmap::Loaded { offset, bytes } => {
                        shared_cmaps
                            .entry((offset, bytes.len()))
                            .or_insert_with(|| Arc::clone(&bytes));
                        (bytes, None)
                    }
                    ProbedEagerCmap::Oversized {
                        len,
                        resource,
                        limit,
                    } => (
                        Arc::from(&[][..]),
                        Some(EagerCmapLimitExceeded {
                            resource,
                            table_len: len,
                            limit,
                        }),
                    ),
                    ProbedEagerCmap::Absent => (Arc::from(&[][..]), None),
                }
            } else {
                (Arc::from(&[][..]), None)
            };
            if cmap_exceeded.is_none() {
                pending_cmap_bytes = pending_cmap_bytes.saturating_add(cmap.len());
            }
            #[cfg(feature = "cluster-fallback")]
            let os2_prefix = os2
                .as_deref()
                .and_then(|table| table.first_chunk::<78>())
                .copied();
            pending.push(PendingEagerFace {
                index,
                metadata,
                extra_post_script_names: Arc::from(extra_post_script_names),
                cmap,
                cmap_exceeded,
                glyph_count,
                #[cfg(feature = "cluster-fallback")]
                os2: os2_prefix,
            });
        }
        drop(table_cache);

        if fallback_to_full_buffer {
            drop(pending);
            drop(shared_cmaps);
            file.seek(SeekFrom::Start(0))
                .map_err(|error| io_error(path, error))?;
            let mut full = Vec::new();
            let full_budget = FontByteBudget::new(
                ResourceKind::SystemScanBytes,
                0,
                limits.max_single_source_bytes,
            );
            read_bounded_file(
                path,
                &mut file,
                actual_len,
                full_budget,
                self.control,
                Stage::Discovery,
                &mut full,
            )?;
            if FileStamp::of_file(&file) != stamp {
                return Err(source_changed(
                    path,
                    "font changed while reading full fallback during discovery",
                ));
            }
            return self.index_bytes_after_dedup(path, &full, hash, stamp);
        }

        if FileStamp::of_file(&file) != stamp {
            return Err(source_changed(
                path,
                "font changed while probing tables during discovery",
            ));
        }

        if !shadowed_descriptors.is_empty() {
            self.stats.metadata_bytes = self.stats.metadata_bytes.saturating_add(
                shadowed_descriptors
                    .len()
                    .saturating_mul(size_of::<DescriptorDigest>()),
            );
            check_limit(
                ResourceKind::MetadataBytes,
                self.stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
        }
        let mut published_faces = Vec::with_capacity(pending.len());
        let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
        for member in pending {
            self.control.check(Stage::Discovery)?;
            let desc = Descriptor::of(&member.metadata).digest();
            if !self.descriptors.insert(desc) {
                if !local_published.contains(&desc) && !shadowed_descriptors.contains(&desc) {
                    self.stats.metadata_bytes = self
                        .stats
                        .metadata_bytes
                        .saturating_add(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes,
                        limits.max_metadata_bytes,
                    )?;
                    shadowed_descriptors.push(desc);
                }
                continue;
            }
            local_published.insert(desc);
            check_limit(
                ResourceKind::SystemFaces,
                self.stats
                    .initial_faces
                    .saturating_add(self.existing_scanned_faces)
                    .saturating_add(self.faces.len())
                    .saturating_add(1),
                limits.max_system_faces,
            )?;
            if let Some(exceeded) = member.cmap_exceeded {
                let actual = match exceeded.resource {
                    ResourceKind::SystemCmapBytes => self
                        .stats
                        .system_cmap_bytes
                        .saturating_add(exceeded.table_len),
                    _ => exceeded.table_len,
                };
                check_limit(exceeded.resource, actual, exceeded.limit)?;
            }
            self.stats.system_cmap_bytes = checked_cmap_bytes(
                &member.cmap,
                self.control,
                Stage::Discovery,
                self.stats.system_cmap_bytes,
                limits,
            )?;
            self.stats.metadata_bytes = self
                .stats
                .metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(member.metadata.heap_bytes())
                .saturating_add(extra_post_script_bytes(&member.extra_post_script_names));
            check_limit(
                ResourceKind::MetadataBytes,
                self.stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            let scanned_face = ScannedFace {
                provenance: FaceProvenance::SystemScan(path.to_owned()),
                face_index: member.index,
                stamp,
                probe: None,
                digest: ScannedDigest::Full(hash),
                metadata: Arc::new(member.metadata),
                extra_post_script_names: member.extra_post_script_names,
                cmap: member.cmap,
                glyph_count: member.glyph_count,
                #[cfg(feature = "cluster-fallback")]
                os2: member.os2,
            };
            published_faces.push(scanned_face.clone());
            self.faces.push(scanned_face);
            self.fingerprint.update(hash);
            self.fingerprint.update(member.index.to_be_bytes());
        }
        Ok(ScannedFileEntry {
            canonical_path: path.to_owned(),
            oversized: false,
            digest: Some(hash),
            digest_is_full: true,
            file_len: Some(actual_len),
            stamp,
            published_faces,
            shadowed_descriptors,
            skipped_as_duplicate_digest: false,
        })
    }

    fn index_bytes(
        &mut self,
        path: &Path,
        bytes: &[u8],
        hash: ContentDigest,
        stamp: Option<FileStamp>,
    ) -> Result<ScannedFileEntry, Error> {
        let actual_len = bytes.len() as u64;
        if !self.hashes.insert_full(hash, Some(actual_len)) {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: Some(hash),
                digest_is_full: true,
                file_len: Some(actual_len),
                stamp,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: true,
            });
        }
        self.index_bytes_after_dedup(path, bytes, hash, stamp)
    }

    fn index_bytes_after_dedup(
        &mut self,
        path: &Path,
        bytes: &[u8],
        hash: ContentDigest,
        stamp: Option<FileStamp>,
    ) -> Result<ScannedFileEntry, Error> {
        let limits = self.limits;
        let actual_len = bytes.len() as u64;
        let count = face_count(bytes);
        // Validate single-collection declared cardinality before iterating, and enforce the
        // cumulative `max_system_faces` ceiling per deduplicated face published below.
        check_limit(
            ResourceKind::SystemFaces,
            count as usize,
            limits.max_system_faces,
        )?;
        let mut published_faces = Vec::new();
        let mut shadowed_descriptors = Vec::new();
        let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
        for index in 0..count {
            self.control.check(Stage::Discovery)?;
            let parsed = crate::sfnt::ParsedFace::parse(bytes, index).ok();
            let raw;
            let raw = if let Some(raw_face) = parsed.as_ref().and_then(|face| face.raw_face()) {
                raw_face
            } else if let Ok(tables) = crate::sfnt::RawFace::parse(bytes, index) {
                raw = tables;
                &raw
            } else {
                continue;
            };
            let Some(metadata) = self.metadata(raw, parsed.as_ref(), Stage::Discovery)? else {
                continue;
            };
            let desc = Descriptor::of(&metadata).digest();
            if !self.descriptors.insert(desc) {
                if !local_published.contains(&desc) && !shadowed_descriptors.contains(&desc) {
                    self.stats.metadata_bytes = self
                        .stats
                        .metadata_bytes
                        .saturating_add(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes,
                        limits.max_metadata_bytes,
                    )?;
                    shadowed_descriptors.push(desc);
                }
                continue;
            }
            local_published.insert(desc);
            check_limit(
                ResourceKind::SystemFaces,
                self.stats
                    .initial_faces
                    .saturating_add(self.existing_scanned_faces)
                    .saturating_add(self.faces.len())
                    .saturating_add(1),
                limits.max_system_faces,
            )?;
            let cmap = parsed.as_ref().map(cmap_table).unwrap_or_default();
            self.stats.system_cmap_bytes = checked_cmap_bytes(
                cmap,
                self.control,
                Stage::Discovery,
                self.stats.system_cmap_bytes,
                limits,
            )?;
            let mut meta_used = self
                .stats
                .metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(metadata.heap_bytes());
            let extra_post_script_names = raw
                .table(b"name")
                .and_then(crate::names::Records::parse)
                .map(|records| {
                    records.extra_post_script_names(
                        metadata.post_script_name.as_deref(),
                        &mut meta_used,
                        limits.max_metadata_bytes,
                        self.control,
                        Stage::Discovery,
                    )
                })
                .transpose()?
                .unwrap_or_default();
            self.stats.metadata_bytes = meta_used;
            let scanned_face = ScannedFace {
                provenance: FaceProvenance::SystemScan(path.to_owned()),
                face_index: index,
                stamp,
                probe: None,
                digest: ScannedDigest::Full(hash),
                metadata: Arc::new(metadata),
                extra_post_script_names: Arc::from(extra_post_script_names),
                cmap: Arc::from(cmap),
                glyph_count: parsed
                    .as_ref()
                    .map_or(0, crate::sfnt::ParsedFace::number_of_glyphs),
                #[cfg(feature = "cluster-fallback")]
                os2: raw
                    .table(b"OS/2")
                    .and_then(|table| table.first_chunk::<78>())
                    .copied(),
            };
            published_faces.push(scanned_face.clone());
            self.faces.push(scanned_face);
            self.fingerprint.update(hash);
            self.fingerprint.update(index.to_be_bytes());
        }
        Ok(ScannedFileEntry {
            canonical_path: path.to_owned(),
            oversized: false,
            digest: Some(hash),
            digest_is_full: true,
            file_len: Some(actual_len),
            stamp,
            published_faces,
            shadowed_descriptors,
            skipped_as_duplicate_digest: false,
        })
    }

    fn file_lazy(&mut self, path: &Path) -> Result<ScannedFileEntry, Error> {
        self.control.check(Stage::Discovery)?;
        let limits = self.limits;
        verify_font_file(path, self.control, Stage::Discovery)?;
        self.stats.system_files = self.stats.system_files.saturating_add(1);
        check_limit(
            ResourceKind::SystemFiles,
            self.stats.system_files,
            limits.max_system_files,
        )?;
        let (mut file, len) = open_font_file(path)?;
        let stamp_before = FileStamp::of_file(&file);
        if len > limits.max_single_source_bytes as u64 {
            self.stats.skipped_oversized_files =
                self.stats.skipped_oversized_files.saturating_add(1);
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: true,
                digest: None,
                digest_is_full: false,
                file_len: Some(len),
                stamp: stamp_before,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        }
        if len < 12 {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: None,
                digest_is_full: false,
                file_len: Some(len),
                stamp: stamp_before,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        }
        let primary_names = self.primary_names;
        let base_cmap_bytes = self.stats.system_cmap_bytes;

        let mut reader = LazyFileReader {
            path,
            file: &mut file,
            len,
            scan_bytes: &mut self.stats.system_scan_bytes,
            max_scan_bytes: limits.max_system_scan_bytes,
            control: self.control,
        };
        let mut header = [0u8; 12];
        reader.read_at(0, &mut header)?;
        let mut probe_hasher = Sha256::new();
        probe_hasher.update(LAZY_PROBE_DOMAIN);
        probe_hasher.update(len.to_be_bytes());
        let face_offsets: Vec<u64> = if &header[..4] == b"ttcf" {
            let info = match crate::sfnt::read_ttc_directory_header(&header, len, |pos| {
                let mut word = [0u8; 4];
                reader.read_at(pos, &mut word)?;
                Ok(be_u32(&word))
            }) {
                Ok(info) => info,
                Err(crate::sfnt::TtcError::Invalid(_)) => {
                    return Ok(ScannedFileEntry {
                        canonical_path: path.to_owned(),
                        oversized: false,
                        digest: None,
                        digest_is_full: false,
                        file_len: Some(len),
                        stamp: stamp_before,
                        published_faces: Vec::new(),
                        shadowed_descriptors: Vec::new(),
                        skipped_as_duplicate_digest: false,
                    });
                }
                Err(crate::sfnt::TtcError::Reader(err)) => return Err(err),
            };
            let (count, offsets_start) = (info.count, info.offsets_start);
            if count == 0 {
                return Ok(ScannedFileEntry {
                    canonical_path: path.to_owned(),
                    oversized: false,
                    digest: None,
                    digest_is_full: false,
                    file_len: Some(len),
                    stamp: stamp_before,
                    published_faces: Vec::new(),
                    shadowed_descriptors: Vec::new(),
                    skipped_as_duplicate_digest: false,
                });
            }
            // Before rejecting an over-limit TTC declared cardinality, check whether this file is
            // already covered by an explicit or earlier-scanned full digest (matching eager scan
            // deduplication) using bounded streaming SHA-256 without allocating the full file or
            // TTC offset table. Skip streaming completely unless a full-hashed blob of matching
            // byte length exists.
            if (count as usize) > limits.max_system_faces {
                if self.hashes.full_lens.contains(&len)
                    && let Some(full_hash) = reader.stream_full_digest(stamp_before)?
                    && self.hashes.full.contains(&full_hash)
                {
                    return Ok(ScannedFileEntry {
                        canonical_path: path.to_owned(),
                        oversized: false,
                        digest: Some(full_hash),
                        digest_is_full: true,
                        file_len: Some(len),
                        stamp: stamp_before,
                        published_faces: Vec::new(),
                        shadowed_descriptors: Vec::new(),
                        skipped_as_duplicate_digest: true,
                    });
                }
                check_limit(
                    ResourceKind::SystemFaces,
                    count as usize,
                    limits.max_system_faces,
                )?;
            }
            let offsets_len = (count as usize).saturating_mul(4);
            if offsets_start.saturating_add(offsets_len as u64) > len {
                return Ok(ScannedFileEntry {
                    canonical_path: path.to_owned(),
                    oversized: false,
                    digest: None,
                    digest_is_full: false,
                    file_len: Some(len),
                    stamp: stamp_before,
                    published_faces: Vec::new(),
                    shadowed_descriptors: Vec::new(),
                    skipped_as_duplicate_digest: false,
                });
            }
            let offset_bytes = reader.read_vec(offsets_start, offsets_len)?;
            probe_hasher.update(b"ttcf");
            probe_hasher.update(count.to_be_bytes());
            let mut offsets = Vec::new();
            offsets
                .try_reserve_exact(count as usize)
                .map_err(|error| crate::error::source_error(path, error))?;
            for chunk in offset_bytes.as_chunks::<4>().0 {
                let offset = u32::from_be_bytes(*chunk);
                probe_hasher.update(offset.to_be_bytes());
                offsets.push(u64::from(offset));
            }
            offsets
        } else if is_sfnt_tag(&header[..4]) {
            check_limit(ResourceKind::SystemFaces, 1, limits.max_system_faces)?;
            probe_hasher.update(b"sfnt");
            probe_hasher.update(1u32.to_be_bytes());
            probe_hasher.update(0u32.to_be_bytes());
            vec![0]
        } else {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: None,
                digest_is_full: false,
                file_len: Some(len),
                stamp: stamp_before,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: false,
            });
        };

        enum ProbedCmap {
            Absent,
            Loaded {
                offset: u64,
                bytes: Arc<[u8]>,
            },
            Oversized {
                len: usize,
                resource: ResourceKind,
                limit: usize,
                digest: ContentDigest,
            },
        }

        #[derive(Clone, Copy)]
        struct CmapLimitExceeded {
            resource: ResourceKind,
            table_len: usize,
            limit: usize,
        }

        struct PendingLazyFace {
            probe: Arc<FaceProbe>,
            index: u32,
            metadata: FaceMetadata,
            extra_post_script_names: Arc<[String]>,
            cmap: Arc<[u8]>,
            cmap_exceeded: Option<CmapLimitExceeded>,
            glyph_count: u16,
            #[cfg(feature = "cluster-fallback")]
            os2: Option<[u8; 78]>,
        }

        let mut pending = Vec::new();
        let mut pending_descriptors: HashSet<DescriptorDigest> = HashSet::new();
        let mut shadowed_descriptors: Vec<DescriptorDigest> = Vec::new();
        let mut pending_cmap_bytes = 0usize;
        let mut pending_metadata_bytes = 0usize;
        let mut range_digests: HashMap<(u64, usize), ContentDigest> = HashMap::new();
        // Only retain strong `Arc<[u8]>` entries for cmaps owned by surviving members in `pending`.
        // Shadowed TTC members drop their unshared `Arc<[u8]>` immediately (releasing the inline
        // slice allocation instead of keeping it alive via `Weak<[u8]>`).
        let mut shared_cmaps: HashMap<(u64, usize), Arc<[u8]>> = HashMap::new();
        let mut fallback_to_eager = false;

        for (idx, face_offset) in face_offsets.into_iter().enumerate() {
            self.control.check(Stage::Discovery)?;
            let index = idx as u32;
            if face_offset.saturating_add(12) > len {
                continue;
            }
            let mut sfnt_header = [0u8; 12];
            reader.read_at(face_offset, &mut sfnt_header)?;
            if !is_sfnt_tag(&sfnt_header[..4]) {
                continue;
            }
            let num_tables = usize::from(u16::from_be_bytes([sfnt_header[4], sfnt_header[5]]));
            let dir_len = num_tables.saturating_mul(16);
            if face_offset
                .saturating_add(12)
                .saturating_add(dir_len as u64)
                > len
            {
                continue;
            }
            let dir = reader.read_vec(face_offset + 12, dir_len)?;

            // Avoid eagerly allocating a Vec for cmap tables exceeding either the single-table
            // or cumulative cmap budgets: stream-hash them into the probe digest instead and
            // defer the limit error until after file/descriptor deduplication.
            let probed_cmap = match find_table(&dir, b"cmap") {
                Some((_, table_len)) if table_len > MAX_PROBED_CMAP_BYTES => {
                    fallback_to_eager = true;
                    break;
                }
                Some((offset, table_len))
                    if table_len > 0 && offset.saturating_add(table_len as u64) <= len =>
                {
                    let projected = base_cmap_bytes
                        .saturating_add(pending_cmap_bytes)
                        .saturating_add(table_len);
                    let exceeded = if table_len > limits.max_system_cmap_table_bytes {
                        Some((
                            ResourceKind::SystemCmapTableBytes,
                            limits.max_system_cmap_table_bytes,
                        ))
                    } else if projected > limits.max_system_cmap_bytes {
                        Some((ResourceKind::SystemCmapBytes, limits.max_system_cmap_bytes))
                    } else {
                        None
                    };
                    if let Some((resource, limit)) = exceeded {
                        let key = (offset, table_len);
                        let table_digest = if let Some(cached) = range_digests.get(&key) {
                            *cached
                        } else {
                            let computed = reader.hash_range(offset, table_len)?;
                            range_digests.insert(key, computed);
                            computed
                        };
                        ProbedCmap::Oversized {
                            len: table_len,
                            resource,
                            limit,
                            digest: table_digest,
                        }
                    } else {
                        let bytes = if let Some(cached) = shared_cmaps.get(&(offset, table_len)) {
                            Arc::clone(cached)
                        } else {
                            Arc::from(reader.read_vec(offset, table_len)?)
                        };
                        ProbedCmap::Loaded { offset, bytes }
                    }
                }
                _ => ProbedCmap::Absent,
            };

            let head = reader.read_table_prefix(&dir, b"head", 54)?;
            let hhea = reader.read_table_prefix(&dir, b"hhea", 36)?;
            let maxp = reader.read_table_prefix(&dir, b"maxp", 32)?;
            let hmtx = match reader.read_table_bounded(&dir, b"hmtx", MAX_PROBED_HMTX_BYTES)? {
                ProbedTable::Absent => None,
                ProbedTable::Present(t) => Some(t),
                ProbedTable::TooLarge => {
                    fallback_to_eager = true;
                    break;
                }
            };
            let name = match reader.read_table_bounded(&dir, b"name", MAX_PROBED_NAME_BYTES)? {
                ProbedTable::Absent => None,
                ProbedTable::Present(t) => Some(t),
                ProbedTable::TooLarge => {
                    fallback_to_eager = true;
                    break;
                }
            };
            let os2 = reader.read_table_prefix(&dir, b"OS/2", 100)?;
            let post = reader.read_table_prefix(&dir, b"post", 32)?;
            let fvar = match reader.read_table_bounded(&dir, b"fvar", MAX_PROBED_FVAR_BYTES)? {
                ProbedTable::Absent => None,
                ProbedTable::Present(t) => Some(t),
                ProbedTable::TooLarge => {
                    fallback_to_eager = true;
                    break;
                }
            };

            probe_hasher.update(index.to_be_bytes());
            probe_hasher.update(sfnt_header);
            probe_hasher.update(&dir);
            for entry in [
                head.as_ref().map(|(o, b)| (*o, b.as_slice())),
                hhea.as_ref().map(|(o, b)| (*o, b.as_slice())),
                maxp.as_ref().map(|(o, b)| (*o, b.as_slice())),
                hmtx.as_ref().map(|(o, b)| (*o, b.as_slice())),
                name.as_ref().map(|(o, b)| (*o, b.as_slice())),
                os2.as_ref().map(|(o, b)| (*o, b.as_slice())),
                post.as_ref().map(|(o, b)| (*o, b.as_slice())),
                fvar.as_ref().map(|(o, b)| (*o, b.as_slice())),
            ] {
                update_probed_table_digest(
                    &mut probe_hasher,
                    &mut range_digests,
                    entry,
                    self.control,
                    Stage::Discovery,
                )?;
            }
            match &probed_cmap {
                ProbedCmap::Absent => probe_hasher.update([0u8]),
                ProbedCmap::Loaded { offset, bytes } => {
                    update_probed_table_digest(
                        &mut probe_hasher,
                        &mut range_digests,
                        Some((*offset, bytes.as_ref())),
                        self.control,
                        Stage::Discovery,
                    )?;
                }
                ProbedCmap::Oversized { len, digest, .. } => {
                    probe_hasher.update([1u8]);
                    probe_hasher.update((*len as u64).to_be_bytes());
                    probe_hasher.update(digest);
                }
            }

            let cmap_loaded = match &probed_cmap {
                ProbedCmap::Loaded { bytes, .. } => Some(bytes.as_ref()),
                ProbedCmap::Absent | ProbedCmap::Oversized { .. } => None,
            };
            let parsed = match (
                head.as_ref().map(|(_, b)| b.as_slice()),
                hhea.as_ref().map(|(_, b)| b.as_slice()),
                maxp.as_ref().map(|(_, b)| b.as_slice()),
            ) {
                (Some(head), Some(hhea), Some(maxp)) => crate::sfnt::ParsedFace::from_raw_tables(
                    head,
                    hhea,
                    maxp,
                    hmtx.as_ref().map(|(_, b)| b.as_slice()),
                    cmap_loaded,
                    os2.as_ref().map(|(_, b)| b.as_slice()),
                    post.as_ref().map(|(_, b)| b.as_slice()),
                )
                .ok(),
                _ => None,
            };
            // Bound transient metadata parsing cumulatively within this file (independent of
            // already-published files so byte-identical duplicates are not rejected before
            // `probe_digest` deduplication).
            let Some(metadata) = FaceMetadata::parse_probed(
                primary_names,
                parsed.as_ref(),
                head.as_ref().map(|(_, b)| b.as_slice()),
                name.as_ref().map(|(_, b)| b.as_slice()),
                os2.as_ref().map(|(_, b)| b.as_slice()),
                post.as_ref().map(|(_, b)| b.as_slice()),
                fvar.as_ref().map(|(_, b)| b.as_slice()),
                crate::face::ColorTableFlags::from_raw_directory(&dir),
                pending_metadata_bytes,
                limits.max_metadata_bytes,
                self.control,
                Stage::Discovery,
            )?
            else {
                continue;
            };
            let desc = Descriptor::of(&metadata).digest();
            if pending_descriptors.contains(&desc) {
                // Intra-collection duplicate: shadowed by an earlier member of this same file,
                // so it can never unshadow independently and drops immediately.
                continue;
            }
            if self.descriptors.contains(&desc) {
                if !shadowed_descriptors.contains(&desc) {
                    let next_pending =
                        pending_metadata_bytes.saturating_add(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        next_pending,
                        limits.max_metadata_bytes,
                    )?;
                    pending_metadata_bytes = next_pending;
                    shadowed_descriptors.push(desc);
                }
                // Drop shadowed TTC members (and their unshared `Arc<[u8]>` cmaps) immediately so
                // peak temporary memory stays bounded by unique publishable descriptors.
                continue;
            }
            pending_descriptors.insert(desc);
            let mut meta_used = pending_metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(metadata.heap_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                meta_used,
                limits.max_metadata_bytes,
            )?;
            let extra_post_script_names: Arc<[String]> = Arc::from(
                name.as_ref()
                    .and_then(|(_, bytes)| crate::names::Records::parse(bytes))
                    .map(|records| {
                        records.extra_post_script_names(
                            metadata.post_script_name.as_deref(),
                            &mut meta_used,
                            limits.max_metadata_bytes,
                            self.control,
                            Stage::Discovery,
                        )
                    })
                    .transpose()?
                    .unwrap_or_default(),
            );
            pending_metadata_bytes = meta_used;
            let glyph_count = parsed
                .as_ref()
                .map_or(0, crate::sfnt::ParsedFace::number_of_glyphs);
            let has_parsed = parsed.is_some();
            let (cmap, cmap_exceeded) = if has_parsed {
                match probed_cmap {
                    ProbedCmap::Loaded { offset, bytes } => {
                        shared_cmaps
                            .entry((offset, bytes.len()))
                            .or_insert_with(|| Arc::clone(&bytes));
                        (bytes, None)
                    }
                    ProbedCmap::Oversized {
                        len,
                        resource,
                        limit,
                        ..
                    } => (
                        Arc::from(&[][..]),
                        Some(CmapLimitExceeded {
                            resource,
                            table_len: len,
                            limit,
                        }),
                    ),
                    ProbedCmap::Absent => (Arc::from(&[][..]), None),
                }
            } else {
                (Arc::from(&[][..]), None)
            };
            if cmap_exceeded.is_none() {
                pending_cmap_bytes = pending_cmap_bytes.saturating_add(cmap.len());
            }
            #[cfg(feature = "cluster-fallback")]
            let os2_prefix = os2
                .as_ref()
                .and_then(|(_, table)| table.first_chunk::<78>())
                .copied();
            // Retain the selected member's part of the collection probe. A filtered
            // read can check each retained range without opening other TTC members.
            let mut tables = Vec::new();
            for (tag, cap) in [
                (b"head", 54),
                (b"hhea", 36),
                (b"maxp", 32),
                (b"hmtx", usize::MAX),
                (b"name", usize::MAX),
                (b"OS/2", 100),
                (b"post", 32),
                (b"fvar", usize::MAX),
                (b"cmap", usize::MAX),
            ] {
                if let Some((offset, len)) = find_table(&dir, tag) {
                    let len = len.min(cap);
                    if let Some(&digest) = range_digests.get(&(offset, len)) {
                        tables.push((*tag, len, digest));
                    }
                }
            }
            let directory = Sha256::new()
                .chain_update(sfnt_header)
                .chain_update(&dir)
                .finalize()
                .into();
            pending.push(PendingLazyFace {
                probe: Arc::new(FaceProbe { directory, tables }),
                index,
                metadata,
                extra_post_script_names,
                cmap,
                cmap_exceeded,
                glyph_count,
                #[cfg(feature = "cluster-fallback")]
                os2: os2_prefix,
            });
            // All temporary per-member raw tables (`head`, `hhea`, `maxp`, `hmtx`, `name`,
            // `os2`, `post`, `fvar`) drop here before advancing to the next TTC member.
        }

        if fallback_to_eager {
            drop(pending);
            drop(shared_cmaps);
            drop(range_digests);
            // Keep bytes already read during probing charged against `max_system_scan_bytes`.
            file.seek(SeekFrom::Start(0))
                .map_err(|error| io_error(path, error))?;
            return self.file_eager_opened(path, file, len);
        }

        let stamp_after = FileStamp::of_file(&file);
        if stamp_before.is_none() || stamp_after != stamp_before {
            return Err(source_changed(
                path,
                "font changed while reading metadata during discovery",
            ));
        }

        let probe_digest: ContentDigest = probe_hasher.finalize().into();
        if !self.hashes.probe.insert(probe_digest) {
            return Ok(ScannedFileEntry {
                canonical_path: path.to_owned(),
                oversized: false,
                digest: Some(probe_digest),
                digest_is_full: false,
                file_len: Some(len),
                stamp: stamp_before,
                published_faces: Vec::new(),
                shadowed_descriptors: Vec::new(),
                skipped_as_duplicate_digest: true,
            });
        }
        if !shadowed_descriptors.is_empty() {
            self.stats.metadata_bytes = self.stats.metadata_bytes.saturating_add(
                shadowed_descriptors
                    .len()
                    .saturating_mul(size_of::<DescriptorDigest>()),
            );
            check_limit(
                ResourceKind::MetadataBytes,
                self.stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
        }
        let shared_resolved = Arc::new(OnceLock::new());
        let mut published_faces = Vec::with_capacity(pending.len());
        let mut local_published: HashSet<DescriptorDigest> = HashSet::new();
        for member in pending {
            self.control.check(Stage::Discovery)?;
            let desc = Descriptor::of(&member.metadata).digest();
            if !self.descriptors.insert(desc) {
                if !local_published.contains(&desc) && !shadowed_descriptors.contains(&desc) {
                    self.stats.metadata_bytes = self
                        .stats
                        .metadata_bytes
                        .saturating_add(size_of::<DescriptorDigest>());
                    check_limit(
                        ResourceKind::MetadataBytes,
                        self.stats.metadata_bytes,
                        limits.max_metadata_bytes,
                    )?;
                    shadowed_descriptors.push(desc);
                }
                continue;
            }
            local_published.insert(desc);
            check_limit(
                ResourceKind::SystemFaces,
                self.stats
                    .initial_faces
                    .saturating_add(self.existing_scanned_faces)
                    .saturating_add(self.faces.len())
                    .saturating_add(1),
                limits.max_system_faces,
            )?;
            if let Some(exceeded) = member.cmap_exceeded {
                let actual = match exceeded.resource {
                    ResourceKind::SystemCmapBytes => self
                        .stats
                        .system_cmap_bytes
                        .saturating_add(exceeded.table_len),
                    _ => exceeded.table_len,
                };
                check_limit(exceeded.resource, actual, exceeded.limit)?;
            }
            self.stats.system_cmap_bytes = checked_cmap_bytes(
                &member.cmap,
                self.control,
                Stage::Discovery,
                self.stats.system_cmap_bytes,
                limits,
            )?;
            self.stats.metadata_bytes = self
                .stats
                .metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(member.metadata.heap_bytes())
                .saturating_add(extra_post_script_bytes(&member.extra_post_script_names));
            check_limit(
                ResourceKind::MetadataBytes,
                self.stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            let scanned_face = ScannedFace {
                provenance: FaceProvenance::SystemScan(path.to_owned()),
                face_index: member.index,
                stamp: stamp_before,
                probe: Some(member.probe),
                digest: ScannedDigest::Lazy {
                    probe_digest,
                    stamp: stamp_before,
                    resolved: Arc::clone(&shared_resolved),
                },
                metadata: Arc::new(member.metadata),
                extra_post_script_names: member.extra_post_script_names,
                cmap: member.cmap,
                glyph_count: member.glyph_count,
                #[cfg(feature = "cluster-fallback")]
                os2: member.os2,
            };
            published_faces.push(scanned_face.clone());
            self.faces.push(scanned_face);
            self.fingerprint.update(probe_digest);
            self.fingerprint.update(member.index.to_be_bytes());
        }
        Ok(ScannedFileEntry {
            canonical_path: path.to_owned(),
            oversized: false,
            digest: Some(probe_digest),
            digest_is_full: false,
            file_len: Some(len),
            stamp: stamp_before,
            published_faces,
            shadowed_descriptors,
            skipped_as_duplicate_digest: false,
        })
    }
}

#[cfg(not(target_family = "wasm"))]
enum ProbedTable {
    Absent,
    Present((u64, Vec<u8>)),
    TooLarge,
}

#[cfg(not(target_family = "wasm"))]
struct LazyFileReader<'a> {
    path: &'a Path,
    file: &'a mut fs::File,
    len: u64,
    scan_bytes: &'a mut usize,
    max_scan_bytes: usize,
    control: &'a dyn Checkpoint,
}

#[cfg(not(target_family = "wasm"))]
impl LazyFileReader<'_> {
    fn reserve(&mut self, len: usize) -> Result<(), Error> {
        self.control.check(Stage::Discovery)?;
        FontByteBudget::new(
            ResourceKind::SystemScanBytes,
            *self.scan_bytes,
            self.max_scan_bytes,
        )
        .check(len as u64)?;
        *self.scan_bytes += len;
        Ok(())
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.reserve(buf.len())?;
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|error| io_error(self.path, error))?;
        self.file
            .read_exact(buf)
            .map_err(|error| io_error(self.path, error))
    }

    fn read_vec(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, Error> {
        self.reserve(len)?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|error| crate::error::source_error(self.path, error))?;
        buf.resize(len, 0);
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|error| io_error(self.path, error))?;
        const CHUNK: usize = 64 * 1024;
        for chunk in buf.chunks_mut(CHUNK) {
            self.control.check(Stage::Discovery)?;
            self.file
                .read_exact(chunk)
                .map_err(|error| io_error(self.path, error))?;
        }
        Ok(buf)
    }

    fn hash_range(&mut self, offset: u64, len: usize) -> Result<ContentDigest, Error> {
        self.reserve(len)?;
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|error| io_error(self.path, error))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut remaining = len;
        while remaining > 0 {
            self.control.check(Stage::Discovery)?;
            let count = remaining.min(buf.len());
            self.file
                .read_exact(&mut buf[..count])
                .map_err(|error| io_error(self.path, error))?;
            hasher.update(&buf[..count]);
            remaining -= count;
        }
        Ok(hasher.finalize().into())
    }

    fn stream_full_digest(
        &mut self,
        stamp_before: Option<FileStamp>,
    ) -> Result<Option<ContentDigest>, Error> {
        let Ok(file_len) = usize::try_from(self.len) else {
            return Ok(None);
        };
        if self.scan_bytes.saturating_add(file_len) > self.max_scan_bytes {
            return Ok(None);
        }
        let digest = self.hash_range(0, file_len)?;
        let stamp_after = FileStamp::of_file(self.file);
        if stamp_before.is_none() || stamp_after != stamp_before {
            return Err(source_changed(
                self.path,
                "font changed while verifying duplicate collection during discovery",
            ));
        }
        Ok(Some(digest))
    }

    fn read_table_prefix(
        &mut self,
        dir: &[u8],
        tag: &[u8; 4],
        max_len: usize,
    ) -> Result<Option<(u64, Vec<u8>)>, Error> {
        let Some((offset, table_len)) = find_table(dir, tag) else {
            return Ok(None);
        };
        let to_read = table_len.min(max_len);
        if to_read == 0 || offset.saturating_add(to_read as u64) > self.len {
            return Ok(None);
        }
        Ok(Some((offset, self.read_vec(offset, to_read)?)))
    }

    fn read_table_bounded(
        &mut self,
        dir: &[u8],
        tag: &[u8; 4],
        max_len: usize,
    ) -> Result<ProbedTable, Error> {
        let Some((offset, table_len)) = find_table(dir, tag) else {
            return Ok(ProbedTable::Absent);
        };
        if table_len > max_len {
            return Ok(ProbedTable::TooLarge);
        }
        if table_len == 0 || offset.saturating_add(table_len as u64) > self.len {
            return Ok(ProbedTable::Absent);
        }
        Ok(ProbedTable::Present((
            offset,
            self.read_vec(offset, table_len)?,
        )))
    }
}

/// Computes the exact same metadata/table-directory digest as lazy scanning over full in-memory
/// bytes, hashing each unique `(offset, len)` table range at most once with cooperative
/// cancellation checkpoints.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn compute_probe_digest_from_bytes(
    bytes: &[u8],
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Option<ContentDigest>, Error> {
    control.check(stage)?;
    let len = bytes.len() as u64;
    if bytes.len() < 12 {
        return Ok(None);
    }
    let header: [u8; 12] = bytes[..12].try_into().expect("12-byte header");
    let mut hasher = Sha256::new();
    hasher.update(LAZY_PROBE_DOMAIN);
    hasher.update(len.to_be_bytes());
    let face_offsets: Vec<u64> = if &header[..4] == b"ttcf" {
        let Ok(info) = crate::sfnt::read_ttc_directory_header(&header, len, |pos| {
            let start = usize::try_from(pos).map_err(|_| ())?;
            let end = start.checked_add(4).ok_or(())?;
            let slice = bytes.get(start..end).ok_or(())?;
            Ok::<u32, ()>(be_u32(slice))
        }) else {
            return Ok(None);
        };
        let count = info.count;
        let Ok(offsets_start) = usize::try_from(info.offsets_start) else {
            return Ok(None);
        };
        if count == 0 {
            return Ok(None);
        }
        let Some(offsets_len) = (count as usize).checked_mul(4) else {
            return Ok(None);
        };
        let Some(offsets_end) = offsets_start.checked_add(offsets_len) else {
            return Ok(None);
        };
        let Some(offset_bytes) = bytes.get(offsets_start..offsets_end) else {
            return Ok(None);
        };
        hasher.update(b"ttcf");
        hasher.update(count.to_be_bytes());
        let mut offsets = Vec::new();
        if offsets.try_reserve_exact(count as usize).is_err() {
            return Ok(None);
        }
        for chunk in offset_bytes.as_chunks::<4>().0 {
            let offset = u32::from_be_bytes(*chunk);
            hasher.update(offset.to_be_bytes());
            offsets.push(u64::from(offset));
        }
        offsets
    } else if is_sfnt_tag(&header[..4]) {
        hasher.update(b"sfnt");
        hasher.update(1u32.to_be_bytes());
        hasher.update(0u32.to_be_bytes());
        vec![0]
    } else {
        return Ok(None);
    };

    let mut range_digests: HashMap<(u64, usize), ContentDigest> = HashMap::new();
    for (idx, face_offset) in face_offsets.into_iter().enumerate() {
        control.check(stage)?;
        let Ok(start) = usize::try_from(face_offset) else {
            return Ok(None);
        };
        let Some(sfnt_end) = start.checked_add(12) else {
            continue;
        };
        let Some(sfnt_header) = bytes.get(start..sfnt_end) else {
            continue;
        };
        if !is_sfnt_tag(&sfnt_header[..4]) {
            continue;
        }
        let num_tables = usize::from(u16::from_be_bytes([sfnt_header[4], sfnt_header[5]]));
        let dir_len = num_tables.saturating_mul(16);
        let Some(dir_end) = sfnt_end.checked_add(dir_len) else {
            continue;
        };
        let Some(dir) = bytes.get(sfnt_end..dir_end) else {
            continue;
        };
        let slice_prefix = |tag: &[u8; 4], max_len: usize| -> Option<(u64, &[u8])> {
            let (off, table_len) = find_table(dir, tag)?;
            let to_read = table_len.min(max_len);
            if to_read == 0 {
                return None;
            }
            let off_usize = usize::try_from(off).ok()?;
            Some((off, bytes.get(off_usize..off_usize.checked_add(to_read)?)?))
        };
        let slice_bounded = |tag: &[u8; 4], max_len: usize| -> Result<Option<(u64, &[u8])>, ()> {
            let Some((off, table_len)) = find_table(dir, tag) else {
                return Ok(None);
            };
            if table_len > max_len {
                return Err(());
            }
            if table_len == 0 {
                return Ok(None);
            }
            let Some(off_usize) = usize::try_from(off).ok() else {
                return Ok(None);
            };
            let Some(end) = off_usize.checked_add(table_len) else {
                return Ok(None);
            };
            Ok(bytes.get(off_usize..end).map(|slice| (off, slice)))
        };

        let Ok(hmtx) = slice_bounded(b"hmtx", MAX_PROBED_HMTX_BYTES) else {
            return Ok(None);
        };
        let Ok(name) = slice_bounded(b"name", MAX_PROBED_NAME_BYTES) else {
            return Ok(None);
        };
        let Ok(fvar) = slice_bounded(b"fvar", MAX_PROBED_FVAR_BYTES) else {
            return Ok(None);
        };
        let Ok(cmap) = slice_bounded(b"cmap", MAX_PROBED_CMAP_BYTES) else {
            return Ok(None);
        };

        hasher.update((idx as u32).to_be_bytes());
        hasher.update(sfnt_header);
        hasher.update(dir);
        for entry in [
            slice_prefix(b"head", 54),
            slice_prefix(b"hhea", 36),
            slice_prefix(b"maxp", 32),
            hmtx,
            name,
            slice_prefix(b"OS/2", 100),
            slice_prefix(b"post", 32),
            fvar,
            cmap,
        ] {
            update_probed_table_digest(&mut hasher, &mut range_digests, entry, control, stage)?;
        }
    }
    Ok(Some(hasher.finalize().into()))
}

#[cfg(not(target_family = "wasm"))]
fn update_probed_table_digest(
    hasher: &mut Sha256,
    range_digests: &mut HashMap<(u64, usize), ContentDigest>,
    entry: Option<(u64, &[u8])>,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<(), Error> {
    match entry {
        Some((offset, bytes)) => {
            let key = (offset, bytes.len());
            let table_digest = if let Some(cached) = range_digests.get(&key) {
                *cached
            } else {
                let computed = digest(bytes, control, stage)?;
                range_digests.insert(key, computed);
                computed
            };
            hasher.update([1u8]);
            hasher.update((bytes.len() as u64).to_be_bytes());
            hasher.update(table_digest);
        }
        None => hasher.update([0u8]),
    }
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn is_sfnt_tag(tag: &[u8]) -> bool {
    crate::sfnt::is_sfnt_version(tag)
}

#[cfg(not(target_family = "wasm"))]
fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("four-byte SFNT field"))
}

#[cfg(not(target_family = "wasm"))]
fn find_table(dir: &[u8], tag: &[u8; 4]) -> Option<(u64, usize)> {
    dir.as_chunks::<16>()
        .0
        .iter()
        .find(|entry| &entry[..4] == tag)
        .map(|entry| {
            (
                u64::from(be_u32(&entry[8..12])),
                be_u32(&entry[12..16]) as usize,
            )
        })
}

fn standard_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut roots = Vec::new();
        if let Some(root) = std::env::var_os("WINDIR") {
            roots.push(PathBuf::from(root).join("Fonts"));
        }
        if let Some(root) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(root).join("Microsoft/Windows/Fonts"));
        }
        roots
    }
    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join("Library/Fonts"));
        }
        roots
    }
    #[cfg(all(
        target_vendor = "apple",
        not(target_os = "macos"),
        not(target_family = "wasm")
    ))]
    {
        vec![PathBuf::from("/System/Library/Fonts")]
    }
    #[cfg(target_os = "android")]
    {
        // Android 12+ updatable fonts live in `/data/fonts/files` ahead of `/system/fonts`;
        // OEM partitions may supply additional system fonts. Missing roots are skipped.
        vec![
            PathBuf::from("/data/fonts/files"),
            PathBuf::from("/system/fonts"),
            PathBuf::from("/product/fonts"),
            PathBuf::from("/system_ext/fonts"),
            PathBuf::from("/vendor/fonts"),
        ]
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        #[cfg(feature = "platform-query")]
        {
            crate::platform::ohos::system_font_dirs()
        }
        #[cfg(not(feature = "platform-query"))]
        {
            // HarmonyOS / OpenHarmony system and app-shared font roots. Missing roots are skipped.
            vec![
                PathBuf::from("/data/service/el1/public/for-all-app/fonts"),
                PathBuf::from("/sys_prod/fonts"),
                PathBuf::from("/system/fonts"),
                PathBuf::from("/vendor/fonts"),
            ]
        }
    }
    #[cfg(all(
        unix,
        not(any(
            target_vendor = "apple",
            target_os = "android",
            all(target_os = "linux", target_env = "ohos"),
            target_family = "wasm"
        ))
    ))]
    {
        // Custom fontconfig search paths are not interpreted; use explicit font directories.
        let mut roots = vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            roots.push(home.join(".fonts"));
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"));
            roots.push(data.join("fonts"));
        }
        roots
    }
    #[cfg(any(target_family = "wasm", not(any(unix, target_os = "windows"))))]
    {
        Vec::new()
    }
}

#[cfg(all(test, target_os = "android"))]
#[test]
fn android_scans_the_system_font_directory() {
    assert_eq!(
        SystemScanner::standard_roots().roots(),
        [
            PathBuf::from("/data/fonts/files"),
            PathBuf::from("/system/fonts"),
            PathBuf::from("/product/fonts"),
            PathBuf::from("/system_ext/fonts"),
            PathBuf::from("/vendor/fonts"),
        ]
    );
}

#[cfg(all(test, target_os = "linux", target_env = "ohos"))]
#[test]
fn harmonyos_scans_the_system_font_directories() {
    assert_eq!(
        SystemScanner::standard_roots().roots(),
        [
            PathBuf::from("/data/service/el1/public/for-all-app/fonts"),
            PathBuf::from("/sys_prod/fonts"),
            PathBuf::from("/system/fonts"),
            PathBuf::from("/vendor/fonts"),
        ]
    );
}

#[cfg(all(test, not(target_family = "wasm")))]
mod v051_tests {
    use super::*;
    use crate::{
        Catalog, FontLimits, NoopCheckpoint, ResourceKind,
        test_font::{TempDir, font, names, put_u16, put_u32, tables},
    };

    /// Builds a valid TrueType collection (`ttcf`) whose `face_count` members each have a
    /// distinct `name` table while sharing a single large `hmtx` and padded `glyf` table so
    /// the collection exceeds the 2 MiB eager streaming threshold while staying below
    /// `max_single_source_bytes`.
    fn build_shared_table_ttc(face_count: usize, num_glyphs: u16, glyf_pad: usize) -> Vec<u8> {
        let mut base = tables("SharedBase", 400, &[('A', 1)]);
        base.retain(|(tag, _)| tag != b"name");
        for (tag, data) in &mut base {
            if tag == b"hhea" {
                put_u16(data, 34, num_glyphs);
            } else if tag == b"maxp" {
                put_u16(data, 4, num_glyphs);
            } else if tag == b"hmtx" {
                *data = [1, 244, 0, 0].repeat(usize::from(num_glyphs));
            } else if tag == b"glyf" {
                data.resize(glyf_pad, 0);
            } else if tag == b"loca" {
                *data = vec![0u8; (usize::from(num_glyphs) + 1) * 2];
            }
        }
        let unique_names: Vec<Vec<u8>> = (0..face_count)
            .map(|idx| {
                let family = format!("StreamShared{idx}");
                let ps = format!("StreamShared{idx}-400");
                names(&[(1, &family), (6, &ps)])
            })
            .collect();

        let num_tables = base.len() + 1;
        let header_len = 12 + face_count * 4;
        let dir_block_len = 12 + num_tables * 16;
        let mut out = vec![0u8; header_len + face_count * dir_block_len];
        out[..4].copy_from_slice(b"ttcf");
        put_u32(&mut out, 4, 0x0001_0000);
        put_u32(&mut out, 8, face_count as u32);
        for idx in 0..face_count {
            let face_off = header_len + idx * dir_block_len;
            put_u32(&mut out, 12 + idx * 4, face_off as u32);
        }

        // Append shared tables once and record their `(offset, len)` ranges.
        let mut shared_ranges: Vec<([u8; 4], u32, u32)> = Vec::with_capacity(base.len());
        for (tag, data) in &base {
            out.resize(out.len().next_multiple_of(4), 0);
            let offset = out.len() as u32;
            out.extend_from_slice(data);
            shared_ranges.push((*tag, offset, data.len() as u32));
        }

        // Append each face's distinct `name` table and populate its sorted table directory.
        for (idx, name_bytes) in unique_names.iter().enumerate() {
            out.resize(out.len().next_multiple_of(4), 0);
            let name_off = out.len() as u32;
            out.extend_from_slice(name_bytes);

            let mut entries = shared_ranges.clone();
            entries.push((*b"name", name_off, name_bytes.len() as u32));
            entries.sort_unstable_by_key(|(tag, _, _)| *tag);

            let face_off = header_len + idx * dir_block_len;
            put_u32(&mut out, face_off, 0x0001_0000);
            put_u16(&mut out, face_off + 4, entries.len() as u16);
            for (t_idx, (tag, offset, len)) in entries.into_iter().enumerate() {
                let rec = face_off + 12 + t_idx * 16;
                out[rec..rec + 4].copy_from_slice(&tag);
                put_u32(&mut out, rec + 8, offset);
                put_u32(&mut out, rec + 12, len);
            }
        }
        out
    }

    #[test]
    fn replay_cached_entry_enforces_cmap_subtable_limit() {
        let dir = TempDir::new();
        let path = dir.path().join("cached.ttf");
        fs::write(&path, font("CachedSubtable", 400, &[('A', 1)])).unwrap();

        let catalog = Catalog::builder()
            .with_system_scanner(SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .unwrap();
        let cache_bytes = catalog.export_scan_cache(&NoopCheckpoint).unwrap();

        // `max_system_cmap_subtables = 0` passes header/byte-length decode checks, so
        // `replay_cached_entry` must invoke `checked_cmap_bytes` and reject it cleanly.
        let limits = FontLimits {
            max_system_cmap_subtables: 0,
            ..FontLimits::default()
        };
        let err = Catalog::builder()
            .with_limits(limits)
            .with_system_scanner(
                SystemScanner::from_roots([dir.path()]).with_index_cache(cache_bytes),
            )
            .build(&NoopCheckpoint)
            .unwrap_err();
        assert!(
            matches!(
                err,
                Error::Limit(crate::LimitExceeded {
                    resource: ResourceKind::SystemCmapSubtables,
                    ..
                })
            ),
            "expected SystemCmapSubtables limit on cache replay, got {err:?}"
        );
    }

    #[test]
    fn file_eager_streamed_deduplicates_shared_ttc_tables_and_skips_shadowed_cmap() {
        let dir = TempDir::new();
        // 12 faces sharing a 240 KiB `hmtx` (~2.88 MiB if re-read per face) + 1.9 MiB `glyf`
        // => ~2.18 MiB file (triggers `file_eager_streamed` > 2 MiB threshold).
        let ttc = build_shared_table_ttc(12, 60_000, 1_900_000);
        assert!(ttc.len() > 2 * 1024 * 1024);
        assert!(ttc.len() < 2_400_000);
        let ttc_path = dir.path().join("shared.ttc");
        fs::write(&ttc_path, &ttc).unwrap();

        let limits = FontLimits {
            max_single_source_bytes: 2_400_000,
            ..FontLimits::default()
        };
        let catalog = Catalog::builder()
            .with_limits(limits)
            .with_system_scanner(SystemScanner::from_roots([dir.path()]))
            .build(&NoopCheckpoint)
            .expect("deduplicated TTC probing must not trip SystemScanBytes");
        assert_eq!(catalog.stats().scanned_faces, 12);

        // If an explicit source already shadows every face in a >2 MiB streamed file whose
        // `cmap` exceeds `max_system_cmap_table_bytes`, `file_eager_streamed` must drop the
        // shadowed descriptor before charging cmap/metadata limits.
        let dir2 = TempDir::new();
        let big_mappings: Vec<(char, u16)> = (0u32..500)
            .map(|idx| (char::from_u32(0x0041 + idx).unwrap(), 1))
            .collect();
        let mut big_tables = tables("ShadowedBig", 400, &big_mappings);
        for (tag, data) in &mut big_tables {
            if tag == b"glyf" {
                data.resize(2_200_000, 0);
            }
        }
        let big_font = crate::test_font::sfnt(&big_tables);
        assert!(big_font.len() > 2 * 1024 * 1024);
        fs::write(dir2.path().join("shadowed.ttf"), &big_font).unwrap();

        let tight = FontLimits {
            max_system_cmap_table_bytes: 128,
            ..FontLimits::default()
        };
        let shadowed_catalog = Catalog::builder()
            .with_limits(tight.clone())
            .with_source(font("ShadowedBig", 400, &[('A', 1)]))
            .with_system_scanner(SystemScanner::from_roots([dir2.path()]))
            .build(&NoopCheckpoint)
            .expect("shadowed streamed face must drop before charging oversized cmap");
        assert_eq!(shadowed_catalog.stats().scanned_faces, 0);

        // Without the explicit shadowing source, the same >2 MiB file must trip
        // `SystemCmapTableBytes` cleanly without allocating the oversized cmap.
        let err = Catalog::builder()
            .with_limits(tight)
            .with_system_scanner(SystemScanner::from_roots([dir2.path()]))
            .build(&NoopCheckpoint)
            .unwrap_err();
        assert!(matches!(
            err,
            Error::Limit(crate::LimitExceeded {
                resource: ResourceKind::SystemCmapTableBytes,
                ..
            })
        ));
    }
}
