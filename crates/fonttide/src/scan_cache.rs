//! Compact, bounded, SHA-256-verified binary snapshot for cold-start system scan caching.
//!
//! Stores per-file `FileStamp` and probed face metadata (`FaceMetadata`, `cmap`, `FaceProbe`,
//! `OS/2` prefix) without any external serialization dependencies. Corrupted, truncated,
//! mismatched, or over-budget caches degrade gracefully to a normal directory scan.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::budget::FontLimits;
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{
    ColorTableFlags, ContentDigest, FaceMetadata, FaceProvenance, FamilyNameKind,
    FontClassification, FontStretch, FontStyle, FontWeight, LocalizedFamilyName, VariationAxis,
};
use crate::scan::{FaceProbe, ScanEntryKey, ScannedDigest, ScannedFace, ScannedFileEntry};
use crate::source::FileStamp;

const MAGIC: [u8; 4] = *b"FTIC";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 4 + 4 + 1 + 1 + 4;
const TRAILER_LEN: usize = 32;
const MAX_CACHE_BYTES_HARD_CAP: usize = 128 * 1024 * 1024;
const MAX_FACES_PER_FILE: usize = 4096;
const MAX_FAMILIES_PER_FACE: usize = 2048;
const MAX_AXES_PER_FACE: usize = 256;
const MAX_PROBE_TABLES: usize = 64;
const MAX_EXTRA_PS_NAMES: usize = 256;

const FLAG_LAZY_HASHING: u8 = 1 << 0;
const FLAG_PRIMARY_NAMES: u8 = 1 << 1;

const fn current_platform_tag() -> u8 {
    if cfg!(unix) {
        1
    } else if cfg!(windows) {
        2
    } else {
        0
    }
}

pub(crate) struct CachedFileEntry {
    pub(crate) stamp: FileStamp,
    pub(crate) oversized: bool,
    pub(crate) digest: Option<ContentDigest>,
    pub(crate) digest_is_full: bool,
    pub(crate) file_len: Option<u64>,
    pub(crate) faces: Vec<ScannedFace>,
}

pub(crate) struct DecodedScanCache {
    pub(crate) entries: HashMap<PathBuf, CachedFileEntry>,
}

pub(crate) fn encode(
    scanned_entries: &BTreeMap<ScanEntryKey, ScannedFileEntry>,
    lazy_hashing: bool,
    primary_names: bool,
    control: &dyn Checkpoint,
) -> Result<Vec<u8>, Error> {
    control.check(Stage::Discovery)?;
    // Deduplicate by canonical path and omit entries with shadowed faces or duplicate digests so
    // every cached entry contains the complete, self-contained face set of its physical file.
    let mut unique: Vec<&ScannedFileEntry> = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();
    for entry in scanned_entries.values() {
        if entry.skipped_as_duplicate_digest
            || !entry.shadowed_descriptors.is_empty()
            || entry.stamp.is_none()
        {
            continue;
        }
        if seen_paths.insert(entry.canonical_path.as_path()) {
            unique.push(entry);
        }
    }

    let mut out = Vec::with_capacity(HEADER_LEN + unique.len().saturating_mul(256) + TRAILER_LEN);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.push(current_platform_tag());
    let mut flags = 0u8;
    if lazy_hashing {
        flags |= FLAG_LAZY_HASHING;
    }
    if primary_names {
        flags |= FLAG_PRIMARY_NAMES;
    }
    out.push(flags);
    let count = u32::try_from(unique.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&count.to_be_bytes());

    for (idx, entry) in unique.into_iter().take(count as usize).enumerate() {
        if idx.is_multiple_of(16) {
            control.check(Stage::Discovery)?;
        }
        let stamp = entry.stamp.expect("filtered to entries with stamp");
        encode_path(&mut out, &entry.canonical_path);
        encode_stamp(&mut out, stamp);
        out.push(u8::from(entry.oversized));
        encode_opt_digest(&mut out, entry.digest);
        out.push(u8::from(entry.digest_is_full));
        encode_opt_u64(&mut out, entry.file_len);

        let face_count = u32::try_from(entry.published_faces.len()).unwrap_or(0);
        out.extend_from_slice(&face_count.to_be_bytes());
        for face in entry.published_faces.iter().take(face_count as usize) {
            encode_face(&mut out, face);
        }
    }

    control.check(Stage::Discovery)?;
    let mut hasher = Sha256::new();
    for chunk in out.chunks(64 * 1024) {
        control.check(Stage::Discovery)?;
        hasher.update(chunk);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    out.extend_from_slice(&digest);
    Ok(out)
}

/// Decodes a serialized scan cache.
///
/// Only cooperative cancellation (`Error::Aborted`) is returned as `Err`; any header mismatch,
/// checksum failure, truncation, or budget violation gracefully yields `Ok(None)` so discovery
/// transparently falls back to a fresh filesystem scan.
pub(crate) fn decode(
    bytes: &[u8],
    expected_lazy_hashing: bool,
    expected_primary_names: bool,
    limits: &FontLimits,
    control: &dyn Checkpoint,
) -> Result<Option<DecodedScanCache>, Error> {
    control.check(Stage::Discovery)?;
    let max_bytes = limits
        .max_system_cmap_bytes
        .saturating_add(limits.max_metadata_bytes)
        .saturating_add(8 * 1024 * 1024)
        .min(MAX_CACHE_BYTES_HARD_CAP);
    if bytes.len() < HEADER_LEN + TRAILER_LEN || bytes.len() > max_bytes {
        return Ok(None);
    }
    let (payload, trailer) = bytes.split_at(bytes.len() - TRAILER_LEN);
    let mut hasher = Sha256::new();
    for chunk in payload.chunks(64 * 1024) {
        control.check(Stage::Discovery)?;
        hasher.update(chunk);
    }
    let computed: [u8; 32] = hasher.finalize().into();
    if computed.as_slice() != trailer {
        return Ok(None);
    }

    let mut cursor = Cursor::new(payload);
    let Some(magic) = cursor.read_array::<4>() else {
        return Ok(None);
    };
    if magic != MAGIC {
        return Ok(None);
    }
    let Some(version) = cursor.read_u32() else {
        return Ok(None);
    };
    if version != VERSION {
        return Ok(None);
    }
    let Some(platform_tag) = cursor.read_u8() else {
        return Ok(None);
    };
    if platform_tag != current_platform_tag() {
        return Ok(None);
    }
    let Some(flags) = cursor.read_u8() else {
        return Ok(None);
    };
    let lazy_hashing = (flags & FLAG_LAZY_HASHING) != 0;
    let primary_names = (flags & FLAG_PRIMARY_NAMES) != 0;
    if (flags & !(FLAG_LAZY_HASHING | FLAG_PRIMARY_NAMES)) != 0
        || lazy_hashing != expected_lazy_hashing
        || primary_names != expected_primary_names
    {
        return Ok(None);
    }
    let Some(entry_count) = cursor.read_u32() else {
        return Ok(None);
    };
    let entry_count = entry_count as usize;
    if entry_count > limits.max_system_files {
        return Ok(None);
    }

    let mut entries = HashMap::new();
    if entries.try_reserve(entry_count.min(4096)).is_err() {
        return Ok(None);
    }
    for idx in 0..entry_count {
        if idx.is_multiple_of(16) {
            control.check(Stage::Discovery)?;
        }
        let Some(path) = decode_path(&mut cursor) else {
            return Ok(None);
        };
        let Some(stamp) = decode_stamp(&mut cursor) else {
            return Ok(None);
        };
        let Some(oversized) = cursor.read_bool() else {
            return Ok(None);
        };
        let Some(digest) = decode_opt_digest(&mut cursor) else {
            return Ok(None);
        };
        let Some(digest_is_full) = cursor.read_bool() else {
            return Ok(None);
        };
        let Some(file_len) = decode_opt_u64(&mut cursor) else {
            return Ok(None);
        };
        let Some(face_count) = cursor.read_u32() else {
            return Ok(None);
        };
        let face_count = face_count as usize;
        if face_count > MAX_FACES_PER_FILE || face_count > limits.max_system_faces {
            return Ok(None);
        }
        let mut faces = Vec::new();
        if faces.try_reserve_exact(face_count).is_err() {
            return Ok(None);
        }
        for _ in 0..face_count {
            let Some(face) = decode_face(&mut cursor, &path, stamp) else {
                return Ok(None);
            };
            faces.push(face);
        }
        entries.insert(
            path,
            CachedFileEntry {
                stamp,
                oversized,
                digest,
                digest_is_full,
                file_len,
                faces,
            },
        );
    }
    if cursor.remaining() != 0 {
        return Ok(None);
    }
    Ok(Some(DecodedScanCache { entries }))
}

fn encode_path(out: &mut Vec<u8>, path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = path.as_os_str().as_bytes();
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(bytes);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        out.extend_from_slice(&(units.len() as u32).to_be_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let s = path.to_string_lossy();
        encode_str(out, s.as_ref());
    }
}

fn decode_path(cursor: &mut Cursor<'_>) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let len = cursor.read_u32()? as usize;
        let bytes = cursor.read_bytes(len)?;
        Some(PathBuf::from(OsStr::from_bytes(bytes)))
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        let count = cursor.read_u32()? as usize;
        let byte_len = count.checked_mul(2)?;
        let raw = cursor.read_bytes(byte_len)?;
        let mut units = Vec::new();
        units.try_reserve_exact(count).ok()?;
        for pair in raw.as_chunks::<2>().0 {
            units.push(u16::from_be_bytes(*pair));
        }
        Some(PathBuf::from(OsString::from_wide(&units)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let s = decode_str(cursor)?;
        Some(PathBuf::from(s))
    }
}

fn encode_stamp(out: &mut Vec<u8>, stamp: FileStamp) {
    out.extend_from_slice(&stamp.len.to_be_bytes());
    match stamp.modified {
        Some(time) => {
            out.push(1);
            match time.duration_since(UNIX_EPOCH) {
                Ok(dur) => {
                    out.push(0);
                    out.extend_from_slice(&dur.as_secs().to_be_bytes());
                    out.extend_from_slice(&dur.subsec_nanos().to_be_bytes());
                }
                Err(err) => {
                    let dur = err.duration();
                    out.push(1);
                    out.extend_from_slice(&dur.as_secs().to_be_bytes());
                    out.extend_from_slice(&dur.subsec_nanos().to_be_bytes());
                }
            }
        }
        None => out.push(0),
    }
    #[cfg(unix)]
    {
        out.extend_from_slice(&stamp.dev.to_be_bytes());
        out.extend_from_slice(&stamp.ino.to_be_bytes());
        out.extend_from_slice(&stamp.ctime.to_be_bytes());
        out.extend_from_slice(&stamp.ctime_nsec.to_be_bytes());
    }
    #[cfg(windows)]
    {
        out.extend_from_slice(&stamp.creation_time.to_be_bytes());
        out.extend_from_slice(&stamp.last_write_time.to_be_bytes());
    }
}

fn decode_stamp(cursor: &mut Cursor<'_>) -> Option<FileStamp> {
    let len = cursor.read_u64()?;
    let modified = match cursor.read_u8()? {
        0 => None,
        1 => {
            let negative = cursor.read_bool()?;
            let secs = cursor.read_u64()?;
            let nanos = cursor.read_u32()?;
            if nanos >= 1_000_000_000 {
                return None;
            }
            let dur = Duration::new(secs, nanos);
            let time = if negative {
                UNIX_EPOCH.checked_sub(dur)?
            } else {
                UNIX_EPOCH.checked_add(dur)?
            };
            Some(time)
        }
        _ => return None,
    };
    #[cfg(unix)]
    {
        let dev = cursor.read_u64()?;
        let ino = cursor.read_u64()?;
        let ctime = cursor.read_i64()?;
        let ctime_nsec = cursor.read_i64()?;
        Some(FileStamp {
            len,
            modified,
            dev,
            ino,
            ctime,
            ctime_nsec,
        })
    }
    #[cfg(windows)]
    {
        let creation_time = cursor.read_u64()?;
        let last_write_time = cursor.read_u64()?;
        Some(FileStamp {
            len,
            modified,
            creation_time,
            last_write_time,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        Some(FileStamp { len, modified })
    }
}

fn encode_opt_digest(out: &mut Vec<u8>, digest: Option<ContentDigest>) {
    match digest {
        Some(d) => {
            out.push(1);
            out.extend_from_slice(&d);
        }
        None => out.push(0),
    }
}

fn decode_opt_digest(cursor: &mut Cursor<'_>) -> Option<Option<ContentDigest>> {
    match cursor.read_u8()? {
        0 => Some(None),
        1 => Some(Some(cursor.read_array::<32>()?)),
        _ => None,
    }
}

fn encode_opt_u64(out: &mut Vec<u8>, value: Option<u64>) {
    match value {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_be_bytes());
        }
        None => out.push(0),
    }
}

fn decode_opt_u64(cursor: &mut Cursor<'_>) -> Option<Option<u64>> {
    match cursor.read_u8()? {
        0 => Some(None),
        1 => Some(Some(cursor.read_u64()?)),
        _ => None,
    }
}

fn encode_str(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn decode_str(cursor: &mut Cursor<'_>) -> Option<String> {
    let len = cursor.read_u32()? as usize;
    let bytes = cursor.read_bytes(len)?;
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

fn encode_opt_str(out: &mut Vec<u8>, value: Option<&str>) {
    match value {
        Some(s) => {
            out.push(1);
            encode_str(out, s);
        }
        None => out.push(0),
    }
}

fn decode_opt_str(cursor: &mut Cursor<'_>) -> Option<Option<String>> {
    match cursor.read_u8()? {
        0 => Some(None),
        1 => Some(Some(decode_str(cursor)?)),
        _ => None,
    }
}

fn encode_face(out: &mut Vec<u8>, face: &ScannedFace) {
    out.extend_from_slice(&face.face_index.to_be_bytes());
    match &face.digest {
        ScannedDigest::Full(d) => {
            out.push(0);
            out.extend_from_slice(d);
        }
        ScannedDigest::Lazy {
            probe_digest,
            resolved,
            ..
        } => {
            out.push(1);
            out.extend_from_slice(probe_digest);
            encode_opt_digest(out, resolved.get().copied());
        }
    }
    match &face.probe {
        Some(probe) => {
            out.push(1);
            out.extend_from_slice(&probe.directory);
            let count = u32::try_from(probe.tables.len()).unwrap_or(0);
            out.extend_from_slice(&count.to_be_bytes());
            for &(tag, len, digest) in probe.tables.iter().take(count as usize) {
                out.extend_from_slice(&tag);
                out.extend_from_slice(&(len as u64).to_be_bytes());
                out.extend_from_slice(&digest);
            }
        }
        None => out.push(0),
    }

    let meta = &face.metadata;
    let fam_count = u32::try_from(meta.families.len()).unwrap_or(0);
    out.extend_from_slice(&fam_count.to_be_bytes());
    for fam in meta.families.iter().take(fam_count as usize) {
        encode_str(out, &fam.name);
        encode_opt_str(out, fam.language.as_deref());
        let kind_byte = match fam.kind {
            FamilyNameKind::Typographic => 0u8,
            FamilyNameKind::Legacy => 1u8,
            FamilyNameKind::WeightStretchStyle => 2u8,
        };
        out.push(kind_byte);
    }
    encode_opt_str(out, meta.post_script_name.as_deref());
    out.extend_from_slice(&meta.weight.0.to_be_bytes());
    out.push(meta.stretch.to_number() as u8);
    let style_byte = match meta.style {
        FontStyle::Normal => 0u8,
        FontStyle::Italic => 1u8,
        FontStyle::Oblique => 2u8,
    };
    out.push(style_byte);
    out.push(u8::from(meta.monospaced));
    let class_byte = match meta.classification {
        FontClassification::Unclassified => 0u8,
        FontClassification::Serif => 1u8,
        FontClassification::Sans => 2u8,
        FontClassification::Monospace => 3u8,
        FontClassification::Symbolic => 4u8,
        FontClassification::LastResort => 5u8,
        FontClassification::SymbolEncoding => 6u8,
    };
    out.push(class_byte);
    out.push(meta.color_tables.bits());

    let axis_count = u32::try_from(meta.variation_axes.len()).unwrap_or(0);
    out.extend_from_slice(&axis_count.to_be_bytes());
    for axis in meta.variation_axes.iter().take(axis_count as usize) {
        out.extend_from_slice(&axis.tag);
        out.extend_from_slice(&axis.min_value.to_bits().to_be_bytes());
        out.extend_from_slice(&axis.default_value.to_bits().to_be_bytes());
        out.extend_from_slice(&axis.max_value.to_bits().to_be_bytes());
    }

    let extra_ps_count = u32::try_from(face.extra_post_script_names.len()).unwrap_or(0);
    out.extend_from_slice(&extra_ps_count.to_be_bytes());
    for ps in face
        .extra_post_script_names
        .iter()
        .take(extra_ps_count as usize)
    {
        encode_str(out, ps);
    }

    out.extend_from_slice(&(face.cmap.len() as u32).to_be_bytes());
    out.extend_from_slice(&face.cmap);
    out.extend_from_slice(&face.glyph_count.to_be_bytes());

    #[cfg(feature = "cluster-fallback")]
    match &face.os2 {
        Some(os2) => {
            out.push(1);
            out.extend_from_slice(os2);
        }
        None => out.push(0),
    }
    #[cfg(not(feature = "cluster-fallback"))]
    out.push(0);
}

fn decode_face(cursor: &mut Cursor<'_>, path: &Path, stamp: FileStamp) -> Option<ScannedFace> {
    let face_index = cursor.read_u32()?;
    let digest = match cursor.read_u8()? {
        0 => ScannedDigest::Full(cursor.read_array::<32>()?),
        1 => {
            let probe_digest = cursor.read_array::<32>()?;
            let resolved_opt = decode_opt_digest(cursor)?;
            let resolved = OnceLock::new();
            if let Some(full) = resolved_opt {
                let _ = resolved.set(full);
            }
            ScannedDigest::Lazy {
                probe_digest,
                stamp: Some(stamp),
                resolved: Arc::new(resolved),
            }
        }
        _ => return None,
    };
    let probe = match cursor.read_u8()? {
        0 => None,
        1 => {
            let directory = cursor.read_array::<32>()?;
            let table_count = cursor.read_u32()? as usize;
            if table_count > MAX_PROBE_TABLES {
                return None;
            }
            let mut tables = Vec::new();
            tables.try_reserve_exact(table_count).ok()?;
            for _ in 0..table_count {
                let tag = cursor.read_array::<4>()?;
                let len = usize::try_from(cursor.read_u64()?).ok()?;
                let td = cursor.read_array::<32>()?;
                tables.push((tag, len, td));
            }
            Some(Arc::new(FaceProbe { directory, tables }))
        }
        _ => return None,
    };

    let fam_count = cursor.read_u32()? as usize;
    if fam_count == 0 || fam_count > MAX_FAMILIES_PER_FACE {
        return None;
    }
    let mut families = Vec::new();
    families.try_reserve_exact(fam_count).ok()?;
    for _ in 0..fam_count {
        let name = decode_str(cursor)?;
        let language = decode_opt_str(cursor)?;
        let kind = match cursor.read_u8()? {
            0 => FamilyNameKind::Typographic,
            1 => FamilyNameKind::Legacy,
            2 => FamilyNameKind::WeightStretchStyle,
            _ => return None,
        };
        families.push(LocalizedFamilyName {
            name,
            language,
            kind,
        });
    }
    let post_script_name = decode_opt_str(cursor)?;
    let weight = FontWeight(cursor.read_u16()?);
    let stretch = match cursor.read_u8()? {
        1 => FontStretch::UltraCondensed,
        2 => FontStretch::ExtraCondensed,
        3 => FontStretch::Condensed,
        4 => FontStretch::SemiCondensed,
        5 => FontStretch::Normal,
        6 => FontStretch::SemiExpanded,
        7 => FontStretch::Expanded,
        8 => FontStretch::ExtraExpanded,
        9 => FontStretch::UltraExpanded,
        _ => return None,
    };
    let style = match cursor.read_u8()? {
        0 => FontStyle::Normal,
        1 => FontStyle::Italic,
        2 => FontStyle::Oblique,
        _ => return None,
    };
    let monospaced = cursor.read_bool()?;
    let classification = match cursor.read_u8()? {
        0 => FontClassification::Unclassified,
        1 => FontClassification::Serif,
        2 => FontClassification::Sans,
        3 => FontClassification::Monospace,
        4 => FontClassification::Symbolic,
        5 => FontClassification::LastResort,
        6 => FontClassification::SymbolEncoding,
        _ => return None,
    };
    let color_tables = ColorTableFlags::from_bits_truncate(cursor.read_u8()?);

    let axis_count = cursor.read_u32()? as usize;
    if axis_count > MAX_AXES_PER_FACE {
        return None;
    }
    let mut variation_axes = Vec::new();
    variation_axes.try_reserve_exact(axis_count).ok()?;
    for _ in 0..axis_count {
        let tag = cursor.read_array::<4>()?;
        let min_value = f32::from_bits(cursor.read_u32()?);
        let default_value = f32::from_bits(cursor.read_u32()?);
        let max_value = f32::from_bits(cursor.read_u32()?);
        if !min_value.is_finite() || !default_value.is_finite() || !max_value.is_finite() {
            return None;
        }
        variation_axes.push(VariationAxis::new(tag, min_value, default_value, max_value));
    }

    let extra_ps_count = cursor.read_u32()? as usize;
    if extra_ps_count > MAX_EXTRA_PS_NAMES {
        return None;
    }
    let mut extra_ps = Vec::new();
    extra_ps.try_reserve_exact(extra_ps_count).ok()?;
    for _ in 0..extra_ps_count {
        extra_ps.push(decode_str(cursor)?);
    }

    let cmap_len = cursor.read_u32()? as usize;
    let cmap_bytes = cursor.read_bytes(cmap_len)?;
    let cmap: Arc<[u8]> = Arc::from(cmap_bytes);
    let glyph_count = cursor.read_u16()?;

    let os2_opt = match cursor.read_u8()? {
        0 => None,
        1 => Some(cursor.read_array::<78>()?),
        _ => return None,
    };
    #[cfg(not(feature = "cluster-fallback"))]
    let _ = os2_opt;

    Some(ScannedFace {
        stamp: Some(stamp),
        probe,
        provenance: FaceProvenance::SystemScan(path.to_path_buf()),
        face_index,
        digest,
        metadata: Arc::new(FaceMetadata {
            families,
            post_script_name,
            weight,
            stretch,
            style,
            monospaced,
            classification,
            color_tables,
            variation_axes,
        }),
        extra_post_script_names: Arc::from(extra_ps),
        cmap,
        glyph_count,
        #[cfg(feature = "cluster-fallback")]
        os2: os2_opt,
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn read_array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let slice = self.read_bytes(N)?;
        slice.try_into().ok()
    }

    fn read_u8(&mut self) -> Option<u8> {
        Some(self.read_array::<1>()?[0])
    }

    fn read_bool(&mut self) -> Option<bool> {
        match self.read_u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn read_u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.read_array::<2>()?))
    }

    fn read_u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.read_array::<4>()?))
    }

    fn read_u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.read_array::<8>()?))
    }

    #[cfg(unix)]
    fn read_i64(&mut self) -> Option<i64> {
        Some(i64::from_be_bytes(self.read_array::<8>()?))
    }
}
