//! Bounded static discovery from font directories.

use std::path::PathBuf;

/// Requests metadata and cmap indexing from standard or caller-supplied roots.
#[derive(Debug, Clone, Default)]
pub struct SystemScanner {
    roots: Option<Vec<PathBuf>>,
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
        }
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
    error::Error,
    face::{ContentDigest, FaceKey, FaceMetadata, FaceProvenance, digest},
    source::{DirectoryWalk, open_font_file, read_bounded_file, verify_font_file},
};
#[cfg(not(target_family = "wasm"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_family = "wasm"))]
use std::{collections::HashSet, path::Path, sync::Arc};

#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub(crate) struct ScannedFace {
    pub(crate) provenance: FaceProvenance,
    pub(crate) key: FaceKey,
    pub(crate) metadata: Arc<FaceMetadata>,
    pub(crate) cmap: Vec<u8>,
    pub(crate) glyph_count: u16,
    #[cfg(feature = "cluster-fallback")]
    pub(crate) os2: Option<[u8; 78]>,
}

#[cfg(not(target_family = "wasm"))]
impl ScannedFace {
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
        let mut scan = Scan {
            hashes: loader.blobs.keys().copied().collect(),
            loader,
            control,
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
    hashes.extend(existing_scanned.iter().map(|face| face.key.content_digest));
    let mut scan = Scan {
        hashes,
        loader,
        control,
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
    faces: Vec<ScannedFace>,
    existing_scanned_faces: usize,
    hashes: HashSet<ContentDigest>,
    fingerprint: Sha256,
    buffer: Vec<u8>,
}

#[cfg(not(target_family = "wasm"))]
impl Scan<'_, '_> {
    fn file(&mut self, path: &Path) -> Result<(), Error> {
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
        let (mut file, len) = open_font_file(path)?;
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
                key: FaceKey {
                    content_digest: hash,
                    face_index: index,
                },
                metadata: Arc::new(metadata),
                cmap: cmap.to_vec(),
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
