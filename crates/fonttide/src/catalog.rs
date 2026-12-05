//! Immutable catalogs of explicit font faces and optional discovery results.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::{
    fs,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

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
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        )
    ))]
    pub(crate) primary_names: bool,
    pub(crate) initial: Vec<ResolvedFace>,
    pub(crate) blobs: HashMap<ContentDigest, FontData>,
    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                windows,
                target_os = "macos",
                target_os = "linux",
                target_os = "freebsd"
            )
        )
    ))]
    pub(crate) files: HashMap<PathBuf, FontData>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        )
    ))]
    pub(crate) aliases: HashMap<PathBuf, PathBuf>,
    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(crate) scanned: Vec<ScannedFace>,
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

    pub fn face_key(&self) -> FaceKey {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let Some(face) = self.scanned() {
            return face.key;
        }
        self.catalog.0.initial[self.position].face_key()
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
                    walk.visit_root(&path, false, |path| loaded.file(path, true))?;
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
        control.check(Stage::Admission)?;
        let catalog = CatalogInner {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_os = "macos",
                    target_os = "linux",
                    target_os = "freebsd"
                )
            ))]
            primary_names: loaded.primary_names,
            initial: loaded.faces,
            blobs: loaded.blobs,
            #[cfg(any(
                all(feature = "system-scan", not(target_family = "wasm")),
                all(
                    feature = "platform-query",
                    not(target_family = "wasm"),
                    any(
                        windows,
                        target_os = "macos",
                        target_os = "linux",
                        target_os = "freebsd"
                    )
                )
            ))]
            files: loaded.files,
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_os = "macos",
                    target_os = "linux",
                    target_os = "freebsd"
                )
            ))]
            aliases: if loaded.reuse_paths {
                loaded.aliases
            } else {
                HashMap::new()
            },
            #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
            scanned,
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

pub(crate) fn face_count(bytes: &[u8]) -> u32 {
    ttf_parser::fonts_in_collection(bytes).unwrap_or(1)
}

pub(crate) fn cmap_table<'a>(face: &ttf_parser::Face<'a>) -> &'a [u8] {
    face.raw_face()
        .table(ttf_parser::Tag::from_bytes(b"cmap"))
        .unwrap_or_default()
}

/// Earlier inputs take precedence for equal family and style descriptors.
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct Descriptor {
    names: Vec<String>,
    weight: FontWeight,
    stretch: FontStretch,
    style: FontStyle,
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
        Self {
            names,
            weight: face.weight,
            stretch: face.stretch,
            style: face.style,
        }
    }
}
