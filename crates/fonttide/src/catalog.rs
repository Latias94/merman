//! Immutable catalogs of explicit font faces and optional discovery results.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::{
    fs,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use unicase::UniCase;

use crate::budget::{FontLimits, ResourceKind, check_limit, checked_cmap_bytes};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{
    ContentDigest, FaceKey, FaceMetadata, FaceProvenance, FontData, FontStretch, FontStyle,
    FontWeight, ResolvedFace, digest,
};
#[cfg(feature = "platform-query")]
use crate::platform::PlatformCatalog;
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
use crate::scan::ScannedFace;
#[cfg(feature = "system-scan")]
use crate::scan::SystemScanner;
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

pub(crate) struct CatalogInner {
    pub(crate) limits: FontLimits,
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
    pub(crate) primary_names: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) refresh_primary_names: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) skip_explicit_cmap_preflight: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub(crate) retain_memory_sources: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    memory_blobs: HashMap<ContentDigest, FontData>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    file_input_bytes: HashMap<PathBuf, usize>,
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
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    pub(crate) files: HashMap<PathBuf, FontData>,
    #[cfg(any(
        all(feature = "fs", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_vendor = "apple",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    pub(crate) aliases: HashMap<PathBuf, PathBuf>,
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(crate) scanned: Vec<ScannedFace>,
    #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
    lazy_scan: bool,
    family_index: HashMap<UniCase<String>, Vec<usize>>,
    #[cfg(feature = "platform-query")]
    pub(crate) platform: Option<PlatformCatalog>,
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

    pub fn initial_faces(&self) -> &[ResolvedFace] {
        &self.0.initial
    }

    /// Looks up a retained explicit blob by its content digest.
    pub fn initial_data(&self, digest: &ContentDigest) -> Option<&FontData> {
        self.0.blobs.get(digest)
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
        self.faces().find(|candidate| {
            candidate
                .metadata()
                .matches_post_script_name(post_script_name)
                || candidate.initial_face().is_some_and(|face| {
                    face.parser_face()
                        .and_then(|parsed| {
                            parsed
                                .raw_face()
                                .table(ttf_parser::Tag::from_bytes(b"name"))
                        })
                        .is_some_and(|table| {
                            crate::names::has_post_script_name(table, post_script_name)
                        })
                })
        })
    }

    /// Re-indexes a single font file path and returns an updated catalog without rescanning
    /// untouched files.
    ///
    /// If `path` was removed from disk, its stale faces are dropped from the returned catalog.
    /// Existing [`Catalog`] handles and admitted [`ResolvedFace`] snapshots remain immutable.
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    pub fn refresh_path(&self, path: &Path, control: &dyn Checkpoint) -> Result<Catalog, Error> {
        control.check(Stage::Admission)?;
        let canonical = canonicalize_or_parent(path);
        let mut match_paths = HashSet::new();
        match_paths.insert(path.to_path_buf());
        if let Some(canon) = &canonical {
            match_paths.insert(canon.clone());
        }
        for (alias, target) in &self.0.aliases {
            if alias == path
                || canonical.as_deref() == Some(target.as_path())
                || target == path
                || canonical.as_deref() == Some(alias.as_path())
            {
                match_paths.insert(alias.clone());
                match_paths.insert(target.clone());
            }
        }
        let matches = |candidate: Option<&Path>| {
            candidate.is_some_and(|candidate| {
                match_paths.contains(candidate)
                    || canonicalize_or_parent(candidate)
                        .is_some_and(|canon| match_paths.contains(&canon))
            })
        };

        let mut had_explicit = false;
        let mut first_explicit_pos = None;
        let mut kept_initial = Vec::with_capacity(self.0.initial.len());
        for face in &self.0.initial {
            control.check(Stage::Admission)?;
            if matches!(face.provenance(), FaceProvenance::File(_))
                && matches(face.provenance().path())
            {
                had_explicit = true;
                first_explicit_pos.get_or_insert(kept_initial.len());
                continue;
            }
            kept_initial.push(face.clone());
        }

        #[cfg(feature = "system-scan")]
        let mut had_scanned = false;
        #[cfg(feature = "system-scan")]
        let mut first_scanned_pos = None;
        #[cfg(feature = "system-scan")]
        let mut kept_scanned = Vec::with_capacity(self.0.scanned.len());
        #[cfg(feature = "system-scan")]
        for face in &self.0.scanned {
            control.check(Stage::Admission)?;
            if matches(face.provenance.path()) {
                had_scanned = true;
                first_scanned_pos.get_or_insert(kept_scanned.len());
                continue;
            }
            kept_scanned.push(face.clone());
        }

        let mut removed_explicit_input_bytes = 0usize;
        let mut file_input_bytes = HashMap::with_capacity(self.0.file_input_bytes.len());
        for (file_path, bytes) in &self.0.file_input_bytes {
            if matches(Some(file_path.as_path())) {
                had_explicit = true;
                removed_explicit_input_bytes = removed_explicit_input_bytes.saturating_add(*bytes);
            } else {
                file_input_bytes.insert(file_path.clone(), *bytes);
            }
        }
        let mut files: HashMap<PathBuf, FontData> = self
            .0
            .files
            .iter()
            .filter(|(file_path, _)| !matches(Some(file_path.as_path())))
            .map(|(file_path, data)| (file_path.clone(), data.clone()))
            .collect();
        let mut aliases: HashMap<PathBuf, PathBuf> = self
            .0
            .aliases
            .iter()
            .filter(|(alias, target)| {
                !matches(Some(alias.as_path())) && !matches(Some(target.as_path()))
            })
            .map(|(alias, target)| (alias.clone(), target.clone()))
            .collect();

        let mut blobs = HashMap::new();
        for face in &kept_initial {
            blobs
                .entry(face.content_digest())
                .or_insert_with(|| face.data().clone());
        }
        for data in files.values() {
            blobs
                .entry(data.content_digest())
                .or_insert_with(|| data.clone());
        }
        if self.0.retain_memory_sources {
            for (digest_key, data) in &self.0.memory_blobs {
                blobs.entry(*digest_key).or_insert_with(|| data.clone());
            }
        }

        let mut descriptors = HashSet::new();
        let mut metadata_bytes = 0usize;
        for face in &kept_initial {
            descriptors.insert(Descriptor::of(face.metadata()));
            metadata_bytes = metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(face.metadata().heap_bytes());
        }
        #[cfg(feature = "system-scan")]
        let mut system_cmap_bytes = 0usize;
        #[cfg(feature = "system-scan")]
        for face in &kept_scanned {
            descriptors.insert(Descriptor::of(&face.metadata));
            metadata_bytes = metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(face.metadata.heap_bytes());
            system_cmap_bytes = system_cmap_bytes.saturating_add(face.cmap.len());
        }

        let initial_resident_bytes: usize = blobs.values().map(|data| data.as_bytes().len()).sum();
        let prev_system_scan_bytes = self.0.stats.system_scan_bytes;
        let mut stats = CatalogStats {
            input_files: self
                .0
                .stats
                .input_files
                .saturating_sub(usize::from(had_explicit)),
            input_bytes: self
                .0
                .stats
                .input_bytes
                .saturating_sub(removed_explicit_input_bytes),
            explicit_directory_entries: self.0.stats.explicit_directory_entries,
            initial_faces: kept_initial.len(),
            initial_resident_bytes,
            system_files: {
                #[cfg(feature = "system-scan")]
                {
                    self.0
                        .stats
                        .system_files
                        .saturating_sub(usize::from(had_scanned))
                }
                #[cfg(not(feature = "system-scan"))]
                {
                    self.0.stats.system_files
                }
            },
            // Bound the single-file refresh read independently instead of double-charging previous scans.
            system_scan_bytes: 0,
            skipped_oversized_files: self.0.stats.skipped_oversized_files,
            system_directory_entries: self.0.stats.system_directory_entries,
            #[cfg(feature = "system-scan")]
            scanned_faces: kept_scanned.len(),
            #[cfg(not(feature = "system-scan"))]
            scanned_faces: 0,
            #[cfg(feature = "system-scan")]
            system_cmap_bytes,
            #[cfg(not(feature = "system-scan"))]
            system_cmap_bytes: 0,
            metadata_bytes,
        };

        let file_exists = match fs::symlink_metadata(path) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(io_error(path, error)),
        };
        if file_exists {
            let kept_initial_len = kept_initial.len();
            let mut loader = Loader {
                limits: &self.0.limits,
                stats,
                descriptors,
                blobs,
                seen: HashSet::new(),
                primary_names: self.0.refresh_primary_names,
                skip_explicit_cmap_preflight: self.0.skip_explicit_cmap_preflight,
                retain_memory_sources: self.0.retain_memory_sources,
                memory_blobs: self.0.memory_blobs.clone(),
                file_input_bytes,
                control,
                fingerprint: Sha256::new(),
                faces: kept_initial,
                reuse_paths: true,
                files,
                file_digests: HashMap::new(),
                aliases,
            };
            for hash in loader.blobs.keys().copied() {
                loader.seen.insert(hash);
            }
            for (file_path, data) in &loader.files {
                loader
                    .file_digests
                    .insert(file_path.clone(), data.content_digest());
            }
            if had_explicit {
                loader.file(path, false)?;
                if let Some(pos) = first_explicit_pos
                    && loader.faces.len() > kept_initial_len
                {
                    let added: Vec<_> = loader.faces.drain(kept_initial_len..).collect();
                    loader.faces.splice(pos..pos, added);
                }
            } else {
                #[cfg(feature = "system-scan")]
                if had_scanned || self.0.scan_fingerprint.is_some() {
                    let refreshed = crate::scan::scan_single_file(
                        path,
                        &mut loader,
                        &kept_scanned,
                        self.0.lazy_scan,
                        control,
                    )?;
                    if let Some(pos) = first_scanned_pos {
                        kept_scanned.splice(pos..pos, refreshed);
                    } else {
                        kept_scanned.extend(refreshed);
                    }
                    loader.stats.scanned_faces = kept_scanned.len();
                }
            }
            stats = loader.stats;
            kept_initial = loader.faces;
            blobs = loader.blobs;
            files = loader.files;
            aliases = loader.aliases;
            file_input_bytes = loader.file_input_bytes;
        }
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
        let family_index = build_family_index(
            &kept_initial,
            #[cfg(feature = "system-scan")]
            &kept_scanned,
            &mut stats.metadata_bytes,
            self.0.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        control.check(Stage::Admission)?;
        Ok(Catalog(Arc::new(CatalogInner {
            limits: self.0.limits.clone(),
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
            primary_names: self.0.primary_names,
            refresh_primary_names: self.0.refresh_primary_names,
            skip_explicit_cmap_preflight: self.0.skip_explicit_cmap_preflight,
            retain_memory_sources: self.0.retain_memory_sources,
            memory_blobs: self.0.memory_blobs.clone(),
            file_input_bytes,
            initial: kept_initial,
            blobs,
            files,
            aliases,
            #[cfg(feature = "system-scan")]
            scanned: kept_scanned,
            #[cfg(feature = "system-scan")]
            lazy_scan: self.0.lazy_scan,
            family_index,
            #[cfg(feature = "platform-query")]
            platform: self.0.platform.clone(),
            initial_fingerprint: initial_digest,
            scan_fingerprint,
            fingerprint: combined.finalize().into(),
            stats,
        })))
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
        let mut sources = std::mem::take(&mut self.sources)
            .into_iter()
            .chain(sources.into_iter().map(Into::into));
        let mut loaded = Loader::new(&self, control);
        loop {
            control.check(Stage::Admission)?;
            let Some(source) = sources.next() else { break };
            match source {
                FontSource::Bytes(bytes) => {
                    loaded.begin_source()?;
                    loaded.bytes(bytes, FaceProvenance::Memory)?;
                }
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                FontSource::File(path) => loaded.file(&path, false)?,
                #[cfg(all(feature = "fs", not(target_family = "wasm")))]
                FontSource::Directory(path) => {
                    let mut walk = DirectoryWalk {
                        control,
                        stage: Stage::Admission,
                        max_entries: self.limits.max_directory_entries,
                        max_depth: self.limits.max_directory_depth,
                        entries: loaded.stats.explicit_directory_entries,
                    };
                    walk.visit_root(&path, false, false, |path| loaded.file(path, true))?;
                    loaded.stats.explicit_directory_entries = walk.entries;
                }
                #[cfg(all(feature = "fs", target_family = "wasm"))]
                FontSource::File(_) | FontSource::Directory(_) => {
                    return Err(Error::FilesystemUnavailable);
                }
            }
        }
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        let (scanned, scan_fingerprint) = if let Some(scanner) = &self.scanner {
            let (faces, fingerprint) = scanner.index(&mut loaded, control)?;
            (faces, Some(fingerprint))
        } else {
            (Vec::new(), None)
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
        let family_index = build_family_index(
            &loaded.faces,
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            &scanned,
            &mut loaded.stats.metadata_bytes,
            self.limits.max_metadata_bytes,
            control,
            Stage::Admission,
        )?;
        control.check(Stage::Admission)?;
        let catalog = CatalogInner {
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
            primary_names: loaded.primary_names,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            refresh_primary_names: loaded.primary_names,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            skip_explicit_cmap_preflight: loaded.skip_explicit_cmap_preflight,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            retain_memory_sources: loaded.retain_memory_sources,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            memory_blobs: loaded.memory_blobs,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            file_input_bytes: loaded.file_input_bytes,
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
                        target_os = "linux",
                        target_os = "freebsd",
                        target_os = "android"
                    )
                )
            ))]
            files: loaded.files,
            #[cfg(any(
                all(feature = "fs", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_vendor = "apple",
                        target_os = "linux",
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
            scanned,
            #[cfg(all(feature = "fs", feature = "system-scan", not(target_family = "wasm")))]
            lazy_scan: self
                .scanner
                .as_ref()
                .is_some_and(SystemScanner::lazy_hashing),
            family_index,
            stats: loaded.stats,
            #[cfg(feature = "platform-query")]
            platform: self.platform,
            initial_fingerprint,
            scan_fingerprint,
            fingerprint: combined.finalize().into(),
            limits: self.limits,
        };
        Ok(Catalog(Arc::new(catalog)))
    }
}

pub(crate) struct Loader<'a> {
    pub(crate) limits: &'a FontLimits,
    pub(crate) stats: CatalogStats,
    pub(crate) descriptors: HashSet<Descriptor>,
    pub(crate) blobs: HashMap<ContentDigest, FontData>,
    seen: HashSet<ContentDigest>,
    pub(crate) primary_names: bool,
    skip_explicit_cmap_preflight: bool,
    retain_memory_sources: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    memory_blobs: HashMap<ContentDigest, FontData>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    file_input_bytes: HashMap<PathBuf, usize>,
    control: &'a dyn Checkpoint,
    fingerprint: Sha256,
    faces: Vec<ResolvedFace>,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    reuse_paths: bool,
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    files: HashMap<PathBuf, FontData>,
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
            memory_blobs: HashMap::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            file_input_bytes: HashMap::new(),
            stats: CatalogStats::default(),
            descriptors: HashSet::new(),
            blobs: HashMap::new(),
            seen: HashSet::new(),
            fingerprint: Sha256::new(),
            faces: Vec::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            reuse_paths,
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            files: HashMap::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            file_digests: HashMap::new(),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            aliases: HashMap::new(),
        }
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
    fn file(&mut self, path: &Path, discovered: bool) -> Result<(), Error> {
        self.control.check(Stage::Admission)?;
        if discovered {
            verify_font_file(path, self.control, Stage::Admission)?;
        } else {
            let metadata = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
            if !metadata.is_file() {
                return Err(source_error(path, "expected a regular file, not a symlink"));
            }
        }
        self.begin_source()?;
        let (mut file, len) = open_font_file(path)?;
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
        let file_len = bytes.len();
        let hash = self.bytes(bytes, FaceProvenance::File(path.to_owned()))?;
        let key = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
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
        let entry = self.file_input_bytes.entry(key.clone()).or_insert(0);
        *entry = entry.saturating_add(file_len);
        if self.reuse_paths
            && let Some(data) = self.blobs.get(&hash)
        {
            self.files.insert(key, data.clone());
        }
        Ok(())
    }

    fn bytes(
        &mut self,
        bytes: Vec<u8>,
        provenance: FaceProvenance,
    ) -> Result<ContentDigest, Error> {
        self.control.check(Stage::Admission)?;
        let total = self.stats.input_bytes.saturating_add(bytes.len());
        check_limit(ResourceKind::FontBytes, total, self.limits.max_bytes)?;
        self.stats.input_bytes = total;
        let hash = digest(&bytes, self.control, Stage::Admission)?;
        if !self.seen.insert(hash) {
            return Ok(hash);
        }
        let count = face_count(&bytes);
        check_limit(
            ResourceKind::FontFaces,
            self.faces.len().saturating_add(count as usize),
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
        let data = FontData::new(bytes, hash);
        let mut usable = false;
        for index in 0..count {
            self.control.check(Stage::Admission)?;
            let parsed = ttf_parser::Face::parse(data.as_bytes(), index)
                .map_err(|error| invalid(format!("invalid OpenType face {index}: {error:?}")))?;
            if !self.skip_explicit_cmap_preflight {
                checked_cmap_bytes(
                    cmap_table(&parsed),
                    self.control,
                    Stage::Admission,
                    0,
                    self.limits,
                )?;
            }
            let Some(metadata) =
                self.metadata(parsed.raw_face(), Some(&parsed), Stage::Admission)?
            else {
                continue;
            };
            usable = true;
            if self.descriptors.insert(Descriptor::of(&metadata)) {
                self.stats.metadata_bytes += size_of::<FaceMetadata>() + metadata.heap_bytes();
                self.faces.push(ResolvedFace::new(
                    data.clone(),
                    index,
                    Arc::new(metadata),
                    provenance.clone(),
                ));
                self.fingerprint.update(hash);
                self.fingerprint.update(index.to_be_bytes());
            }
        }
        if !usable {
            return Err(invalid("no usable OpenType font faces".into()));
        }
        self.stats.initial_faces = self.faces.len();
        if retain_source || self.faces.len() != initial_count {
            self.stats.initial_resident_bytes += data.as_bytes().len();
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            if self.retain_memory_sources && matches!(provenance, FaceProvenance::Memory) {
                self.memory_blobs.insert(hash, data.clone());
            }
            self.blobs.insert(hash, data);
        }
        Ok(hash)
    }

    pub(crate) fn metadata(
        &self,
        raw: &ttf_parser::RawFace<'_>,
        face: Option<&ttf_parser::Face<'_>>,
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
    ttf_parser::fonts_in_collection(bytes).unwrap_or(1)
}

pub(crate) fn cmap_table<'a>(face: &ttf_parser::Face<'a>) -> &'a [u8] {
    face.raw_face()
        .table(ttf_parser::Tag::from_bytes(b"cmap"))
        .unwrap_or_default()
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

/// Earlier inputs take precedence for equal family, style, and variation-axis descriptors.
#[derive(PartialEq, Eq, Hash)]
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
}
