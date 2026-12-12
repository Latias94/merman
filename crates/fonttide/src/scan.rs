//! Bounded static discovery from font directories.

use std::path::PathBuf;

/// Requests metadata and cmap indexing from standard or caller-supplied roots.
#[derive(Debug, Clone, Default)]
pub struct SystemScanner {
    roots: Option<Vec<PathBuf>>,
    lazy_hashing: bool,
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
        }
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
    budget::{FontByteBudget, ResourceKind, check_limit, checked_cmap_bytes},
    catalog::{Descriptor, Loader, cmap_table, face_count},
    control::{Checkpoint, Stage},
    error::{Error, io_error, source_changed},
    face::{ContentDigest, FaceKey, FaceMetadata, FaceProvenance, digest},
    source::{DirectoryWalk, FileStamp, open_font_file, read_bounded_file, verify_font_file},
};
#[cfg(not(target_family = "wasm"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_family = "wasm"))]
use std::{
    collections::{HashMap, HashSet},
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
#[derive(Clone)]
pub(crate) struct ScannedFace {
    pub(crate) provenance: FaceProvenance,
    pub(crate) face_index: u32,
    pub(crate) digest: ScannedDigest,
    pub(crate) metadata: Arc<FaceMetadata>,
    pub(crate) cmap: Arc<[u8]>,
    pub(crate) glyph_count: u16,
    #[cfg(feature = "cluster-fallback")]
    pub(crate) os2: Option<[u8; 78]>,
}

#[cfg(not(target_family = "wasm"))]
impl ScannedFace {
    pub(crate) fn face_key(&self) -> Option<FaceKey> {
        Some(FaceKey {
            content_digest: self.digest.full_digest()?,
            face_index: self.face_index,
        })
    }

    pub(crate) fn covers_scalar(&self, character: char) -> bool {
        ttf_parser::cmap::Table::parse(&self.cmap).is_some_and(|table| {
            crate::coverage::cmap_covers_character(table, self.glyph_count, character)
        })
    }
}

#[cfg(not(target_family = "wasm"))]
impl SystemScanner {
    pub(crate) fn index(
        &self,
        loader: &mut Loader<'_>,
        control: &dyn Checkpoint,
    ) -> Result<(Vec<ScannedFace>, ContentDigest), Error> {
        let mut walk = DirectoryWalk {
            control,
            stage: Stage::Discovery,
            max_entries: loader.limits.max_directory_entries,
            max_depth: loader.limits.max_directory_depth,
            entries: 0,
        };
        let mut hashes: HashSet<ContentDigest> = loader.blobs.keys().copied().collect();
        if self.lazy_hashing {
            for blob in loader.blobs.values() {
                if let Some(probe) =
                    compute_probe_digest_from_bytes(blob.as_bytes(), control, Stage::Discovery)?
                {
                    hashes.insert(probe);
                }
            }
        }
        let mut scan = Scan {
            hashes: &mut hashes,
            loader,
            control,
            lazy_hashing: self.lazy_hashing,
            faces: Vec::new(),
            existing_scanned_faces: 0,
            fingerprint: Sha256::new(),
            buffer: Vec::new(),
        };
        let skip_unreadable = self.roots.is_none();
        for root in self.roots() {
            walk.visit_root(&root, true, skip_unreadable, |path| scan.file(path))?;
        }
        scan.loader.stats.system_directory_entries = walk.entries;
        scan.loader.stats.scanned_faces = scan.faces.len();
        control.check(Stage::Discovery)?;
        Ok((scan.faces, scan.fingerprint.finalize().into()))
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn scan_single_file(
    path: &Path,
    loader: &mut Loader<'_>,
    existing_scanned: &[ScannedFace],
    lazy_hashing: bool,
    control: &dyn Checkpoint,
) -> Result<Vec<ScannedFace>, Error> {
    let meta =
        std::fs::symlink_metadata(path).map_err(|error| crate::error::io_error(path, error))?;
    if !meta.is_file() {
        return Err(crate::error::source_error(
            path,
            "expected a regular font file",
        ));
    }
    let canonical =
        std::fs::canonicalize(path).map_err(|error| crate::error::io_error(path, error))?;
    let mut hashes: HashSet<ContentDigest> = loader.blobs.keys().copied().collect();
    if lazy_hashing {
        for blob in loader.blobs.values() {
            if let Some(probe) =
                compute_probe_digest_from_bytes(blob.as_bytes(), control, Stage::Discovery)?
            {
                hashes.insert(probe);
            }
        }
    }
    hashes.extend(
        existing_scanned
            .iter()
            .map(|face| face.digest.fingerprint_digest()),
    );
    let mut scan = Scan {
        hashes: &mut hashes,
        loader,
        control,
        lazy_hashing,
        faces: Vec::new(),
        existing_scanned_faces: existing_scanned.len(),
        fingerprint: Sha256::new(),
        buffer: Vec::new(),
    };
    scan.file(&canonical)?;
    Ok(scan.faces)
}

#[cfg(not(target_family = "wasm"))]
struct Scan<'a, 'loader> {
    loader: &'a mut Loader<'loader>,
    control: &'a dyn Checkpoint,
    lazy_hashing: bool,
    faces: Vec<ScannedFace>,
    existing_scanned_faces: usize,
    hashes: &'a mut HashSet<ContentDigest>,
    fingerprint: Sha256,
    buffer: Vec<u8>,
}

#[cfg(not(target_family = "wasm"))]
impl Scan<'_, '_> {
    fn file(&mut self, path: &Path) -> Result<(), Error> {
        if self.lazy_hashing {
            self.file_lazy(path)
        } else {
            self.file_eager(path)
        }
    }

    fn file_eager(&mut self, path: &Path) -> Result<(), Error> {
        self.control.check(Stage::Discovery)?;
        let stats = &mut self.loader.stats;
        let limits = self.loader.limits;
        stats.system_files = stats.system_files.saturating_add(1);
        check_limit(
            ResourceKind::SystemFiles,
            stats.system_files,
            limits.max_system_files,
        )?;
        verify_font_file(path, self.control, Stage::Discovery)?;
        let (file, len) = open_font_file(path)?;
        self.file_eager_opened(path, file, len)
    }

    fn file_eager_opened(
        &mut self,
        path: &Path,
        mut file: fs::File,
        len: u64,
    ) -> Result<(), Error> {
        let stats = &mut self.loader.stats;
        let limits = self.loader.limits;
        if len > limits.max_single_source_bytes as u64 {
            stats.skipped_oversized_files = stats.skipped_oversized_files.saturating_add(1);
            return Ok(());
        }
        let max_scan_remaining = limits
            .max_system_scan_bytes
            .saturating_sub(stats.system_scan_bytes);
        let single_limit = limits.max_single_source_bytes.min(max_scan_remaining);
        let single_capped = limits.max_single_source_bytes < max_scan_remaining;
        let read_budget = FontByteBudget::new(
            ResourceKind::SystemScanBytes,
            if single_capped {
                0
            } else {
                stats.system_scan_bytes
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
                stats.system_scan_bytes = stats.system_scan_bytes.saturating_add(self.buffer.len());
                stats.skipped_oversized_files = stats.skipped_oversized_files.saturating_add(1);
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        stats.system_scan_bytes += self.buffer.len();
        let hash = digest(&self.buffer, self.control, Stage::Discovery)?;
        if !self.hashes.insert(hash) {
            return Ok(());
        }
        let count = face_count(&self.buffer);
        check_limit(
            ResourceKind::SystemFaces,
            stats
                .initial_faces
                .saturating_add(self.existing_scanned_faces)
                .saturating_add(self.faces.len())
                .saturating_add(count as usize),
            limits.max_system_faces,
        )?;
        for index in 0..count {
            self.control.check(Stage::Discovery)?;
            let parsed = ttf_parser::Face::parse(&self.buffer, index).ok();
            let raw;
            let raw = if let Some(face) = &parsed {
                face.raw_face()
            } else if let Ok(tables) = ttf_parser::RawFace::parse(&self.buffer, index) {
                raw = tables;
                &raw
            } else {
                continue;
            };
            let Some(metadata) = self
                .loader
                .metadata(raw, parsed.as_ref(), Stage::Discovery)?
            else {
                continue;
            };
            if !self.loader.descriptors.insert(Descriptor::of(&metadata)) {
                continue;
            }
            let cmap = parsed.as_ref().map(cmap_table).unwrap_or_default();
            let stats = &mut self.loader.stats;
            stats.system_cmap_bytes = checked_cmap_bytes(
                cmap,
                self.control,
                Stage::Discovery,
                stats.system_cmap_bytes,
                limits,
            )?;
            stats.metadata_bytes += size_of::<FaceMetadata>() + metadata.heap_bytes();
            self.faces.push(ScannedFace {
                provenance: FaceProvenance::SystemScan(path.to_owned()),
                face_index: index,
                digest: ScannedDigest::Full(hash),
                metadata: Arc::new(metadata),
                cmap: Arc::from(cmap),
                glyph_count: parsed
                    .as_ref()
                    .map_or(0, ttf_parser::Face::number_of_glyphs),
                #[cfg(feature = "cluster-fallback")]
                os2: raw
                    .table(ttf_parser::Tag::from_bytes(b"OS/2"))
                    .and_then(|table| table.first_chunk::<78>())
                    .copied(),
            });
            self.fingerprint.update(hash);
            self.fingerprint.update(index.to_be_bytes());
        }
        Ok(())
    }

    fn file_lazy(&mut self, path: &Path) -> Result<(), Error> {
        self.control.check(Stage::Discovery)?;
        let limits = self.loader.limits;
        self.loader.stats.system_files = self.loader.stats.system_files.saturating_add(1);
        check_limit(
            ResourceKind::SystemFiles,
            self.loader.stats.system_files,
            limits.max_system_files,
        )?;
        verify_font_file(path, self.control, Stage::Discovery)?;
        let (mut file, len) = open_font_file(path)?;
        if len > limits.max_single_source_bytes as u64 {
            self.loader.stats.skipped_oversized_files =
                self.loader.stats.skipped_oversized_files.saturating_add(1);
            return Ok(());
        }
        if len < 12 {
            return Ok(());
        }
        let stamp_before = FileStamp::of_file(&file);
        let initial_scan_bytes = self.loader.stats.system_scan_bytes;
        let primary_names = self.loader.primary_names;
        let base_cmap_bytes = self.loader.stats.system_cmap_bytes;
        let base_metadata_bytes = self.loader.stats.metadata_bytes;

        let mut reader = LazyFileReader {
            path,
            file: &mut file,
            len,
            scan_bytes: &mut self.loader.stats.system_scan_bytes,
            max_scan_bytes: limits.max_system_scan_bytes,
            control: self.control,
        };
        let mut header = [0u8; 12];
        reader.read_at(0, &mut header)?;
        let mut probe_hasher = Sha256::new();
        probe_hasher.update(LAZY_PROBE_DOMAIN);
        probe_hasher.update(len.to_be_bytes());
        let face_offsets: Vec<u64> = if &header[..4] == b"ttcf" {
            let count = be_u32(&header[8..12]);
            if count == 0 {
                return Ok(());
            }
            check_limit(
                ResourceKind::SystemFaces,
                self.loader
                    .stats
                    .initial_faces
                    .saturating_add(self.existing_scanned_faces)
                    .saturating_add(self.faces.len())
                    .saturating_add(count as usize),
                limits.max_system_faces,
            )?;
            let offsets_len = (count as usize).saturating_mul(4);
            if 12 + offsets_len as u64 > len {
                return Ok(());
            }
            let offset_bytes = reader.read_vec(12, offsets_len)?;
            probe_hasher.update(b"ttcf");
            probe_hasher.update(count.to_be_bytes());
            let mut offsets = Vec::with_capacity(count as usize);
            for chunk in offset_bytes.as_chunks::<4>().0 {
                let offset = u32::from_be_bytes(*chunk);
                probe_hasher.update(offset.to_be_bytes());
                offsets.push(u64::from(offset));
            }
            offsets
        } else if is_sfnt_tag(&header[..4]) {
            check_limit(
                ResourceKind::SystemFaces,
                self.loader
                    .stats
                    .initial_faces
                    .saturating_add(self.existing_scanned_faces)
                    .saturating_add(self.faces.len())
                    .saturating_add(1),
                limits.max_system_faces,
            )?;
            probe_hasher.update(b"sfnt");
            probe_hasher.update(1u32.to_be_bytes());
            probe_hasher.update(0u32.to_be_bytes());
            vec![0]
        } else {
            return Ok(());
        };

        struct PendingLazyFace {
            index: u32,
            metadata: FaceMetadata,
            cmap: Arc<[u8]>,
            glyph_count: u16,
            #[cfg(feature = "cluster-fallback")]
            os2: Option<[u8; 78]>,
        }

        let mut pending = Vec::with_capacity(face_offsets.len());
        let mut pending_cmap_bytes = 0usize;
        let mut pending_metadata_bytes = 0usize;
        let mut range_digests: HashMap<(u64, usize), ContentDigest> = HashMap::new();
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

            // Check cmap size against the cmap budget BEFORE reading or allocating table bytes.
            let cmap_slice = match find_table(&dir, b"cmap") {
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
                    check_limit(
                        ResourceKind::SystemCmapBytes,
                        projected,
                        limits.max_system_cmap_bytes,
                    )?;
                    let bytes = if let Some(cached) = shared_cmaps.get(&(offset, table_len)) {
                        Arc::clone(cached)
                    } else {
                        let data: Arc<[u8]> = Arc::from(reader.read_vec(offset, table_len)?);
                        shared_cmaps.insert((offset, table_len), Arc::clone(&data));
                        data
                    };
                    Some((offset, table_len, bytes))
                }
                _ => None,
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
                cmap_slice.as_ref().map(|(o, _, b)| (*o, b.as_ref())),
            ] {
                update_probed_table_digest(
                    &mut probe_hasher,
                    &mut range_digests,
                    entry,
                    self.control,
                    Stage::Discovery,
                )?;
            }

            let parsed = match (
                head.as_ref().map(|(_, b)| b.as_slice()),
                hhea.as_ref().map(|(_, b)| b.as_slice()),
                maxp.as_ref().map(|(_, b)| b.as_slice()),
            ) {
                (Some(head), Some(hhea), Some(maxp)) => {
                    ttf_parser::Face::from_raw_tables(ttf_parser::RawFaceTables {
                        head,
                        hhea,
                        maxp,
                        hmtx: hmtx.as_ref().map(|(_, b)| b.as_slice()),
                        cmap: cmap_slice.as_ref().map(|(_, _, b)| b.as_ref()),
                        name: name.as_ref().map(|(_, b)| b.as_slice()),
                        os2: os2.as_ref().map(|(_, b)| b.as_slice()),
                        post: post.as_ref().map(|(_, b)| b.as_slice()),
                        ..Default::default()
                    })
                    .ok()
                }
                _ => None,
            };
            let current_metadata_bytes = base_metadata_bytes.saturating_add(pending_metadata_bytes);
            let Some(metadata) = FaceMetadata::parse_probed(
                primary_names,
                parsed.as_ref(),
                head.as_ref().map(|(_, b)| b.as_slice()),
                name.as_ref().map(|(_, b)| b.as_slice()),
                os2.as_ref().map(|(_, b)| b.as_slice()),
                post.as_ref().map(|(_, b)| b.as_slice()),
                fvar.as_ref().map(|(_, b)| b.as_slice()),
                current_metadata_bytes,
                limits.max_metadata_bytes,
                self.control,
                Stage::Discovery,
            )?
            else {
                continue;
            };
            let glyph_count = parsed
                .as_ref()
                .map_or(0, ttf_parser::Face::number_of_glyphs);
            let has_parsed = parsed.is_some();
            let cmap: Arc<[u8]> = if has_parsed {
                cmap_slice
                    .map(|(_, _, bytes)| bytes)
                    .unwrap_or_else(|| Arc::from(&[][..]))
            } else {
                Arc::from(&[][..])
            };
            let next_cmap_bytes = checked_cmap_bytes(
                &cmap,
                self.control,
                Stage::Discovery,
                base_cmap_bytes.saturating_add(pending_cmap_bytes),
                limits,
            )?;
            pending_cmap_bytes = next_cmap_bytes.saturating_sub(base_cmap_bytes);
            let meta_cost = size_of::<FaceMetadata>().saturating_add(metadata.heap_bytes());
            pending_metadata_bytes = pending_metadata_bytes.saturating_add(meta_cost);
            #[cfg(feature = "cluster-fallback")]
            let os2_prefix = os2
                .as_ref()
                .and_then(|(_, table)| table.first_chunk::<78>())
                .copied();
            pending.push(PendingLazyFace {
                index,
                metadata,
                cmap,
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
            self.loader.stats.system_scan_bytes = initial_scan_bytes;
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
        if !self.hashes.insert(probe_digest) {
            return Ok(());
        }
        let shared_resolved = Arc::new(OnceLock::new());
        for member in pending {
            self.control.check(Stage::Discovery)?;
            if !self
                .loader
                .descriptors
                .insert(Descriptor::of(&member.metadata))
            {
                continue;
            }
            let stats = &mut self.loader.stats;
            stats.system_cmap_bytes = checked_cmap_bytes(
                &member.cmap,
                self.control,
                Stage::Discovery,
                stats.system_cmap_bytes,
                limits,
            )?;
            stats.metadata_bytes = stats
                .metadata_bytes
                .saturating_add(size_of::<FaceMetadata>())
                .saturating_add(member.metadata.heap_bytes());
            check_limit(
                ResourceKind::MetadataBytes,
                stats.metadata_bytes,
                limits.max_metadata_bytes,
            )?;
            self.faces.push(ScannedFace {
                provenance: FaceProvenance::SystemScan(path.to_owned()),
                face_index: member.index,
                digest: ScannedDigest::Lazy {
                    probe_digest,
                    stamp: stamp_before,
                    resolved: Arc::clone(&shared_resolved),
                },
                metadata: Arc::new(member.metadata),
                cmap: member.cmap,
                glyph_count: member.glyph_count,
                #[cfg(feature = "cluster-fallback")]
                os2: member.os2,
            });
            self.fingerprint.update(probe_digest);
            self.fingerprint.update(member.index.to_be_bytes());
        }
        Ok(())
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
        let mut buf = vec![0u8; len];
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
    let header = &bytes[..12];
    let mut hasher = Sha256::new();
    hasher.update(LAZY_PROBE_DOMAIN);
    hasher.update(len.to_be_bytes());
    let face_offsets: Vec<u64> = if &header[..4] == b"ttcf" {
        let count = be_u32(&header[8..12]);
        if count == 0 {
            return Ok(None);
        }
        let Some(offsets_len) = (count as usize).checked_mul(4) else {
            return Ok(None);
        };
        let Some(offset_bytes) = bytes.get(12..12 + offsets_len) else {
            return Ok(None);
        };
        hasher.update(b"ttcf");
        hasher.update(count.to_be_bytes());
        let mut offsets = Vec::with_capacity(count as usize);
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
    matches!(tag, b"\0\x01\0\0" | b"OTTO" | b"true")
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
    #[cfg(all(
        unix,
        not(any(target_vendor = "apple", target_os = "android", target_family = "wasm"))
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
