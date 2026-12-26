//! Bounded, on-demand external glyph outline and color-bitmap readers.
//!
//! Reads individual `glyf` outlines (with transitive composite resolution), `CFF `/`CFF2`
//! CharStrings and subroutines, `sbix` strikes (with bounded `dupe` resolution), and
//! `CBLC`/`CBDT` color bitmaps via positional I/O (`OpenFilePool` on disk, zero-copy slices in
//! memory, or native table reads on pathless/sandboxed OS handles) without admitting full
//! multi-megabyte glyph or artwork tables into RAM.

use std::collections::{BTreeMap, HashMap};
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use std::path::PathBuf;
#[cfg(any(
    all(feature = "fs", not(target_family = "wasm")),
    all(feature = "platform-query", target_vendor = "apple")
))]
use std::sync::Arc;

use read_fonts::tables::glyf::Glyph;
use read_fonts::{FontData as ReadFontData, FontRead as _};

use crate::budget::{LimitExceeded, ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::error::source_changed;
use crate::face::FontData;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::io_pool::OpenFilePool;
use crate::materialize::{LocatedFace, LocatedSource, invalid};
use crate::sfnt::RawFace;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::source::FileStamp;

const MAX_BITMAP_STRIKES: usize = 256;
const MAX_CBLC_INDEX_SUBTABLES: usize = 65_536;
const MAX_SBIX_DUPE_HOPS: usize = 8;
const MAX_CFF_FD_COUNT: usize = 256;

/// Byte range `[offset..offset + len)` inside an OpenType SFNT table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalByteRange {
    pub offset: u32,
    pub len: u32,
}

impl ExternalByteRange {
    /// Returns `true` when this range contains zero bytes.
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Returns the exclusive end offset, or `None` on `u32` overflow.
    pub const fn end(self) -> Option<u32> {
        self.offset.checked_add(self.len)
    }
}

/// Resource ceilings enforced while indexing and reading external glyph/bitmap records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalGlyphLimits {
    /// Maximum composite glyph nesting depth (default `32`).
    pub max_composite_depth: usize,
    /// Maximum unique glyph records fetched for one composite glyph (default `256`).
    pub max_composite_glyphs: usize,
    /// Maximum bytes read for a single glyph, bitmap, or transitive composite set (default `2 MiB`).
    pub max_glyph_bytes: usize,
    /// Maximum cumulative bytes read for compact index tables (`loca`, CFF INDEX offset arrays,
    /// `FDSelect`, `CBLC`; default `8 MiB`).
    pub max_index_table_bytes: usize,
}

impl Default for ExternalGlyphLimits {
    fn default() -> Self {
        Self {
            max_composite_depth: 32,
            max_composite_glyphs: 256,
            max_glyph_bytes: 2 * 1024 * 1024,
            max_index_table_bytes: 8 * 1024 * 1024,
        }
    }
}

impl ExternalGlyphLimits {
    pub const fn with_max_composite_depth(mut self, depth: usize) -> Self {
        self.max_composite_depth = depth;
        self
    }

    pub const fn with_max_composite_glyphs(mut self, count: usize) -> Self {
        self.max_composite_glyphs = count;
        self
    }

    pub const fn with_max_glyph_bytes(mut self, bytes: usize) -> Self {
        self.max_glyph_bytes = bytes;
        self
    }

    pub const fn with_max_index_table_bytes(mut self, bytes: usize) -> Self {
        self.max_index_table_bytes = bytes;
        self
    }
}

/// Compact Font Format version backing an external outline table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalCffVersion {
    /// OpenType `CFF ` table (version 1.0).
    Cff1,
    /// OpenType `CFF2` table (version 2.0).
    Cff2,
}

impl ExternalCffVersion {
    pub const fn table_tag(self) -> [u8; 4] {
        match self {
            Self::Cff1 => *b"CFF ",
            Self::Cff2 => *b"CFF2",
        }
    }
}

/// Container format for an external color-bitmap strike.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalBitmapFormat {
    /// Apple/OpenType `sbix` standard bitmap graphics table.
    Sbix,
    /// Google/OpenType `CBLC` + `CBDT` color bitmap tables.
    Cbdt,
}

/// Lightweight descriptor for one color-bitmap strike advertised by an [`ExternalGlyphReader`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalBitmapStrike {
    pub format: ExternalBitmapFormat,
    pub ppem_x: u16,
    pub ppem_y: u16,
    pub ppi: Option<u16>,
    pub bit_depth: Option<u8>,
}

/// Per-glyph bitmap metrics decoded from `CBLC`/`CBDT` small or big glyph metric headers.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalBitmapMetrics {
    pub width: u8,
    pub height: u8,
    pub bearing_x: i8,
    pub bearing_y: i8,
    pub advance: u8,
}

/// One decoded color-bitmap glyph record read on demand from `sbix` or `CBDT`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalBitmapGlyph {
    pub format: ExternalBitmapFormat,
    pub origin_x: i16,
    pub origin_y: i16,
    /// Four-byte payload type tag (`b"png "`, `b"jpg "`, `b"tiff"`, `b"raw "`, or `b"cbdt"`).
    pub graphic_type: [u8; 4],
    /// Raw `CBDT` image format identifier (for example `17`, `18`, or `19` for PNGs) when
    /// `format == ExternalBitmapFormat::Cbdt`.
    pub cbdt_image_format: Option<u16>,
    /// Decoded `CBLC`/`CBDT` metrics when available.
    pub metrics: Option<ExternalBitmapMetrics>,
    /// Raw glyph image bytes (for example PNG bytes for `b"png "`).
    pub data: Vec<u8>,
}

/// One OpenType `SVG ` color-glyph document read on demand from an [`ExternalGlyphReader`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalSvgDocument {
    /// First glyph ID covered by this SVG document (inclusive).
    pub start_glyph_id: u16,
    /// Last glyph ID covered by this SVG document (inclusive).
    pub end_glyph_id: u16,
    /// Raw document bytes (UTF-8 SVG XML or RFC 1952 gzip-compressed SVGZ).
    pub data: Vec<u8>,
}

impl ExternalSvgDocument {
    /// Returns `true` when [`Self::data`] begins with the RFC 1952 gzip magic header
    /// (`0x1F, 0x8B`), indicating a compressed SVGZ payload.
    pub fn is_gzip_compressed(&self) -> bool {
        self.data.starts_with(&[0x1F, 0x8B])
    }
}

enum ReaderBacking {
    Memory {
        data: FontData,
        directory: BTreeMap<[u8; 4], (u32, u32)>,
    },
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    Disk {
        path: PathBuf,
        stamp: FileStamp,
        strict_symlinks: bool,
        pool: Arc<OpenFilePool>,
        max_open_files: usize,
        directory: BTreeMap<[u8; 4], (u32, u32)>,
    },
    #[cfg(all(feature = "platform-query", windows))]
    DirectWrite {
        face: windows::Win32::Graphics::DirectWrite::IDWriteFontFace,
        directory: BTreeMap<[u8; 4], (u32, u32)>,
    },
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    CoreText {
        face: Arc<crate::platform::coretext::NativeFace>,
        native_stamp: Option<FileStamp>,
    },
}

// SAFETY: Every `ReaderBacking` variant holds thread-safe owned/shared handles (`FontData`,
// `OpenFilePool`, COM `IDWriteFontFace` used strictly for read-only table fragment queries, or
// immutable `NativeFace`).
unsafe impl Send for ReaderBacking {}
unsafe impl Sync for ReaderBacking {}

impl ReaderBacking {
    fn table_len(&self, tag: &[u8; 4]) -> Option<u32> {
        match self {
            Self::Memory { directory, .. } => directory.get(tag).map(|&(_, len)| len),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            Self::Disk { directory, .. } => directory.get(tag).map(|&(_, len)| len),
            #[cfg(all(feature = "platform-query", windows))]
            Self::DirectWrite { directory, .. } => directory.get(tag).map(|&(_, len)| len),
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            Self::CoreText { face, .. } => face
                .has_table(tag, &crate::NoopCheckpoint)
                .ok()
                .filter(|&present| present)
                .map(|_| u32::MAX),
        }
    }

    fn read_table_exact(
        &self,
        tag: &[u8; 4],
        offset: u32,
        len: usize,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        control.check(Stage::Load)?;
        match self {
            Self::Memory { data, directory } => {
                let Some(&(table_offset, table_len)) = directory.get(tag) else {
                    return Ok(None);
                };
                let end = checked_range_end(offset, len, table_len)?;
                let start = (table_offset as usize)
                    .checked_add(offset as usize)
                    .ok_or_else(|| invalid("table range overflow"))?;
                let abs_end = (table_offset as usize)
                    .checked_add(end as usize)
                    .ok_or_else(|| invalid("table range overflow"))?;
                let slice = data
                    .as_bytes()
                    .get(start..abs_end)
                    .ok_or_else(|| invalid("table range outside font bytes"))?;
                let mut out = Vec::new();
                out.try_reserve_exact(len)
                    .map_err(|_| invalid("failed to allocate glyph buffer"))?;
                out.extend_from_slice(slice);
                Ok(Some(out))
            }
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            Self::Disk {
                path,
                stamp,
                strict_symlinks,
                pool,
                max_open_files,
                directory,
            } => {
                let Some(&(table_offset, table_len)) = directory.get(tag) else {
                    return Ok(None);
                };
                let _ = checked_range_end(offset, len, table_len)?;
                if len == 0 {
                    return Ok(Some(Vec::new()));
                }
                if *strict_symlinks {
                    crate::source::verify_font_file(path, control, Stage::Load).map_err(|err| {
                        match err {
                            Error::Aborted(_) => err,
                            _ => source_changed(path, "font path or ancestor changed"),
                        }
                    })?;
                }
                let file = pool.acquire(path, *stamp, *max_open_files, control, Stage::Load)?;
                let abs_offset = u64::from(table_offset)
                    .checked_add(u64::from(offset))
                    .ok_or_else(|| invalid("disk table offset overflow"))?;
                let mut out = alloc_zeroed(len)?;
                file.read_exact_at(abs_offset, &mut out, control, Stage::Load)?;
                if !file.verify_open_stamp() {
                    pool.evict_entry(path, *stamp);
                    return Err(source_changed(
                        path,
                        "font file changed while reading glyph",
                    ));
                }
                Ok(Some(out))
            }
            #[cfg(all(feature = "platform-query", windows))]
            Self::DirectWrite { face, directory } => {
                let Some(&(_, table_len)) = directory.get(tag) else {
                    return Ok(None);
                };
                let _ = checked_range_end(offset, len, table_len)?;
                if len == 0 {
                    return Ok(Some(Vec::new()));
                }
                let mut out = alloc_zeroed(len)?;
                crate::platform::dwrite::read_range(face, tag, offset as usize, &mut out)?;
                Ok(Some(out))
            }
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            Self::CoreText { face, native_stamp } => {
                if let (Some(path), Some(stamp)) = (face.path.as_deref(), *native_stamp) {
                    crate::materialize::check_path(path, stamp, false, control)?;
                }
                face.read_table_range(tag, offset, len, control)
            }
        }
    }

    fn read_full_table_bounded(
        &self,
        tag: &[u8; 4],
        max_bytes: usize,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        control.check(Stage::Load)?;
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let Self::CoreText { face, native_stamp } = self {
            if let (Some(path), Some(stamp)) = (face.path.as_deref(), *native_stamp) {
                crate::materialize::check_path(path, stamp, false, control)?;
            }
            return face.read_table_bounded(tag, max_bytes, control);
        }
        let Some(len) = self.table_len(tag) else {
            return Ok(None);
        };
        let len_usize = usize::try_from(len).map_err(|_| invalid("table length overflow"))?;
        check_limit(ResourceKind::SystemTableBytes, len_usize, max_bytes)?;
        self.read_table_exact(tag, 0, len_usize, control)
    }
}

struct LocaIndex {
    short_offsets: bool,
    data: Vec<u8>,
    num_glyphs: u32,
    glyf_len: u32,
}

impl LocaIndex {
    fn range(&self, gid: u32) -> Option<ExternalByteRange> {
        if gid >= self.num_glyphs {
            return None;
        }
        let start = self.offset_at(gid)?;
        let end = self.offset_at(gid + 1)?;
        if end < start || end > self.glyf_len {
            return None;
        }
        Some(ExternalByteRange {
            offset: start,
            len: end - start,
        })
    }

    fn offset_at(&self, idx: u32) -> Option<u32> {
        let i = usize::try_from(idx).ok()?;
        if self.short_offsets {
            let pos = i.checked_mul(2)?;
            let word = u16::from_be_bytes([*self.data.get(pos)?, *self.data.get(pos + 1)?]);
            Some(u32::from(word) * 2)
        } else {
            let pos = i.checked_mul(4)?;
            let slice: [u8; 4] = self.data.get(pos..pos + 4)?.try_into().ok()?;
            Some(u32::from_be_bytes(slice))
        }
    }
}

struct CffIndex {
    /// Byte span of the entire INDEX inside the `CFF `/`CFF2` table.
    table_range: ExternalByteRange,
    /// Offset from start of `CFF `/`CFF2` to the virtual byte preceding object data (`offsets` are 1-based).
    data_base: u32,
    /// Raw offset entries (`count + 1` offsets, stored compactly as `u32`).
    offsets: Vec<u32>,
}

impl CffIndex {
    fn count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    fn item_range(&self, index: u32) -> Option<ExternalByteRange> {
        let i = usize::try_from(index).ok()?;
        let start_rel = *self.offsets.get(i)?;
        let end_rel = *self.offsets.get(i + 1)?;
        if end_rel < start_rel {
            return None;
        }
        let offset = self.data_base.checked_add(start_rel)?;
        Some(ExternalByteRange {
            offset,
            len: end_rel - start_rel,
        })
    }
}

enum FdSelect {
    Format0(Vec<u8>),
    Ranges {
        ranges: Vec<(u32, u16)>,
        sentinel: u32,
    },
}

impl FdSelect {
    fn fd_index(&self, gid: u32) -> Option<u16> {
        match self {
            Self::Format0(bytes) => bytes.get(gid as usize).copied().map(u16::from),
            Self::Ranges { ranges, sentinel } => {
                if gid >= *sentinel {
                    return None;
                }
                let pos = ranges.partition_point(|&(first, _)| first <= gid);
                pos.checked_sub(1).map(|idx| ranges[idx].1)
            }
        }
    }
}

struct CffMetadata {
    version: ExternalCffVersion,
    charstrings: CffIndex,
    global_subrs: Option<CffIndex>,
    fd_select: Option<FdSelect>,
    local_subrs: Vec<Option<CffIndex>>,
}

impl CffMetadata {
    fn fd_index_for_glyph(&self, gid: u32) -> Option<u16> {
        if gid as usize >= self.charstrings.count() {
            return None;
        }
        if let Some(ref fd_select) = self.fd_select {
            fd_select.fd_index(gid)
        } else if self.local_subrs.len() == 1 {
            Some(0)
        } else {
            None
        }
    }

    fn local_subrs_for_glyph(&self, gid: u32) -> Option<&CffIndex> {
        let fd = self.fd_index_for_glyph(gid)? as usize;
        self.local_subrs.get(fd)?.as_ref()
    }
}

enum StrikeBacking {
    Sbix {
        strike_offset: u32,
        sbix_len: u32,
    },
    Cbdt {
        index_subtable_array_offset: u32,
        num_index_subtables: u32,
        start_glyph: u16,
        end_glyph: u16,
    },
}

struct BitmapMetadata {
    strikes: Vec<ExternalBitmapStrike>,
    backings: Vec<StrikeBacking>,
    cblc_data: Option<Vec<u8>>,
    cbdt_len: u32,
}

#[derive(Clone, Copy)]
struct SvgDocumentEntry {
    start_glyph_id: u16,
    end_glyph_id: u16,
    range: ExternalByteRange,
}

struct SvgMetadata {
    entries: Vec<SvgDocumentEntry>,
    sorted: bool,
}

impl SvgMetadata {
    fn find(&self, glyph_id: u16) -> Option<SvgDocumentEntry> {
        if self.sorted {
            let pos = self
                .entries
                .partition_point(|entry| entry.start_glyph_id <= glyph_id);
            let idx = pos.checked_sub(1)?;
            let entry = self.entries[idx];
            (glyph_id >= entry.start_glyph_id && glyph_id <= entry.end_glyph_id).then_some(entry)
        } else {
            self.entries
                .iter()
                .copied()
                .find(|entry| glyph_id >= entry.start_glyph_id && glyph_id <= entry.end_glyph_id)
        }
    }
}

/// On-demand reader for TrueType `glyf`, OpenType `CFF `/`CFF2`, `sbix`, `CBLC`/`CBDT`, and
/// OpenType `SVG ` glyph records backed by positional I/O without loading full outline/artwork
/// tables into RAM.
pub struct ExternalGlyphReader {
    backing: ReaderBacking,
    limits: ExternalGlyphLimits,
    num_glyphs: u32,
    loca: Option<LocaIndex>,
    cff: Option<CffMetadata>,
    bitmaps: Option<BitmapMetadata>,
    svg: Option<SvgMetadata>,
}

impl std::fmt::Debug for ExternalGlyphReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalGlyphReader")
            .field("num_glyphs", &self.num_glyphs)
            .field("has_glyf", &self.has_glyf())
            .field("cff_version", &self.cff_version())
            .field("bitmap_strikes", &self.bitmap_strikes().len())
            .field("has_svg", &self.has_svg())
            .finish_non_exhaustive()
    }
}

impl ExternalGlyphReader {
    pub(crate) fn open(
        located: &LocatedFace,
        limits: ExternalGlyphLimits,
        control: &dyn Checkpoint,
    ) -> Result<Self, Error> {
        control.check(Stage::Load)?;
        let backing = open_backing(located, control)?;
        let head = backing
            .read_table_exact(b"head", 0, 54, control)?
            .ok_or_else(|| invalid("missing head table"))?;
        if head.len() < 54 {
            return Err(invalid("truncated head table"));
        }
        let index_to_loc_format = i16::from_be_bytes([head[50], head[51]]);
        let maxp = backing
            .read_table_exact(b"maxp", 0, 6, control)?
            .ok_or_else(|| invalid("missing maxp table"))?;
        if maxp.len() < 6 {
            return Err(invalid("truncated maxp table"));
        }
        let num_glyphs = u32::from(u16::from_be_bytes([maxp[4], maxp[5]]));
        if num_glyphs == 0 {
            return Err(invalid("font has zero glyphs"));
        }

        let mut index_budget_used = 0usize;

        // 1. Optional TrueType `glyf` + `loca`.
        let loca = if let (Some(glyf_len), Some(_)) =
            (backing.table_len(b"glyf"), backing.table_len(b"loca"))
        {
            if matches!(index_to_loc_format, 0 | 1) {
                let short_offsets = index_to_loc_format == 0;
                let entry_size = if short_offsets { 2usize } else { 4usize };
                let needed = (num_glyphs as usize)
                    .checked_add(1)
                    .and_then(|n| n.checked_mul(entry_size))
                    .ok_or_else(|| invalid("loca length overflow"))?;
                let remaining = limits
                    .max_index_table_bytes
                    .saturating_sub(index_budget_used);
                let data = backing
                    .read_full_table_bounded(b"loca", remaining, control)?
                    .ok_or_else(|| invalid("missing loca table"))?;
                if data.len() < needed {
                    return Err(invalid("truncated loca table"));
                }
                index_budget_used = index_budget_used.saturating_add(data.len());
                let resolved_glyf_len = resolve_table_len(&backing, b"glyf", glyf_len, control)?;
                Some(LocaIndex {
                    short_offsets,
                    data,
                    num_glyphs,
                    glyf_len: resolved_glyf_len,
                })
            } else {
                None
            }
        } else {
            None
        };

        // 2. Optional streaming `CFF ` or `CFF2`.
        let cff = if let Some(raw_len) = backing.table_len(b"CFF2") {
            let cff_len = resolve_table_len(&backing, b"CFF2", raw_len, control)?;
            Some(parse_cff_streaming(
                &backing,
                ExternalCffVersion::Cff2,
                cff_len,
                num_glyphs,
                &limits,
                &mut index_budget_used,
                control,
            )?)
        } else if let Some(raw_len) = backing.table_len(b"CFF ") {
            let cff_len = resolve_table_len(&backing, b"CFF ", raw_len, control)?;
            Some(parse_cff_streaming(
                &backing,
                ExternalCffVersion::Cff1,
                cff_len,
                num_glyphs,
                &limits,
                &mut index_budget_used,
                control,
            )?)
        } else {
            None
        };

        // 3. Optional color-bitmap strikes (`sbix` and/or `CBLC` + `CBDT`).
        let bitmaps = parse_bitmap_metadata(
            &backing,
            num_glyphs,
            &limits,
            &mut index_budget_used,
            control,
        )?;

        // 4. Optional OpenType `SVG ` document index (streams header + document list only).
        let svg = parse_svg_metadata(&backing, &limits, &mut index_budget_used, control)?;

        Ok(Self {
            backing,
            limits,
            num_glyphs,
            loca,
            cff,
            bitmaps,
            svg,
        })
    }

    /// Returns the total glyph count declared in `maxp`.
    pub const fn num_glyphs(&self) -> u32 {
        self.num_glyphs
    }

    /// Returns `true` when this face exposes TrueType `glyf` + `loca` outlines.
    pub const fn has_glyf(&self) -> bool {
        self.loca.is_some()
    }

    /// Returns the byte range of `gid` inside the `glyf` table without performing `glyf` I/O.
    ///
    /// Empty glyphs (such as spaces) return `Some(ExternalByteRange { len: 0, .. })`.
    pub fn glyf_range(&self, gid: u32) -> Option<ExternalByteRange> {
        self.loca.as_ref()?.range(gid)
    }

    /// Reads the raw TrueType `glyf` record for `gid` on demand.
    ///
    /// Returns `Ok(None)` when the face has no `glyf`/`loca` or `gid` is out of range, and
    /// `Ok(Some(Vec::new()))` for empty glyphs without touching `glyf`.
    pub fn read_glyf_bytes(
        &self,
        gid: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        control.check(Stage::Load)?;
        let Some(range) = self.glyf_range(gid) else {
            return Ok(None);
        };
        if range.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let len = range.len as usize;
        check_limit(
            ResourceKind::SystemTableBytes,
            len,
            self.limits.max_glyph_bytes,
        )?;
        self.backing
            .read_table_exact(b"glyf", range.offset, len, control)
    }

    /// Reads the raw `glyf` record for `gid` together with all transitive composite component
    /// glyph records, deduplicating shared sub-glyphs and enforcing depth, glyph-count, byte,
    /// and cycle limits.
    pub fn read_glyf_with_composites(
        &self,
        gid: u32,
        control: &dyn Checkpoint,
    ) -> Result<Vec<(u32, Vec<u8>)>, Error> {
        control.check(Stage::Load)?;
        if self.loca.is_none() || gid >= self.num_glyphs {
            return Ok(Vec::new());
        }
        struct CompositeCollector<'a> {
            reader: &'a ExternalGlyphReader,
            control: &'a dyn Checkpoint,
            visited: HashMap<u32, Option<usize>>,
            order: Vec<u32>,
            payloads: HashMap<u32, Vec<u8>>,
            total_bytes: usize,
        }
        impl CompositeCollector<'_> {
            fn load(&mut self, gid: u32, depth: usize) -> Result<usize, Error> {
                self.control.check(Stage::Load)?;
                if depth > self.reader.limits.max_composite_depth {
                    return Err(LimitExceeded {
                        resource: ResourceKind::CompositeDepth,
                        actual: depth,
                        limit: self.reader.limits.max_composite_depth,
                    }
                    .into());
                }
                if let Some(&state) = self.visited.get(&gid) {
                    let height = state.ok_or_else(|| invalid("cyclic composite glyph"))?;
                    if depth.saturating_add(height) > self.reader.limits.max_composite_depth {
                        return Err(LimitExceeded {
                            resource: ResourceKind::CompositeDepth,
                            actual: depth.saturating_add(height),
                            limit: self.reader.limits.max_composite_depth,
                        }
                        .into());
                    }
                    return Ok(height);
                }
                if self.visited.len() >= self.reader.limits.max_composite_glyphs {
                    return Err(LimitExceeded {
                        resource: ResourceKind::CompositeGlyphs,
                        actual: self.visited.len() + 1,
                        limit: self.reader.limits.max_composite_glyphs,
                    }
                    .into());
                }
                let Some(range) = self.reader.glyf_range(gid) else {
                    return Err(invalid("composite component glyph out of range"));
                };
                let next_bytes = self.total_bytes.saturating_add(range.len as usize);
                check_limit(
                    ResourceKind::SystemTableBytes,
                    next_bytes,
                    self.reader.limits.max_glyph_bytes,
                )?;
                self.visited.insert(gid, None);
                self.order.push(gid);
                let bytes = if range.is_empty() {
                    Vec::new()
                } else {
                    self.reader
                        .backing
                        .read_table_exact(b"glyf", range.offset, range.len as usize, self.control)?
                        .ok_or_else(|| invalid("missing glyf table"))?
                };
                self.total_bytes = next_bytes;
                let mut height = 0usize;
                if !bytes.is_empty()
                    && let Ok(Glyph::Composite(composite)) = Glyph::read(ReadFontData::new(&bytes))
                {
                    for component in composite.components() {
                        let child_height = self.load(component.glyph.to_u32(), depth + 1)?;
                        height = height.max(child_height + 1);
                    }
                }
                self.visited.insert(gid, Some(height));
                self.payloads.insert(gid, bytes);
                Ok(height)
            }
        }

        let mut collector = CompositeCollector {
            reader: self,
            control,
            visited: HashMap::new(),
            order: Vec::new(),
            payloads: HashMap::new(),
            total_bytes: 0,
        };
        collector.load(gid, 0)?;
        let mut out = Vec::with_capacity(collector.order.len());
        for id in collector.order {
            if let Some(bytes) = collector.payloads.remove(&id) {
                out.push((id, bytes));
            }
        }
        Ok(out)
    }

    /// Returns the CFF format (`Cff1` or `Cff2`) when this face contains an OpenType CFF table.
    pub fn cff_version(&self) -> Option<ExternalCffVersion> {
        self.cff.as_ref().map(|cff| cff.version)
    }

    /// Returns the byte range of `gid`'s CharString inside the `CFF `/`CFF2` table.
    pub fn cff_charstring_range(&self, gid: u32) -> Option<ExternalByteRange> {
        self.cff.as_ref()?.charstrings.item_range(gid)
    }

    /// Reads the raw CFF/CFF2 CharString bytes for `gid` on demand.
    pub fn read_cff_charstring(
        &self,
        gid: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        control.check(Stage::Load)?;
        let Some(cff) = self.cff.as_ref() else {
            return Ok(None);
        };
        let Some(range) = cff.charstrings.item_range(gid) else {
            return Ok(None);
        };
        check_limit(
            ResourceKind::SystemTableBytes,
            range.len as usize,
            self.limits.max_glyph_bytes,
        )?;
        self.backing.read_table_exact(
            &cff.version.table_tag(),
            range.offset,
            range.len as usize,
            control,
        )
    }

    /// Returns the Font DICT index (`FDSelect`) governing `gid` for CID-keyed `CFF `/`CFF2` fonts.
    pub fn cff_fd_index(&self, gid: u32) -> Option<u16> {
        self.cff.as_ref()?.fd_index_for_glyph(gid)
    }

    /// Returns the full byte span of the Global Subr INDEX inside the `CFF `/`CFF2` table.
    pub fn cff_global_subrs_range(&self) -> Option<ExternalByteRange> {
        Some(self.cff.as_ref()?.global_subrs.as_ref()?.table_range)
    }

    /// Returns the number of entries in the CFF/CFF2 Global Subr INDEX.
    pub fn cff_global_subr_count(&self) -> usize {
        self.cff
            .as_ref()
            .and_then(|cff| cff.global_subrs.as_ref())
            .map_or(0, CffIndex::count)
    }

    /// Returns the byte range of Global Subr `index` inside the `CFF `/`CFF2` table.
    pub fn cff_global_subr_range(&self, index: u32) -> Option<ExternalByteRange> {
        self.cff.as_ref()?.global_subrs.as_ref()?.item_range(index)
    }

    /// Reads a single Global Subr payload on demand.
    pub fn read_cff_global_subr(
        &self,
        index: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        control.check(Stage::Load)?;
        let Some(cff) = self.cff.as_ref() else {
            return Ok(None);
        };
        let Some(range) = cff
            .global_subrs
            .as_ref()
            .and_then(|idx| idx.item_range(index))
        else {
            return Ok(None);
        };
        check_limit(
            ResourceKind::SystemTableBytes,
            range.len as usize,
            self.limits.max_glyph_bytes,
        )?;
        self.backing.read_table_exact(
            &cff.version.table_tag(),
            range.offset,
            range.len as usize,
            control,
        )
    }

    /// Returns the full byte span of the Local Subr INDEX governing `gid` inside `CFF `/`CFF2`.
    pub fn cff_local_subrs_range(&self, gid: u32) -> Option<ExternalByteRange> {
        Some(self.cff.as_ref()?.local_subrs_for_glyph(gid)?.table_range)
    }

    /// Returns the number of entries in the Local Subr INDEX governing `gid`.
    pub fn cff_local_subr_count(&self, gid: u32) -> usize {
        self.cff
            .as_ref()
            .and_then(|cff| cff.local_subrs_for_glyph(gid))
            .map_or(0, CffIndex::count)
    }

    /// Returns the byte range of Local Subr `index` for `gid` inside `CFF `/`CFF2`.
    pub fn cff_local_subr_range(&self, gid: u32, index: u32) -> Option<ExternalByteRange> {
        self.cff
            .as_ref()?
            .local_subrs_for_glyph(gid)?
            .item_range(index)
    }

    /// Reads a single Local Subr payload for `gid` on demand.
    pub fn read_cff_local_subr(
        &self,
        gid: u32,
        index: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        control.check(Stage::Load)?;
        let Some(cff) = self.cff.as_ref() else {
            return Ok(None);
        };
        let Some(range) = cff
            .local_subrs_for_glyph(gid)
            .and_then(|subrs| subrs.item_range(index))
        else {
            return Ok(None);
        };
        check_limit(
            ResourceKind::SystemTableBytes,
            range.len as usize,
            self.limits.max_glyph_bytes,
        )?;
        self.backing.read_table_exact(
            &cff.version.table_tag(),
            range.offset,
            range.len as usize,
            control,
        )
    }

    /// Returns the color-bitmap strikes (`sbix` and/or `CBLC`/`CBDT`) advertised by this face.
    pub fn bitmap_strikes(&self) -> &[ExternalBitmapStrike] {
        self.bitmaps
            .as_ref()
            .map_or(&[], |meta| meta.strikes.as_slice())
    }

    /// Returns `true` when this face exposes an OpenType `SVG ` color-glyph document table.
    pub const fn has_svg(&self) -> bool {
        self.svg.is_some()
    }

    /// Returns the byte range of the OpenType `SVG ` document covering `glyph_id` inside the
    /// `SVG ` table without performing document payload I/O.
    pub fn svg_document_range(&self, glyph_id: u16) -> Option<ExternalByteRange> {
        self.svg.as_ref()?.find(glyph_id).map(|entry| entry.range)
    }

    /// Reads the OpenType `SVG ` document (XML or gzip-compressed SVGZ) covering `glyph_id` on
    /// demand without loading the enclosing `SVG ` table into RAM.
    pub fn read_svg_document(
        &self,
        glyph_id: u16,
        control: &dyn Checkpoint,
    ) -> Result<Option<ExternalSvgDocument>, Error> {
        control.check(Stage::Load)?;
        let Some(entry) = self.svg.as_ref().and_then(|meta| meta.find(glyph_id)) else {
            return Ok(None);
        };
        if entry.range.is_empty() {
            return Ok(Some(ExternalSvgDocument {
                start_glyph_id: entry.start_glyph_id,
                end_glyph_id: entry.end_glyph_id,
                data: Vec::new(),
            }));
        }
        let len = entry.range.len as usize;
        check_limit(
            ResourceKind::SystemTableBytes,
            len,
            self.limits.max_glyph_bytes,
        )?;
        let Some(data) =
            self.backing
                .read_table_exact(b"SVG ", entry.range.offset, len, control)?
        else {
            return Ok(None);
        };
        Ok(Some(ExternalSvgDocument {
            start_glyph_id: entry.start_glyph_id,
            end_glyph_id: entry.end_glyph_id,
            data,
        }))
    }

    /// Reads one color-bitmap glyph from strike `strike_index` on demand without loading the
    /// enclosing `sbix` or `CBDT` table.
    ///
    /// Resolves `sbix` `b"dupe"` indirection up to 8 hops with cycle detection.
    pub fn read_bitmap_glyph(
        &self,
        strike_index: usize,
        gid: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<ExternalBitmapGlyph>, Error> {
        control.check(Stage::Load)?;
        let Some(meta) = self.bitmaps.as_ref() else {
            return Ok(None);
        };
        let Some(backing) = meta.backings.get(strike_index) else {
            return Ok(None);
        };
        match *backing {
            StrikeBacking::Sbix {
                strike_offset,
                sbix_len,
            } => self.read_sbix_glyph(strike_offset, sbix_len, gid, control),
            StrikeBacking::Cbdt {
                index_subtable_array_offset,
                num_index_subtables,
                start_glyph,
                end_glyph,
            } => {
                let Some(cblc) = meta.cblc_data.as_deref() else {
                    return Ok(None);
                };
                self.read_cbdt_glyph(
                    cblc,
                    meta.cbdt_len,
                    index_subtable_array_offset,
                    num_index_subtables,
                    start_glyph,
                    end_glyph,
                    gid,
                    control,
                )
            }
        }
    }

    fn read_sbix_glyph(
        &self,
        strike_offset: u32,
        sbix_len: u32,
        gid: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<ExternalBitmapGlyph>, Error> {
        let mut current = gid;
        let mut visited = [0u32; MAX_SBIX_DUPE_HOPS];
        let mut hops = 0usize;
        loop {
            control.check(Stage::Load)?;
            if current >= self.num_glyphs {
                return Ok(None);
            }
            let off_pos = strike_offset
                .checked_add(4)
                .and_then(|pos| pos.checked_add(current.checked_mul(4)?))
                .ok_or_else(|| invalid("sbix glyph offset overflow"))?;
            let Some(pair) = self
                .backing
                .read_table_exact(b"sbix", off_pos, 8, control)?
            else {
                return Ok(None);
            };
            let rel_start = u32::from_be_bytes([pair[0], pair[1], pair[2], pair[3]]);
            let rel_end = u32::from_be_bytes([pair[4], pair[5], pair[6], pair[7]]);
            if rel_end == rel_start {
                return Ok(None);
            }
            if rel_end < rel_start {
                return Err(invalid("inverted sbix glyph offsets"));
            }
            let record_len = rel_end - rel_start;
            if record_len < 8 {
                return Err(invalid("truncated sbix glyph record"));
            }
            let abs_start = strike_offset
                .checked_add(rel_start)
                .ok_or_else(|| invalid("sbix glyph data offset overflow"))?;
            let abs_end = abs_start
                .checked_add(record_len)
                .ok_or_else(|| invalid("sbix glyph data end overflow"))?;
            if abs_end > sbix_len {
                return Err(invalid("sbix glyph data outside table"));
            }
            check_limit(
                ResourceKind::SystemTableBytes,
                record_len as usize,
                self.limits.max_glyph_bytes,
            )?;
            let Some(record) =
                self.backing
                    .read_table_exact(b"sbix", abs_start, record_len as usize, control)?
            else {
                return Ok(None);
            };
            let origin_x = i16::from_be_bytes([record[0], record[1]]);
            let origin_y = i16::from_be_bytes([record[2], record[3]]);
            let graphic_type: [u8; 4] = [record[4], record[5], record[6], record[7]];
            let payload = &record[8..];
            if graphic_type == *b"dupe" {
                if payload.len() < 2 {
                    return Err(invalid("truncated sbix dupe record"));
                }
                let next_gid = u32::from(u16::from_be_bytes([payload[0], payload[1]]));
                if next_gid == current || visited[..hops].contains(&next_gid) {
                    return Err(invalid("cyclic sbix dupe glyph"));
                }
                if hops >= MAX_SBIX_DUPE_HOPS {
                    return Err(LimitExceeded {
                        resource: ResourceKind::CompositeDepth,
                        actual: hops + 1,
                        limit: MAX_SBIX_DUPE_HOPS,
                    }
                    .into());
                }
                visited[hops] = current;
                hops += 1;
                current = next_gid;
                continue;
            }
            let mut data = Vec::new();
            data.try_reserve_exact(payload.len())
                .map_err(|_| invalid("failed to allocate sbix bitmap buffer"))?;
            data.extend_from_slice(payload);
            return Ok(Some(ExternalBitmapGlyph {
                format: ExternalBitmapFormat::Sbix,
                origin_x,
                origin_y,
                graphic_type,
                cbdt_image_format: None,
                metrics: None,
                data,
            }));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn read_cbdt_glyph(
        &self,
        cblc: &[u8],
        cbdt_len: u32,
        array_offset: u32,
        num_subtables: u32,
        start_glyph: u16,
        end_glyph: u16,
        gid: u32,
        control: &dyn Checkpoint,
    ) -> Result<Option<ExternalBitmapGlyph>, Error> {
        let Ok(gid16) = u16::try_from(gid) else {
            return Ok(None);
        };
        if gid16 < start_glyph || gid16 > end_glyph {
            return Ok(None);
        }
        let array_start = array_offset as usize;
        let mut found = None;
        for idx in 0..num_subtables as usize {
            if idx.is_multiple_of(64) {
                control.check(Stage::Load)?;
            }
            let pos = array_start
                .checked_add(idx.checked_mul(8).ok_or_else(|| invalid("CBLC overflow"))?)
                .ok_or_else(|| invalid("CBLC overflow"))?;
            let entry = cblc
                .get(pos..pos + 8)
                .ok_or_else(|| invalid("truncated CBLC indexSubTableArray"))?;
            let first = u16::from_be_bytes([entry[0], entry[1]]);
            let last = u16::from_be_bytes([entry[2], entry[3]]);
            if gid16 >= first && gid16 <= last {
                let additional = u32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]]);
                found = Some((first, last, additional));
                break;
            }
        }
        let Some((first, last, additional)) = found else {
            return Ok(None);
        };
        let sub_pos = array_start
            .checked_add(additional as usize)
            .ok_or_else(|| invalid("CBLC subtable offset overflow"))?;
        let header = cblc
            .get(sub_pos..sub_pos + 8)
            .ok_or_else(|| invalid("truncated CBLC IndexSubHeader"))?;
        let index_format = u16::from_be_bytes([header[0], header[1]]);
        let image_format = u16::from_be_bytes([header[2], header[3]]);
        let image_data_offset = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let body = cblc
            .get(sub_pos + 8..)
            .ok_or_else(|| invalid("truncated CBLC IndexSubTable body"))?;

        let (cbdt_start, cbdt_size, shared_metrics) = match index_format {
            1 => {
                let rel = usize::from(gid16 - first);
                let off_pos = rel
                    .checked_mul(4)
                    .ok_or_else(|| invalid("CBLC format 1 overflow"))?;
                let pair = body
                    .get(off_pos..off_pos + 8)
                    .ok_or_else(|| invalid("truncated CBLC format 1 offsets"))?;
                let s = u32::from_be_bytes([pair[0], pair[1], pair[2], pair[3]]);
                let e = u32::from_be_bytes([pair[4], pair[5], pair[6], pair[7]]);
                if e < s {
                    return Err(invalid("inverted CBLC format 1 offsets"));
                }
                let start = image_data_offset
                    .checked_add(s)
                    .ok_or_else(|| invalid("CBLC format 1 offset overflow"))?;
                (start, e - s, None)
            }
            2 => {
                if body.len() < 12 {
                    return Err(invalid("truncated CBLC format 2 subtable"));
                }
                let image_size = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                let metrics = parse_big_metrics(&body[4..12]);
                let rel = u32::from(gid16 - first);
                let start = image_data_offset
                    .checked_add(
                        rel.checked_mul(image_size)
                            .ok_or_else(|| invalid("CBLC format 2 offset overflow"))?,
                    )
                    .ok_or_else(|| invalid("CBLC format 2 offset overflow"))?;
                (start, image_size, Some(metrics))
            }
            3 => {
                let rel = usize::from(gid16 - first);
                let off_pos = rel
                    .checked_mul(2)
                    .ok_or_else(|| invalid("CBLC format 3 overflow"))?;
                let pair = body
                    .get(off_pos..off_pos + 4)
                    .ok_or_else(|| invalid("truncated CBLC format 3 offsets"))?;
                let s = u32::from(u16::from_be_bytes([pair[0], pair[1]]));
                let e = u32::from(u16::from_be_bytes([pair[2], pair[3]]));
                if e < s {
                    return Err(invalid("inverted CBLC format 3 offsets"));
                }
                let start = image_data_offset
                    .checked_add(s)
                    .ok_or_else(|| invalid("CBLC format 3 offset overflow"))?;
                (start, e - s, None)
            }
            4 => {
                if body.len() < 4 {
                    return Err(invalid("truncated CBLC format 4 subtable"));
                }
                let count = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
                let pairs_len = count
                    .checked_add(1)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| invalid("CBLC format 4 overflow"))?;
                let pairs = body
                    .get(4..4 + pairs_len)
                    .ok_or_else(|| invalid("truncated CBLC format 4 glyph array"))?;
                let Some(idx) = binary_search_cblc_format4(pairs, count, gid16) else {
                    return Ok(None);
                };
                let s = u32::from(u16::from_be_bytes([pairs[idx * 4 + 2], pairs[idx * 4 + 3]]));
                let e = u32::from(u16::from_be_bytes([
                    pairs[(idx + 1) * 4 + 2],
                    pairs[(idx + 1) * 4 + 3],
                ]));
                if e < s {
                    return Err(invalid("inverted CBLC format 4 offsets"));
                }
                let start = image_data_offset
                    .checked_add(s)
                    .ok_or_else(|| invalid("CBLC format 4 offset overflow"))?;
                (start, e - s, None)
            }
            5 => {
                if body.len() < 16 {
                    return Err(invalid("truncated CBLC format 5 subtable"));
                }
                let image_size = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                let metrics = parse_big_metrics(&body[4..12]);
                let count = u32::from_be_bytes([body[12], body[13], body[14], body[15]]) as usize;
                let gids_len = count
                    .checked_mul(2)
                    .ok_or_else(|| invalid("CBLC format 5 overflow"))?;
                let gids = body
                    .get(16..16 + gids_len)
                    .ok_or_else(|| invalid("truncated CBLC format 5 glyph array"))?;
                let Some(idx) = binary_search_u16_be(gids, count, gid16) else {
                    return Ok(None);
                };
                let start = image_data_offset
                    .checked_add(
                        u32::try_from(idx)
                            .ok()
                            .and_then(|i| i.checked_mul(image_size))
                            .ok_or_else(|| invalid("CBLC format 5 offset overflow"))?,
                    )
                    .ok_or_else(|| invalid("CBLC format 5 offset overflow"))?;
                (start, image_size, Some(metrics))
            }
            _ => {
                let _ = last;
                return Err(invalid("unsupported CBLC indexSubTable format"));
            }
        };

        if cbdt_size == 0 {
            return Ok(None);
        }
        let end = cbdt_start
            .checked_add(cbdt_size)
            .ok_or_else(|| invalid("CBDT glyph range overflow"))?;
        if end > cbdt_len {
            return Err(invalid("CBDT glyph data outside table"));
        }
        check_limit(
            ResourceKind::SystemTableBytes,
            cbdt_size as usize,
            self.limits.max_glyph_bytes,
        )?;
        let Some(raw) =
            self.backing
                .read_table_exact(b"CBDT", cbdt_start, cbdt_size as usize, control)?
        else {
            return Ok(None);
        };
        decode_cbdt_glyph_payload(image_format, shared_metrics, &raw).map(Some)
    }
}

fn decode_cbdt_glyph_payload(
    image_format: u16,
    shared_metrics: Option<ExternalBitmapMetrics>,
    raw: &[u8],
) -> Result<ExternalBitmapGlyph, Error> {
    let copy_slice = |slice: &[u8]| -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        out.try_reserve_exact(slice.len())
            .map_err(|_| invalid("failed to allocate CBDT bitmap buffer"))?;
        out.extend_from_slice(slice);
        Ok(out)
    };
    let (metrics, graphic_type, payload) = match image_format {
        17 => {
            if raw.len() < 9 {
                return Err(invalid("truncated CBDT format 17 record"));
            }
            let metrics = parse_small_metrics(&raw[..5]);
            let data_len = u32::from_be_bytes([raw[5], raw[6], raw[7], raw[8]]) as usize;
            let png = raw
                .get(
                    9..9usize
                        .checked_add(data_len)
                        .ok_or_else(|| invalid("CBDT overflow"))?,
                )
                .ok_or_else(|| invalid("truncated CBDT format 17 PNG payload"))?;
            (Some(metrics), *b"png ", copy_slice(png)?)
        }
        18 => {
            if raw.len() < 12 {
                return Err(invalid("truncated CBDT format 18 record"));
            }
            let metrics = parse_big_metrics(&raw[..8]);
            let data_len = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
            let png = raw
                .get(
                    12..12usize
                        .checked_add(data_len)
                        .ok_or_else(|| invalid("CBDT overflow"))?,
                )
                .ok_or_else(|| invalid("truncated CBDT format 18 PNG payload"))?;
            (Some(metrics), *b"png ", copy_slice(png)?)
        }
        19 => {
            if raw.len() < 4 {
                return Err(invalid("truncated CBDT format 19 record"));
            }
            let data_len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
            let png = raw
                .get(
                    4..4usize
                        .checked_add(data_len)
                        .ok_or_else(|| invalid("CBDT overflow"))?,
                )
                .ok_or_else(|| invalid("truncated CBDT format 19 PNG payload"))?;
            (shared_metrics, *b"png ", copy_slice(png)?)
        }
        1 | 2 | 8 => {
            if raw.len() < 5 {
                return Err(invalid("truncated CBDT small-metrics record"));
            }
            (
                Some(parse_small_metrics(&raw[..5])),
                *b"cbdt",
                copy_slice(&raw[5..])?,
            )
        }
        6 | 7 | 9 => {
            if raw.len() < 8 {
                return Err(invalid("truncated CBDT big-metrics record"));
            }
            (
                Some(parse_big_metrics(&raw[..8])),
                *b"cbdt",
                copy_slice(&raw[8..])?,
            )
        }
        _ => (shared_metrics, *b"cbdt", copy_slice(raw)?),
    };
    let (origin_x, origin_y) =
        metrics.map_or((0, 0), |m| (i16::from(m.bearing_x), i16::from(m.bearing_y)));
    Ok(ExternalBitmapGlyph {
        format: ExternalBitmapFormat::Cbdt,
        origin_x,
        origin_y,
        graphic_type,
        cbdt_image_format: Some(image_format),
        metrics,
        data: payload,
    })
}

fn parse_small_metrics(slice: &[u8]) -> ExternalBitmapMetrics {
    ExternalBitmapMetrics {
        height: slice[0],
        width: slice[1],
        bearing_x: slice[2] as i8,
        bearing_y: slice[3] as i8,
        advance: slice[4],
    }
}

fn parse_big_metrics(slice: &[u8]) -> ExternalBitmapMetrics {
    ExternalBitmapMetrics {
        height: slice[0],
        width: slice[1],
        bearing_x: slice[2] as i8,
        bearing_y: slice[3] as i8,
        advance: slice[4],
    }
}

fn binary_search_cblc_format4(pairs: &[u8], count: usize, gid: u16) -> Option<usize> {
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let cur = u16::from_be_bytes([pairs[mid * 4], pairs[mid * 4 + 1]]);
        match cur.cmp(&gid) {
            std::cmp::Ordering::Equal => return Some(mid),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

fn binary_search_u16_be(bytes: &[u8], count: usize, gid: u16) -> Option<usize> {
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let cur = u16::from_be_bytes([bytes[mid * 2], bytes[mid * 2 + 1]]);
        match cur.cmp(&gid) {
            std::cmp::Ordering::Equal => return Some(mid),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

fn open_backing(located: &LocatedFace, control: &dyn Checkpoint) -> Result<ReaderBacking, Error> {
    control.check(Stage::Load)?;
    match located.backing.as_ref() {
        LocatedSource::Memory(data) => {
            let raw = RawFace::parse(data.as_bytes(), located.index)
                .map_err(|_| invalid("invalid SFNT directory"))?;
            let mut directory = BTreeMap::new();
            for record in raw.table_records() {
                let offset = record.offset();
                let len = record.length();
                if u64::from(offset)
                    .checked_add(u64::from(len))
                    .is_none_or(|end| end > data.as_bytes().len() as u64)
                {
                    return Err(invalid("SFNT table outside memory source"));
                }
                directory.insert(record.tag().to_be_bytes(), (offset, len));
            }
            Ok(ReaderBacking::Memory {
                data: data.clone(),
                directory,
            })
        }
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        LocatedSource::Disk {
            path,
            strict_symlinks,
            stamp,
            pool,
            #[cfg(feature = "system-scan")]
            scanned,
            ..
        } => {
            located.verify(control)?;
            let expected_stamp = *stamp
                .get()
                .ok_or_else(|| source_changed(path, "missing verified font file stamp"))?;
            let file = pool.acquire(
                path,
                expected_stamp,
                located.limits.max_open_files,
                control,
                Stage::Load,
            )?;
            let size = file.size();
            #[cfg(feature = "system-scan")]
            let probe = scanned.as_ref().and_then(|s| s.probe.as_deref());
            let raw_dir = crate::materialize::file_directory(
                |offset, dest| file.read_exact_at(offset, dest, control, Stage::Load),
                path,
                size,
                located.index,
                #[cfg(feature = "system-scan")]
                probe,
            )?;
            if !file.verify_open_stamp() {
                pool.evict_entry(path, expected_stamp);
                return Err(source_changed(
                    path,
                    "font file changed while opening reader",
                ));
            }
            let mut directory = BTreeMap::new();
            for (tag, (off, len)) in raw_dir {
                let len_u32 =
                    u32::try_from(len).map_err(|_| invalid("table length exceeds u32"))?;
                directory.insert(tag, (off, len_u32));
            }
            Ok(ReaderBacking::Disk {
                path: path.clone(),
                stamp: expected_stamp,
                strict_symlinks: *strict_symlinks,
                pool: Arc::clone(pool),
                max_open_files: located.limits.max_open_files,
                directory,
            })
        }
        #[cfg(all(feature = "platform-query", windows))]
        LocatedSource::DirectWrite(face) => {
            let (stream, size) = crate::platform::dwrite::DirectoryStream::open(face)?;
            let path = located
                .provenance()
                .path()
                .unwrap_or_else(|| std::path::Path::new("directwrite"));
            let raw_dir = crate::materialize::file_directory(
                |offset, dest| {
                    control.check(Stage::Load)?;
                    stream.read(offset, dest)
                },
                path,
                size,
                located.index,
                #[cfg(feature = "system-scan")]
                None,
            )?;
            let mut directory = BTreeMap::new();
            for (tag, (off, len)) in raw_dir {
                let len_u32 =
                    u32::try_from(len).map_err(|_| invalid("table length exceeds u32"))?;
                directory.insert(tag, (off, len_u32));
            }
            Ok(ReaderBacking::DirectWrite {
                face: face.clone(),
                directory,
            })
        }
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        LocatedSource::CoreText(face, pool) => {
            located.verify(control)?;
            // On readable disk paths (macOS and non-sandboxed iOS), prefer pooled positional
            // disk reads so 183 MiB `Apple Color Emoji.ttc` / 22 MiB CJK TTCs never copy full
            // tables via Core Text. Fall back cleanly to CoreText table access in sandboxed
            // iOS App Extensions (`PermissionDenied`) or pathless faces.
            if let Some(path) = face.path.as_deref() {
                let probe = crate::source::FileStamp::probe(path);
                let disk_stamp = match (located.native_stamp, probe) {
                    (Some(expected), crate::source::FileStampProbe::Present(actual)) => {
                        if actual != expected {
                            return Err(source_changed(path, "font file changed"));
                        }
                        Some(expected)
                    }
                    (Some(_), crate::source::FileStampProbe::PermissionDenied) => None,
                    (Some(_), _) => return Err(source_changed(path, "font file changed")),
                    (None, crate::source::FileStampProbe::Present(actual)) => Some(actual),
                    (None, _) => None,
                };
                if let Some(stamp) = disk_stamp {
                    match crate::materialize::try_coretext_disk_directory(
                        face,
                        path,
                        stamp,
                        pool,
                        located.limits.max_open_files,
                        control,
                    ) {
                        Ok(Some((file, raw_dir))) => {
                            if !file.verify_open_stamp() {
                                pool.evict_entry(path, stamp);
                                return Err(source_changed(
                                    path,
                                    "font file changed while opening reader",
                                ));
                            }
                            let mut directory = BTreeMap::new();
                            for (tag, (off, len)) in raw_dir {
                                if let Ok(len_u32) = u32::try_from(len) {
                                    directory.insert(tag, (off, len_u32));
                                }
                            }
                            return Ok(ReaderBacking::Disk {
                                path: path.to_path_buf(),
                                stamp,
                                strict_symlinks: false,
                                pool: Arc::clone(pool),
                                max_open_files: located.limits.max_open_files,
                                directory,
                            });
                        }
                        Ok(None) => {}
                        Err(err @ Error::Aborted(_)) => return Err(err),
                        Err(_) => {}
                    }
                }
            }
            Ok(ReaderBacking::CoreText {
                face: Arc::clone(face),
                native_stamp: located.native_stamp,
            })
        }
    }
}

fn resolve_table_len(
    backing: &ReaderBacking,
    tag: &[u8; 4],
    hint: u32,
    control: &dyn Checkpoint,
) -> Result<u32, Error> {
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    if hint == u32::MAX
        && let ReaderBacking::CoreText { face, .. } = backing
    {
        // Only reached on sandboxed/pathless CoreText handles where disk directory is unavailable.
        return Ok(face
            .table_len(tag, control)?
            .and_then(|len| u32::try_from(len).ok())
            .unwrap_or(0));
    }
    let _ = (backing, tag, control);
    Ok(hint)
}

// ---------------------------------------------------------------------------
// Streaming CFF1 / CFF2 parser
// ---------------------------------------------------------------------------

fn parse_cff_streaming(
    backing: &ReaderBacking,
    version: ExternalCffVersion,
    cff_len: u32,
    num_glyphs: u32,
    limits: &ExternalGlyphLimits,
    index_budget_used: &mut usize,
    control: &dyn Checkpoint,
) -> Result<CffMetadata, Error> {
    control.check(Stage::Load)?;
    let tag = version.table_tag();
    let is_cff2 = version == ExternalCffVersion::Cff2;
    let min_hdr = if is_cff2 { 5 } else { 4 };
    if cff_len < min_hdr {
        return Err(invalid("truncated CFF header"));
    }
    let hdr = backing
        .read_table_exact(&tag, 0, min_hdr as usize, control)?
        .ok_or_else(|| invalid("missing CFF table"))?;
    let major = hdr[0];
    let hdr_size = u32::from(hdr[2]);
    if (is_cff2 && major != 2)
        || (!is_cff2 && major != 1)
        || hdr_size < min_hdr
        || hdr_size > cff_len
    {
        return Err(invalid("invalid CFF header"));
    }

    let (top_dict_bytes, global_subrs_offset) = if is_cff2 {
        let top_dict_len = u32::from(u16::from_be_bytes([hdr[3], hdr[4]]));
        let top_end = hdr_size
            .checked_add(top_dict_len)
            .ok_or_else(|| invalid("CFF2 Top DICT overflow"))?;
        if top_end > cff_len {
            return Err(invalid("truncated CFF2 Top DICT"));
        }
        charge_index_budget(index_budget_used, top_dict_len as usize, limits)?;
        let dict = backing
            .read_table_exact(&tag, hdr_size, top_dict_len as usize, control)?
            .ok_or_else(|| invalid("missing CFF2 Top DICT"))?;
        (dict, top_end)
    } else {
        // CFF1 layout: Header -> Name INDEX -> Top DICT INDEX -> String INDEX -> Global Subr INDEX.
        let after_name = skip_cff_index(backing, &tag, cff_len, hdr_size, false, control)?;
        let top_dict_index = read_cff_index(
            backing,
            &tag,
            cff_len,
            after_name,
            false,
            limits,
            index_budget_used,
            control,
        )?;
        let first_range = top_dict_index
            .item_range(0)
            .ok_or_else(|| invalid("empty CFF Top DICT INDEX"))?;
        charge_index_budget(index_budget_used, first_range.len as usize, limits)?;
        let dict = backing
            .read_table_exact(&tag, first_range.offset, first_range.len as usize, control)?
            .ok_or_else(|| invalid("missing CFF Top DICT payload"))?;
        let after_top = top_dict_index
            .table_range
            .end()
            .ok_or_else(|| invalid("CFF Top DICT INDEX overflow"))?;
        let after_strings = skip_cff_index(backing, &tag, cff_len, after_top, false, control)?;
        (dict, after_strings)
    };

    let top_fields = parse_cff_dict(&top_dict_bytes);
    let charstrings_off = top_fields
        .charstrings
        .ok_or_else(|| invalid("CFF Top DICT missing CharStrings offset"))?;
    let charstrings = read_cff_index(
        backing,
        &tag,
        cff_len,
        charstrings_off,
        is_cff2,
        limits,
        index_budget_used,
        control,
    )?;

    let global_subrs = if global_subrs_offset < cff_len {
        let subrs = read_cff_index(
            backing,
            &tag,
            cff_len,
            global_subrs_offset,
            is_cff2,
            limits,
            index_budget_used,
            control,
        )?;
        (subrs.count() > 0).then_some(subrs)
    } else {
        None
    };

    let mut local_subrs: Vec<Option<CffIndex>> = Vec::new();
    let mut fd_select: Option<FdSelect> = None;

    if let Some(fd_array_off) = top_fields.fd_array {
        let fd_array = read_cff_index(
            backing,
            &tag,
            cff_len,
            fd_array_off,
            is_cff2,
            limits,
            index_budget_used,
            control,
        )?;
        if fd_array.count() > MAX_CFF_FD_COUNT {
            return Err(invalid("CFF FDArray exceeds supported count"));
        }
        local_subrs.reserve(fd_array.count());
        for fd_idx in 0..fd_array.count() {
            control.check(Stage::Load)?;
            let Some(fd_range) = fd_array.item_range(fd_idx as u32) else {
                local_subrs.push(None);
                continue;
            };
            charge_index_budget(index_budget_used, fd_range.len as usize, limits)?;
            let fd_bytes = backing
                .read_table_exact(&tag, fd_range.offset, fd_range.len as usize, control)?
                .ok_or_else(|| invalid("missing CFF Font DICT"))?;
            let fd_fields = parse_cff_dict(&fd_bytes);
            let subrs = match fd_fields.private {
                Some((priv_size, priv_off)) => read_private_local_subrs(
                    backing,
                    &tag,
                    cff_len,
                    priv_off,
                    priv_size,
                    is_cff2,
                    limits,
                    index_budget_used,
                    control,
                )?,
                None => None,
            };
            local_subrs.push(subrs);
        }
        if let Some(fd_select_off) = top_fields.fd_select {
            fd_select = Some(read_fd_select(
                backing,
                &tag,
                cff_len,
                fd_select_off,
                num_glyphs.max(charstrings.count() as u32),
                limits,
                index_budget_used,
                control,
            )?);
        }
    } else if let Some((priv_size, priv_off)) = top_fields.private {
        let subrs = read_private_local_subrs(
            backing,
            &tag,
            cff_len,
            priv_off,
            priv_size,
            is_cff2,
            limits,
            index_budget_used,
            control,
        )?;
        local_subrs.push(subrs);
    }

    Ok(CffMetadata {
        version,
        charstrings,
        global_subrs,
        fd_select,
        local_subrs,
    })
}

#[allow(clippy::too_many_arguments)]
fn read_private_local_subrs(
    backing: &ReaderBacking,
    tag: &[u8; 4],
    cff_len: u32,
    priv_off: u32,
    priv_size: u32,
    is_cff2: bool,
    limits: &ExternalGlyphLimits,
    index_budget_used: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Option<CffIndex>, Error> {
    if priv_size == 0 {
        return Ok(None);
    }
    let priv_end = priv_off
        .checked_add(priv_size)
        .ok_or_else(|| invalid("CFF Private DICT overflow"))?;
    if priv_end > cff_len {
        return Err(invalid("CFF Private DICT outside table"));
    }
    charge_index_budget(index_budget_used, priv_size as usize, limits)?;
    let priv_bytes = backing
        .read_table_exact(tag, priv_off, priv_size as usize, control)?
        .ok_or_else(|| invalid("missing CFF Private DICT"))?;
    let fields = parse_cff_dict(&priv_bytes);
    let Some(rel_subrs) = fields.subrs else {
        return Ok(None);
    };
    let subrs_off = priv_off
        .checked_add(rel_subrs)
        .ok_or_else(|| invalid("CFF Local Subrs offset overflow"))?;
    if subrs_off >= cff_len {
        return Err(invalid("CFF Local Subrs outside table"));
    }
    let idx = read_cff_index(
        backing,
        tag,
        cff_len,
        subrs_off,
        is_cff2,
        limits,
        index_budget_used,
        control,
    )?;
    Ok((idx.count() > 0).then_some(idx))
}

fn skip_cff_index(
    backing: &ReaderBacking,
    tag: &[u8; 4],
    cff_len: u32,
    index_offset: u32,
    is_cff2: bool,
    control: &dyn Checkpoint,
) -> Result<u32, Error> {
    control.check(Stage::Load)?;
    let count_size: u32 = if is_cff2 { 4 } else { 2 };
    let count_end = index_offset
        .checked_add(count_size)
        .ok_or_else(|| invalid("CFF INDEX header overflow"))?;
    if count_end > cff_len {
        return Err(invalid("truncated CFF INDEX count"));
    }
    let count_bytes = backing
        .read_table_exact(tag, index_offset, count_size as usize, control)?
        .ok_or_else(|| invalid("missing CFF INDEX count"))?;
    let count = if is_cff2 {
        u32::from_be_bytes([
            count_bytes[0],
            count_bytes[1],
            count_bytes[2],
            count_bytes[3],
        ])
    } else {
        u32::from(u16::from_be_bytes([count_bytes[0], count_bytes[1]]))
    };
    if count == 0 {
        return Ok(count_end);
    }
    let off_size_bytes = backing
        .read_table_exact(tag, count_end, 1, control)?
        .ok_or_else(|| invalid("missing CFF INDEX offSize"))?;
    let off_size = u32::from(off_size_bytes[0]);
    if !(1..=4).contains(&off_size) {
        return Err(invalid("invalid CFF INDEX offSize"));
    }
    let offsets_start = count_end
        .checked_add(1)
        .ok_or_else(|| invalid("CFF INDEX overflow"))?;
    let offsets_len = count
        .checked_add(1)
        .and_then(|n| n.checked_mul(off_size))
        .ok_or_else(|| invalid("CFF INDEX offsets overflow"))?;
    let last_off_pos = offsets_start
        .checked_add(
            count
                .checked_mul(off_size)
                .ok_or_else(|| invalid("CFF INDEX last offset overflow"))?,
        )
        .ok_or_else(|| invalid("CFF INDEX last offset overflow"))?;
    let data_base = offsets_start
        .checked_add(offsets_len)
        .and_then(|pos| pos.checked_sub(1))
        .ok_or_else(|| invalid("CFF INDEX data base overflow"))?;
    if data_base.checked_add(1).is_none_or(|end| end > cff_len) {
        return Err(invalid("truncated CFF INDEX offsets"));
    }
    let last_bytes = backing
        .read_table_exact(tag, last_off_pos, off_size as usize, control)?
        .ok_or_else(|| invalid("missing CFF INDEX last offset"))?;
    let last_offset = read_be_offset(&last_bytes);
    if last_offset == 0 {
        return Err(invalid("invalid zero CFF INDEX offset"));
    }
    let end = data_base
        .checked_add(last_offset)
        .ok_or_else(|| invalid("CFF INDEX end overflow"))?;
    if end > cff_len {
        return Err(invalid("CFF INDEX exceeds table length"));
    }
    Ok(end)
}

#[allow(clippy::too_many_arguments)]
fn read_cff_index(
    backing: &ReaderBacking,
    tag: &[u8; 4],
    cff_len: u32,
    index_offset: u32,
    is_cff2: bool,
    limits: &ExternalGlyphLimits,
    index_budget_used: &mut usize,
    control: &dyn Checkpoint,
) -> Result<CffIndex, Error> {
    control.check(Stage::Load)?;
    let count_size: u32 = if is_cff2 { 4 } else { 2 };
    let count_end = index_offset
        .checked_add(count_size)
        .ok_or_else(|| invalid("CFF INDEX header overflow"))?;
    if count_end > cff_len {
        return Err(invalid("truncated CFF INDEX count"));
    }
    let count_bytes = backing
        .read_table_exact(tag, index_offset, count_size as usize, control)?
        .ok_or_else(|| invalid("missing CFF INDEX count"))?;
    let count = if is_cff2 {
        u32::from_be_bytes([
            count_bytes[0],
            count_bytes[1],
            count_bytes[2],
            count_bytes[3],
        ])
    } else {
        u32::from(u16::from_be_bytes([count_bytes[0], count_bytes[1]]))
    };
    if count == 0 {
        return Ok(CffIndex {
            table_range: ExternalByteRange {
                offset: index_offset,
                len: count_size,
            },
            data_base: count_end,
            offsets: Vec::new(),
        });
    }
    let off_size_bytes = backing
        .read_table_exact(tag, count_end, 1, control)?
        .ok_or_else(|| invalid("missing CFF INDEX offSize"))?;
    let off_size = u32::from(off_size_bytes[0]);
    if !(1..=4).contains(&off_size) {
        return Err(invalid("invalid CFF INDEX offSize"));
    }
    let offsets_start = count_end
        .checked_add(1)
        .ok_or_else(|| invalid("CFF INDEX overflow"))?;
    let entries = count
        .checked_add(1)
        .ok_or_else(|| invalid("CFF INDEX entry overflow"))?;
    let offsets_len = entries
        .checked_mul(off_size)
        .ok_or_else(|| invalid("CFF INDEX offsets overflow"))?;
    let offsets_end = offsets_start
        .checked_add(offsets_len)
        .ok_or_else(|| invalid("CFF INDEX offsets end overflow"))?;
    if offsets_end > cff_len {
        return Err(invalid("truncated CFF INDEX offset array"));
    }
    // Charge expanded in-memory Vec<u32> size against max_index_table_bytes.
    let expanded_bytes = (entries as usize)
        .checked_mul(size_of::<u32>())
        .ok_or_else(|| invalid("CFF INDEX memory overflow"))?;
    charge_index_budget(index_budget_used, expanded_bytes, limits)?;
    let raw_offsets = backing
        .read_table_exact(tag, offsets_start, offsets_len as usize, control)?
        .ok_or_else(|| invalid("missing CFF INDEX offset array"))?;
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(entries as usize)
        .map_err(|_| invalid("failed to allocate CFF INDEX offsets"))?;
    let mut prev = 0u32;
    for (idx, chunk) in raw_offsets.chunks_exact(off_size as usize).enumerate() {
        let val = read_be_offset(chunk);
        if idx == 0 && val != 1 {
            return Err(invalid("CFF INDEX first offset must be 1"));
        }
        if val < prev {
            return Err(invalid("non-monotonic CFF INDEX offsets"));
        }
        prev = val;
        offsets.push(val);
    }
    let data_base = offsets_end
        .checked_sub(1)
        .ok_or_else(|| invalid("CFF INDEX data base underflow"))?;
    let end = data_base
        .checked_add(prev)
        .ok_or_else(|| invalid("CFF INDEX payload end overflow"))?;
    if end > cff_len {
        return Err(invalid("CFF INDEX payload exceeds table length"));
    }
    Ok(CffIndex {
        table_range: ExternalByteRange {
            offset: index_offset,
            len: end - index_offset,
        },
        data_base,
        offsets,
    })
}

fn read_be_offset(bytes: &[u8]) -> u32 {
    let mut acc = 0u32;
    for &b in bytes {
        acc = (acc << 8) | u32::from(b);
    }
    acc
}

#[allow(clippy::too_many_arguments)]
fn read_fd_select(
    backing: &ReaderBacking,
    tag: &[u8; 4],
    cff_len: u32,
    offset: u32,
    num_glyphs: u32,
    limits: &ExternalGlyphLimits,
    index_budget_used: &mut usize,
    control: &dyn Checkpoint,
) -> Result<FdSelect, Error> {
    control.check(Stage::Load)?;
    if offset >= cff_len {
        return Err(invalid("CFF FDSelect offset outside table"));
    }
    let fmt = backing
        .read_table_exact(tag, offset, 1, control)?
        .ok_or_else(|| invalid("missing CFF FDSelect format"))?[0];
    match fmt {
        0 => {
            let count = num_glyphs as usize;
            charge_index_budget(index_budget_used, count, limits)?;
            let data_offset = offset
                .checked_add(1)
                .ok_or_else(|| invalid("CFF FDSelect format 0 offset overflow"))?;
            let bytes = backing
                .read_table_exact(tag, data_offset, count, control)?
                .ok_or_else(|| invalid("truncated CFF FDSelect format 0"))?;
            Ok(FdSelect::Format0(bytes))
        }
        3 => {
            let count_offset = offset
                .checked_add(1)
                .ok_or_else(|| invalid("CFF FDSelect format 3 offset overflow"))?;
            let n_bytes = backing
                .read_table_exact(tag, count_offset, 2, control)?
                .ok_or_else(|| invalid("truncated CFF FDSelect format 3"))?;
            let n_ranges = u16::from_be_bytes([n_bytes[0], n_bytes[1]]) as usize;
            let raw_len = n_ranges
                .checked_mul(3)
                .and_then(|n| n.checked_add(2))
                .ok_or_else(|| invalid("CFF FDSelect format 3 overflow"))?;
            charge_index_budget(
                index_budget_used,
                n_ranges.saturating_mul(size_of::<(u32, u16)>()),
                limits,
            )?;
            let ranges_offset = offset
                .checked_add(3)
                .ok_or_else(|| invalid("CFF FDSelect format 3 ranges offset overflow"))?;
            let raw = backing
                .read_table_exact(tag, ranges_offset, raw_len, control)?
                .ok_or_else(|| invalid("truncated CFF FDSelect format 3 ranges"))?;
            let mut ranges = Vec::new();
            ranges
                .try_reserve_exact(n_ranges)
                .map_err(|_| invalid("failed to allocate FDSelect ranges"))?;
            for chunk in raw[..n_ranges * 3].as_chunks::<3>().0 {
                let first = u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
                let fd = u16::from(chunk[2]);
                ranges.push((first, fd));
            }
            let sentinel = u32::from(u16::from_be_bytes([
                raw[n_ranges * 3],
                raw[n_ranges * 3 + 1],
            ]));
            Ok(FdSelect::Ranges { ranges, sentinel })
        }
        4 => {
            let count_offset = offset
                .checked_add(1)
                .ok_or_else(|| invalid("CFF2 FDSelect format 4 offset overflow"))?;
            let n_bytes = backing
                .read_table_exact(tag, count_offset, 4, control)?
                .ok_or_else(|| invalid("truncated CFF2 FDSelect format 4"))?;
            let n_ranges =
                u32::from_be_bytes([n_bytes[0], n_bytes[1], n_bytes[2], n_bytes[3]]) as usize;
            let raw_len = n_ranges
                .checked_mul(6)
                .and_then(|n| n.checked_add(4))
                .ok_or_else(|| invalid("CFF2 FDSelect format 4 overflow"))?;
            charge_index_budget(
                index_budget_used,
                n_ranges.saturating_mul(size_of::<(u32, u16)>()),
                limits,
            )?;
            let ranges_offset = offset
                .checked_add(5)
                .ok_or_else(|| invalid("CFF2 FDSelect format 4 ranges offset overflow"))?;
            let raw = backing
                .read_table_exact(tag, ranges_offset, raw_len, control)?
                .ok_or_else(|| invalid("truncated CFF2 FDSelect format 4 ranges"))?;
            let mut ranges = Vec::new();
            ranges
                .try_reserve_exact(n_ranges)
                .map_err(|_| invalid("failed to allocate FDSelect ranges"))?;
            for chunk in raw[..n_ranges * 6].as_chunks::<6>().0 {
                let first = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let fd = u16::from_be_bytes([chunk[4], chunk[5]]);
                ranges.push((first, fd));
            }
            let tail = &raw[n_ranges * 6..];
            let sentinel = u32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]);
            Ok(FdSelect::Ranges { ranges, sentinel })
        }
        _ => Err(invalid("unsupported CFF FDSelect format")),
    }
}

#[derive(Default)]
struct CffDictFields {
    charstrings: Option<u32>,
    private: Option<(u32, u32)>,
    subrs: Option<u32>,
    fd_array: Option<u32>,
    fd_select: Option<u32>,
}

fn parse_cff_dict(bytes: &[u8]) -> CffDictFields {
    let mut fields = CffDictFields::default();
    let mut ints: Vec<i32> = Vec::with_capacity(8);
    let mut i = 0usize;
    while i < bytes.len() {
        let b0 = bytes[i];
        i += 1;
        match b0 {
            0..=21 => {
                if b0 == 12 {
                    let Some(&b1) = bytes.get(i) else {
                        break;
                    };
                    i += 1;
                    match b1 {
                        36 => {
                            if let Some(&val) = ints.last()
                                && let Ok(off) = u32::try_from(val)
                            {
                                fields.fd_array = Some(off);
                            }
                        }
                        37 => {
                            if let Some(&val) = ints.last()
                                && let Ok(off) = u32::try_from(val)
                            {
                                fields.fd_select = Some(off);
                            }
                        }
                        _ => {}
                    }
                } else {
                    match b0 {
                        17 => {
                            if let Some(&val) = ints.last()
                                && let Ok(off) = u32::try_from(val)
                            {
                                fields.charstrings = Some(off);
                            }
                        }
                        18 => {
                            if ints.len() >= 2
                                && let (Ok(size), Ok(off)) = (
                                    u32::try_from(ints[ints.len() - 2]),
                                    u32::try_from(ints[ints.len() - 1]),
                                )
                            {
                                fields.private = Some((size, off));
                            }
                        }
                        19 => {
                            if let Some(&val) = ints.last()
                                && let Ok(off) = u32::try_from(val)
                            {
                                fields.subrs = Some(off);
                            }
                        }
                        _ => {}
                    }
                }
                ints.clear();
            }
            22 | 24 | 25 => {
                // CFF2 operators: vsindex (22), vstore (24), maxstack (25).
                ints.clear();
            }
            23 => {
                // CFF2 blend is non-terminating; the following DICT operator consumes the
                // blended operands and clears `ints`.
            }
            28 => {
                let Some(slice) = bytes.get(i..i + 2) else {
                    break;
                };
                i += 2;
                ints.push(i32::from(i16::from_be_bytes([slice[0], slice[1]])));
            }
            29 => {
                let Some(slice) = bytes.get(i..i + 4) else {
                    break;
                };
                i += 4;
                ints.push(i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]));
            }
            30 => {
                // Skip BCD real number nibbles until terminator 0xF.
                while let Some(&byte) = bytes.get(i) {
                    i += 1;
                    if (byte >> 4) == 0x0f || (byte & 0x0f) == 0x0f {
                        break;
                    }
                }
            }
            32..=246 => {
                ints.push(i32::from(b0) - 139);
            }
            247..=250 => {
                let Some(&b1) = bytes.get(i) else {
                    break;
                };
                i += 1;
                ints.push((i32::from(b0) - 247) * 256 + i32::from(b1) + 108);
            }
            251..=254 => {
                let Some(&b1) = bytes.get(i) else {
                    break;
                };
                i += 1;
                ints.push(-(i32::from(b0) - 251) * 256 - i32::from(b1) - 108);
            }
            _ => break,
        }
    }
    fields
}

// ---------------------------------------------------------------------------
// Streaming sbix + CBLC/CBDT metadata parser
// ---------------------------------------------------------------------------

fn parse_bitmap_metadata(
    backing: &ReaderBacking,
    num_glyphs: u32,
    limits: &ExternalGlyphLimits,
    index_budget_used: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Option<BitmapMetadata>, Error> {
    let mut strikes = Vec::new();
    let mut backings = Vec::new();
    let mut cblc_data = None;
    let mut cbdt_len = 0u32;

    if let Some(raw_sbix_len) = backing.table_len(b"sbix") {
        let sbix_len = resolve_table_len(backing, b"sbix", raw_sbix_len, control)?;
        if sbix_len >= 8
            && let Some(hdr) = backing.read_table_exact(b"sbix", 0, 8, control)?
        {
            let version = u16::from_be_bytes([hdr[0], hdr[1]]);
            let num_strikes = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            if version == 1 && num_strikes > 0 && num_strikes <= MAX_BITMAP_STRIKES {
                let offsets_len = num_strikes
                    .checked_mul(4)
                    .ok_or_else(|| invalid("sbix strike offsets overflow"))?;
                if 8u32
                    .checked_add(offsets_len as u32)
                    .is_some_and(|end| end <= sbix_len)
                {
                    charge_index_budget(index_budget_used, offsets_len, limits)?;
                    if let Some(off_bytes) =
                        backing.read_table_exact(b"sbix", 8, offsets_len, control)?
                    {
                        let glyph_table_bytes = num_glyphs
                            .checked_add(1)
                            .and_then(|n| n.checked_mul(4))
                            .ok_or_else(|| invalid("sbix glyph table overflow"))?;
                        for chunk in off_bytes.as_chunks::<4>().0 {
                            control.check(Stage::Load)?;
                            let strike_offset =
                                u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                            let Some(min_end) = strike_offset
                                .checked_add(4)
                                .and_then(|pos| pos.checked_add(glyph_table_bytes))
                            else {
                                continue;
                            };
                            if min_end > sbix_len {
                                continue;
                            }
                            if let Some(sh) =
                                backing.read_table_exact(b"sbix", strike_offset, 4, control)?
                            {
                                let ppem = u16::from_be_bytes([sh[0], sh[1]]);
                                let ppi = u16::from_be_bytes([sh[2], sh[3]]);
                                strikes.push(ExternalBitmapStrike {
                                    format: ExternalBitmapFormat::Sbix,
                                    ppem_x: ppem,
                                    ppem_y: ppem,
                                    ppi: Some(ppi),
                                    bit_depth: None,
                                });
                                backings.push(StrikeBacking::Sbix {
                                    strike_offset,
                                    sbix_len,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    if let (Some(_), Some(raw_cbdt_len)) = (backing.table_len(b"CBLC"), backing.table_len(b"CBDT"))
    {
        let remaining = limits
            .max_index_table_bytes
            .saturating_sub(*index_budget_used);
        if let Some(cblc) = backing.read_full_table_bounded(b"CBLC", remaining, control)?
            && cblc.len() >= 8
        {
            let major = u16::from_be_bytes([cblc[0], cblc[1]]);
            let num_sizes = u32::from_be_bytes([cblc[4], cblc[5], cblc[6], cblc[7]]) as usize;
            if matches!(major, 2 | 3) && num_sizes > 0 && num_sizes <= MAX_BITMAP_STRIKES {
                let table_needed = 8usize
                    .checked_add(num_sizes.saturating_mul(48))
                    .ok_or_else(|| invalid("CBLC BitmapSize overflow"))?;
                if table_needed <= cblc.len() {
                    *index_budget_used = index_budget_used.saturating_add(cblc.len());
                    cbdt_len = resolve_table_len(backing, b"CBDT", raw_cbdt_len, control)?;
                    let mut added_cbdt = false;
                    for idx in 0..num_sizes {
                        control.check(Stage::Load)?;
                        let rec = &cblc[8 + idx * 48..8 + (idx + 1) * 48];
                        let index_subtable_array_offset =
                            u32::from_be_bytes([rec[0], rec[1], rec[2], rec[3]]);
                        let num_index_subtables =
                            u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]);
                        let Ok(subtable_count) = usize::try_from(num_index_subtables) else {
                            continue;
                        };
                        if subtable_count > MAX_CBLC_INDEX_SUBTABLES {
                            continue;
                        }
                        let Some(array_end) = usize::try_from(index_subtable_array_offset)
                            .ok()
                            .and_then(|off| off.checked_add(subtable_count.checked_mul(8)?))
                        else {
                            continue;
                        };
                        if array_end > cblc.len() {
                            continue;
                        }
                        let start_glyph = u16::from_be_bytes([rec[40], rec[41]]);
                        let end_glyph = u16::from_be_bytes([rec[42], rec[43]]);
                        let ppem_x = rec[44];
                        let ppem_y = rec[45];
                        let bit_depth = rec[46];
                        strikes.push(ExternalBitmapStrike {
                            format: ExternalBitmapFormat::Cbdt,
                            ppem_x: u16::from(ppem_x),
                            ppem_y: u16::from(ppem_y),
                            ppi: None,
                            bit_depth: Some(bit_depth),
                        });
                        backings.push(StrikeBacking::Cbdt {
                            index_subtable_array_offset,
                            num_index_subtables,
                            start_glyph,
                            end_glyph,
                        });
                        added_cbdt = true;
                    }
                    if added_cbdt {
                        cblc_data = Some(cblc);
                    }
                }
            }
        }
    }

    if strikes.is_empty() {
        Ok(None)
    } else {
        Ok(Some(BitmapMetadata {
            strikes,
            backings,
            cblc_data,
            cbdt_len,
        }))
    }
}

// ---------------------------------------------------------------------------
// Streaming OpenType `SVG ` document list parser
// ---------------------------------------------------------------------------

fn parse_svg_metadata(
    backing: &ReaderBacking,
    limits: &ExternalGlyphLimits,
    index_budget_used: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Option<SvgMetadata>, Error> {
    let Some(raw_svg_len) = backing.table_len(b"SVG ") else {
        return Ok(None);
    };
    let svg_len = resolve_table_len(backing, b"SVG ", raw_svg_len, control)?;
    if svg_len < 10 {
        return Ok(None);
    }
    let Some(header) = backing.read_table_exact(b"SVG ", 0, 10, control)? else {
        return Ok(None);
    };
    let version = u16::from_be_bytes([header[0], header[1]]);
    let list_offset = u32::from_be_bytes([header[2], header[3], header[4], header[5]]);
    if version != 0 || list_offset < 10 || list_offset.saturating_add(2) > svg_len {
        return Ok(None);
    }
    let Some(count_bytes) = backing.read_table_exact(b"SVG ", list_offset, 2, control)? else {
        return Ok(None);
    };
    let num_entries = usize::from(u16::from_be_bytes([count_bytes[0], count_bytes[1]]));
    if num_entries == 0 {
        return Ok(None);
    }
    let records_len = num_entries
        .checked_mul(12)
        .ok_or_else(|| invalid("SVGDocumentList size overflow"))?;
    let records_offset = list_offset
        .checked_add(2)
        .ok_or_else(|| invalid("SVGDocumentList offset overflow"))?;
    let records_end = records_offset
        .checked_add(
            u32::try_from(records_len).map_err(|_| invalid("SVGDocumentList size overflow"))?,
        )
        .ok_or_else(|| invalid("SVGDocumentList end overflow"))?;
    if records_end > svg_len {
        return Err(invalid("truncated SVGDocumentList"));
    }
    charge_index_budget(index_budget_used, records_len, limits)?;
    let Some(raw_records) =
        backing.read_table_exact(b"SVG ", records_offset, records_len, control)?
    else {
        return Ok(None);
    };

    let mut entries = Vec::new();
    entries
        .try_reserve_exact(num_entries)
        .map_err(|_| invalid("failed to allocate SVG document index"))?;
    let mut sorted = true;
    let mut prev_end: Option<u16> = None;
    for (idx, chunk) in raw_records.as_chunks::<12>().0.iter().enumerate() {
        if idx.is_multiple_of(256) {
            control.check(Stage::Load)?;
        }
        let start_glyph_id = u16::from_be_bytes([chunk[0], chunk[1]]);
        let end_glyph_id = u16::from_be_bytes([chunk[2], chunk[3]]);
        let doc_rel_offset = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let doc_len = u32::from_be_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
        if end_glyph_id < start_glyph_id || doc_rel_offset == 0 {
            continue;
        }
        let Some(doc_offset) = list_offset.checked_add(doc_rel_offset) else {
            continue;
        };
        if doc_offset
            .checked_add(doc_len)
            .is_none_or(|end| end > svg_len)
        {
            continue;
        }
        if prev_end.is_some_and(|prev| start_glyph_id <= prev) {
            sorted = false;
        }
        prev_end = Some(end_glyph_id);
        entries.push(SvgDocumentEntry {
            start_glyph_id,
            end_glyph_id,
            range: ExternalByteRange {
                offset: doc_offset,
                len: doc_len,
            },
        });
    }
    if entries.is_empty() {
        Ok(None)
    } else {
        Ok(Some(SvgMetadata { entries, sorted }))
    }
}

fn charge_index_budget(
    used: &mut usize,
    added: usize,
    limits: &ExternalGlyphLimits,
) -> Result<(), Error> {
    let next = used.saturating_add(added);
    check_limit(
        ResourceKind::SystemTableBytes,
        next,
        limits.max_index_table_bytes,
    )?;
    *used = next;
    Ok(())
}

fn checked_range_end(offset: u32, len: usize, table_len: u32) -> Result<u32, Error> {
    let len_u32 = u32::try_from(len).map_err(|_| invalid("table range overflow"))?;
    let end = offset
        .checked_add(len_u32)
        .ok_or_else(|| invalid("table range overflow"))?;
    if end > table_len {
        return Err(invalid("table range exceeds table length"));
    }
    Ok(end)
}

#[cfg(any(
    all(feature = "fs", not(target_family = "wasm")),
    all(feature = "platform-query", windows)
))]
fn alloc_zeroed(len: usize) -> Result<Vec<u8>, Error> {
    if len > isize::MAX as usize {
        return Err(invalid("buffer exceeds addressable memory"));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| invalid("failed to allocate glyph buffer"))?;
    bytes.resize(len, 0);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::NoopCheckpoint as Control;
    use crate::test_font::{put_u16, sfnt, tables};
    use crate::{Catalog, FontQuery, FontRegistry, FontSource};

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn external_glyph_reader_is_send_sync() {
        assert_send_sync::<ExternalGlyphReader>();
    }

    fn push_cff_int(buf: &mut Vec<u8>, value: i32) {
        if (-107..=107).contains(&value) {
            buf.push((value + 139) as u8);
        } else if (-32768..=32767).contains(&value) {
            buf.push(28);
            buf.extend_from_slice(&(value as i16).to_be_bytes());
        } else {
            buf.push(29);
            buf.extend_from_slice(&value.to_be_bytes());
        }
    }

    fn build_cff_index(items: &[&[u8]], is_cff2: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if is_cff2 {
            out.extend_from_slice(&(items.len() as u32).to_be_bytes());
        } else {
            out.extend_from_slice(&(items.len() as u16).to_be_bytes());
        }
        if items.is_empty() {
            return out;
        }
        let total_data: usize = items.iter().map(|it| it.len()).sum();
        let off_size: u8 = if total_data < 0xff {
            1
        } else if total_data < 0xffff {
            2
        } else {
            4
        };
        out.push(off_size);
        let mut acc = 1u32;
        let write_off = |out: &mut Vec<u8>, val: u32| match off_size {
            1 => out.push(val as u8),
            2 => out.extend_from_slice(&(val as u16).to_be_bytes()),
            4 => out.extend_from_slice(&val.to_be_bytes()),
            _ => unreachable!(),
        };
        write_off(&mut out, acc);
        for item in items {
            acc += item.len() as u32;
            write_off(&mut out, acc);
        }
        for item in items {
            out.extend_from_slice(item);
        }
        out
    }

    fn build_synthetic_cff1(charstrings: &[&[u8]], gsubrs: &[&[u8]], lsubrs: &[&[u8]]) -> Vec<u8> {
        let name_idx = build_cff_index(&[b"SynthCFF1"], false);
        let string_idx = build_cff_index(&[], false);
        let gsubr_idx = build_cff_index(gsubrs, false);
        let cs_idx = build_cff_index(charstrings, false);
        let lsubr_idx = build_cff_index(lsubrs, false);

        // Two-pass layout so fixed 5-byte offsets in Top/Private DICTs never shift length.
        let make_dict = |cs_off: i32, priv_size: i32, priv_off: i32| {
            let mut d = Vec::new();
            d.push(29);
            d.extend_from_slice(&cs_off.to_be_bytes());
            d.push(17); // CharStrings
            d.push(29);
            d.extend_from_slice(&priv_size.to_be_bytes());
            d.push(29);
            d.extend_from_slice(&priv_off.to_be_bytes());
            d.push(18); // Private
            d
        };
        let mut priv_dict = Vec::new();
        priv_dict.push(29);
        priv_dict.extend_from_slice(&(6i32).to_be_bytes()); // Subrs immediately after 6-byte Private DICT
        priv_dict.push(19);
        assert_eq!(priv_dict.len(), 6);

        let dummy_top = build_cff_index(&[&make_dict(0, 0, 0)], false);
        let cs_off = 4 + name_idx.len() + dummy_top.len() + string_idx.len() + gsubr_idx.len();
        let priv_off = cs_off + cs_idx.len();
        let top_idx = build_cff_index(
            &[&make_dict(
                cs_off as i32,
                priv_dict.len() as i32,
                priv_off as i32,
            )],
            false,
        );
        assert_eq!(top_idx.len(), dummy_top.len());

        let mut cff = Vec::new();
        cff.extend_from_slice(&[1, 0, 4, 4]);
        cff.extend_from_slice(&name_idx);
        cff.extend_from_slice(&top_idx);
        cff.extend_from_slice(&string_idx);
        cff.extend_from_slice(&gsubr_idx);
        cff.extend_from_slice(&cs_idx);
        cff.extend_from_slice(&priv_dict);
        cff.extend_from_slice(&lsubr_idx);
        cff
    }

    fn build_synthetic_cff2(
        charstrings: &[&[u8]],
        gsubrs: &[&[u8]],
        fd0_lsubrs: &[&[u8]],
        fd1_lsubrs: &[&[u8]],
    ) -> Vec<u8> {
        let gsubr_idx = build_cff_index(gsubrs, true);
        let cs_idx = build_cff_index(charstrings, true);
        let lsubr0 = build_cff_index(fd0_lsubrs, true);
        let lsubr1 = build_cff_index(fd1_lsubrs, true);

        let mut priv0 = Vec::new();
        priv0.push(29);
        priv0.extend_from_slice(&(6i32).to_be_bytes());
        priv0.push(19);
        let priv1 = priv0.clone();

        let make_fd = |priv_size: i32, priv_off: i32| {
            let mut d = Vec::new();
            d.push(29);
            d.extend_from_slice(&priv_size.to_be_bytes());
            d.push(29);
            d.extend_from_slice(&priv_off.to_be_bytes());
            d.push(18);
            d
        };
        let dummy_fd_array = build_cff_index(&[&make_fd(0, 0), &make_fd(0, 0)], true);

        // FDSelect format 4: gid 0..2 -> fd 0, gid 2..len -> fd 1
        let mut fd_select = Vec::new();
        fd_select.push(4); // format 4
        fd_select.extend_from_slice(&2u32.to_be_bytes()); // nRanges
        fd_select.extend_from_slice(&0u32.to_be_bytes());
        fd_select.extend_from_slice(&0u16.to_be_bytes());
        fd_select.extend_from_slice(&2u32.to_be_bytes());
        fd_select.extend_from_slice(&1u16.to_be_bytes());
        fd_select.extend_from_slice(&(charstrings.len() as u32).to_be_bytes());

        let make_top = |cs_off: i32, fd_arr_off: i32, fd_sel_off: i32| {
            let mut d = Vec::new();
            d.push(29);
            d.extend_from_slice(&cs_off.to_be_bytes());
            d.push(17);
            d.push(29);
            d.extend_from_slice(&fd_arr_off.to_be_bytes());
            d.extend_from_slice(&[12, 36]);
            d.push(29);
            d.extend_from_slice(&fd_sel_off.to_be_bytes());
            d.extend_from_slice(&[12, 37]);
            d
        };
        let dummy_top = make_top(0, 0, 0);
        let cs_off = 5 + dummy_top.len() + gsubr_idx.len();
        let fd_arr_off = cs_off + cs_idx.len();
        let fd_sel_off = fd_arr_off + dummy_fd_array.len();
        let priv0_off = fd_sel_off + fd_select.len();
        let priv1_off = priv0_off + priv0.len() + lsubr0.len();

        let top = make_top(cs_off as i32, fd_arr_off as i32, fd_sel_off as i32);
        let fd_array = build_cff_index(
            &[
                &make_fd(priv0.len() as i32, priv0_off as i32),
                &make_fd(priv1.len() as i32, priv1_off as i32),
            ],
            true,
        );
        assert_eq!(fd_array.len(), dummy_fd_array.len());

        let mut cff2 = Vec::new();
        cff2.extend_from_slice(&[2, 0, 5]);
        cff2.extend_from_slice(&(top.len() as u16).to_be_bytes());
        cff2.extend_from_slice(&top);
        cff2.extend_from_slice(&gsubr_idx);
        cff2.extend_from_slice(&cs_idx);
        cff2.extend_from_slice(&fd_array);
        cff2.extend_from_slice(&fd_select);
        cff2.extend_from_slice(&priv0);
        cff2.extend_from_slice(&lsubr0);
        cff2.extend_from_slice(&priv1);
        cff2.extend_from_slice(&lsubr1);
        cff2
    }

    #[test]
    fn glyf_simple_composite_empty_and_cycle_guard() {
        // Build a TrueType font with:
        // gid 0: empty
        // gid 1: simple contour
        // gid 2: composite referencing gid 1 twice (deduplicated!)
        // gid 3: cyclic composite referencing gid 4
        // gid 4: cyclic composite referencing gid 3
        let mut glyf = Vec::new();
        let mut offsets = vec![0u32]; // gid 0 start

        // gid 0: empty
        offsets.push(glyf.len() as u32);

        // gid 1: simple glyph (padded to 2-byte boundary)
        let simple: [u8; 20] = [
            0, 1, 0, 0, 0, 0, 0, 10, 0, 10, 0, 2, 0, 0, 0x31, 0x33, 0x27, 10, 10, 10,
        ];
        glyf.extend_from_slice(&simple);
        offsets.push(glyf.len() as u32);

        // gid 2: composite referencing gid 1 twice
        let comp2: [u8; 22] = [
            0xff, 0xff, 0, 0, 0, 0, 0, 10, 0, 10, // header (numberOfContours = -1)
            0x00, 0x22, 0, 1, 0, 0, // MORE_COMPONENTS | ARGS_ARE_XY_VALUES, gid=1, dx=0, dy=0
            0x00, 0x02, 0, 1, 5, 0, // ARGS_ARE_XY_VALUES, gid=1, dx=5, dy=0
        ];
        glyf.extend_from_slice(&comp2);
        offsets.push(glyf.len() as u32);

        // gid 3 -> gid 4
        let comp3: [u8; 16] = [0xff, 0xff, 0, 0, 0, 0, 0, 10, 0, 10, 0x00, 0x02, 0, 4, 0, 0];
        glyf.extend_from_slice(&comp3);
        offsets.push(glyf.len() as u32);

        // gid 4 -> gid 3 (cycle!)
        let comp4: [u8; 16] = [0xff, 0xff, 0, 0, 0, 0, 0, 10, 0, 10, 0x00, 0x02, 0, 3, 0, 0];
        glyf.extend_from_slice(&comp4);
        offsets.push(glyf.len() as u32);

        let mut loca = Vec::new();
        for off in offsets {
            loca.extend_from_slice(&((off / 2) as u16).to_be_bytes());
        }

        let mut src = tables("GlyfExt", 400, &[('A', 1), ('B', 2)]);
        for (tag, data) in &mut src {
            match &*tag {
                b"maxp" => put_u16(data, 4, 5),
                b"glyf" => *data = glyf.clone(),
                b"loca" => *data = loca.clone(),
                _ => {}
            }
        }
        let font_bytes = sfnt(&src);
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::Bytes(font_bytes))
                .build(&Control)
                .unwrap(),
        );
        let located = registry
            .locate(&FontQuery::new(["GlyfExt"]), &Control)
            .unwrap()
            .unwrap();
        let reader = registry.open_glyph_reader(&located, &Control).unwrap();
        assert!(reader.has_glyf());
        assert_eq!(reader.num_glyphs(), 5);
        assert_eq!(
            reader.glyf_range(0),
            Some(ExternalByteRange { offset: 0, len: 0 })
        );
        assert_eq!(
            reader.read_glyf_bytes(0, &Control).unwrap(),
            Some(Vec::new())
        );
        assert_eq!(
            reader.read_glyf_bytes(1, &Control).unwrap().as_deref(),
            Some(simple.as_slice())
        );

        let comps = reader.read_glyf_with_composites(2, &Control).unwrap();
        assert_eq!(comps.len(), 2);
        assert_eq!(comps[0], (2, comp2.to_vec()));
        assert_eq!(comps[1], (1, simple.to_vec()));

        // Composite cycle is rejected cleanly.
        assert_eq!(
            reader
                .read_glyf_with_composites(3, &Control)
                .unwrap_err()
                .kind(),
            crate::ErrorKind::InvalidFont
        );

        // Tight composite depth limit triggers LimitExceeded.
        let shallow = located
            .open_glyph_reader(
                ExternalGlyphLimits::default().with_max_composite_depth(0),
                &Control,
            )
            .unwrap();
        assert_eq!(
            shallow
                .read_glyf_with_composites(2, &Control)
                .unwrap_err()
                .resource_limit()
                .unwrap()
                .resource,
            ResourceKind::CompositeDepth
        );
    }

    #[test]
    fn cff1_and_cff2_stream_charstrings_and_subrs_without_full_table_load() {
        // Test CFF1 on a large synthetic payload (pad a huge unused glyph 2 to 512 KiB).
        let huge = vec![0xaa; 512 * 1024];
        let cff1 = build_synthetic_cff1(
            &[b"notdef", b"glyphA-cff1", &huge],
            &[b"gsubr0", b"gsubr1"],
            &[b"lsubr0"],
        );
        let mut src1 = tables("Cff1Ext", 400, &[('A', 1)]);
        src1.retain(|(tag, _)| !matches!(tag, b"glyf" | b"loca"));
        for (tag, data) in &mut src1 {
            if tag == b"maxp" {
                put_u16(data, 4, 3);
            }
        }
        src1.push((*b"CFF ", cff1));
        let bytes1 = sfnt(&src1);

        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let bytes_read_for_cff1 = {
            let dir = crate::test_font::TempDir::new();
            let path = dir.path().join("cff1.otf");
            std::fs::write(&path, &bytes1).unwrap();
            let catalog = Catalog::builder()
                .with_source(FontSource::File(path))
                .build(&Control)
                .unwrap();
            let registry = FontRegistry::new(catalog.clone());
            let located = registry
                .locate(&FontQuery::new(["Cff1Ext"]), &Control)
                .unwrap()
                .unwrap();
            let reader = registry.open_glyph_reader(&located, &Control).unwrap();
            assert_eq!(reader.cff_version(), Some(ExternalCffVersion::Cff1));
            assert!(!reader.has_glyf());
            assert_eq!(
                reader.read_cff_charstring(1, &Control).unwrap().as_deref(),
                Some(b"glyphA-cff1".as_slice())
            );
            assert_eq!(reader.cff_global_subr_count(), 2);
            assert_eq!(
                reader.read_cff_global_subr(1, &Control).unwrap().as_deref(),
                Some(b"gsubr1".as_slice())
            );
            assert_eq!(reader.cff_local_subr_count(1), 1);
            assert_eq!(
                reader
                    .read_cff_local_subr(1, 0, &Control)
                    .unwrap()
                    .as_deref(),
                Some(b"lsubr0".as_slice())
            );
            assert!(reader.cff_global_subrs_range().is_some());
            assert!(reader.cff_local_subrs_range(1).is_some());
            catalog.open_files().bytes_read()
        };
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        assert!(
            bytes_read_for_cff1 < 32 * 1024,
            "streaming CFF1 read unexpectedly touched {bytes_read_for_cff1} bytes (huge glyph was 512 KiB)"
        );

        #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
        {
            let registry = FontRegistry::new(
                Catalog::builder()
                    .with_source(FontSource::Bytes(bytes1))
                    .build(&Control)
                    .unwrap(),
            );
            let located = registry
                .locate(&FontQuery::new(["Cff1Ext"]), &Control)
                .unwrap()
                .unwrap();
            let reader = registry.open_glyph_reader(&located, &Control).unwrap();
            assert_eq!(reader.cff_version(), Some(ExternalCffVersion::Cff1));
            assert_eq!(
                reader.read_cff_charstring(1, &Control).unwrap().as_deref(),
                Some(b"glyphA-cff1".as_slice())
            );
            assert_eq!(
                reader.read_cff_global_subr(1, &Control).unwrap().as_deref(),
                Some(b"gsubr1".as_slice())
            );
            assert_eq!(
                reader
                    .read_cff_local_subr(1, 0, &Control)
                    .unwrap()
                    .as_deref(),
                Some(b"lsubr0".as_slice())
            );
        }

        // Test CFF2 with FDSelect format 4 + distinct per-FD Local Subrs.
        let cff2 = build_synthetic_cff2(
            &[b"notdef2", b"fd0-g1", b"fd1-g2", &huge],
            &[b"cff2-gsubr"],
            &[b"fd0-lsubr"],
            &[b"fd1-lsubr0", b"fd1-lsubr1"],
        );
        let mut src2 = tables("Cff2Ext", 400, &[('A', 1), ('B', 2)]);
        src2.retain(|(tag, _)| !matches!(tag, b"glyf" | b"loca"));
        for (tag, data) in &mut src2 {
            if tag == b"maxp" {
                put_u16(data, 4, 4);
            }
        }
        src2.push((*b"CFF2", cff2));
        let registry2 = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::Bytes(sfnt(&src2)))
                .build(&Control)
                .unwrap(),
        );
        let located2 = registry2
            .locate(&FontQuery::new(["Cff2Ext"]), &Control)
            .unwrap()
            .unwrap();
        let reader2 = registry2.open_glyph_reader(&located2, &Control).unwrap();
        assert_eq!(reader2.cff_version(), Some(ExternalCffVersion::Cff2));
        assert_eq!(reader2.cff_fd_index(1), Some(0));
        assert_eq!(reader2.cff_fd_index(2), Some(1));
        assert_eq!(
            reader2.read_cff_charstring(2, &Control).unwrap().as_deref(),
            Some(b"fd1-g2".as_slice())
        );
        assert_eq!(
            reader2
                .read_cff_global_subr(0, &Control)
                .unwrap()
                .as_deref(),
            Some(b"cff2-gsubr".as_slice())
        );
        assert_eq!(
            reader2
                .read_cff_local_subr(1, 0, &Control)
                .unwrap()
                .as_deref(),
            Some(b"fd0-lsubr".as_slice())
        );
        assert_eq!(
            reader2
                .read_cff_local_subr(2, 1, &Control)
                .unwrap()
                .as_deref(),
            Some(b"fd1-lsubr1".as_slice())
        );
        // Helper sanity check for push_cff_int coverage.
        let mut tmp = Vec::new();
        push_cff_int(&mut tmp, 42);
        assert_eq!(tmp, vec![181]);
    }

    #[test]
    fn sbix_reads_png_resolves_dupe_and_rejects_cycles() {
        // 5 glyphs:
        // 0: empty
        // 1: png payload
        // 2: dupe -> 1
        // 3: dupe -> 4 (cycle)
        // 4: dupe -> 3 (cycle)
        let mut strike = Vec::new();
        strike.extend_from_slice(&128u16.to_be_bytes()); // ppem
        strike.extend_from_slice(&72u16.to_be_bytes()); // ppi

        let mut glyph_data = Vec::new();
        let data_base = 4 + (5 + 1) * 4;
        let mut rel_offs = vec![data_base as u32];
        // gid 0: empty
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 1: PNG
        glyph_data.extend_from_slice(&(-5i16).to_be_bytes());
        glyph_data.extend_from_slice(&12i16.to_be_bytes());
        glyph_data.extend_from_slice(b"png ");
        glyph_data.extend_from_slice(b"\x89PNG-EMOJI");
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 2: dupe -> 1
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(b"dupe");
        glyph_data.extend_from_slice(&1u16.to_be_bytes());
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 3: dupe -> 4
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(b"dupe");
        glyph_data.extend_from_slice(&4u16.to_be_bytes());
        rel_offs.push((data_base + glyph_data.len()) as u32);
        // gid 4: dupe -> 3
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(&0i16.to_be_bytes());
        glyph_data.extend_from_slice(b"dupe");
        glyph_data.extend_from_slice(&3u16.to_be_bytes());
        rel_offs.push((data_base + glyph_data.len()) as u32);

        for off in rel_offs {
            strike.extend_from_slice(&off.to_be_bytes());
        }
        strike.extend_from_slice(&glyph_data);

        let mut sbix = Vec::new();
        sbix.extend_from_slice(&1u16.to_be_bytes()); // version
        sbix.extend_from_slice(&1u16.to_be_bytes()); // flags
        sbix.extend_from_slice(&1u32.to_be_bytes()); // numStrikes
        sbix.extend_from_slice(&12u32.to_be_bytes()); // strikeOffset[0]
        sbix.extend_from_slice(&strike);

        let mut src = tables("SbixExt", 400, &[('A', 1)]);
        src.retain(|(tag, _)| !matches!(tag, b"glyf" | b"loca"));
        for (tag, data) in &mut src {
            if tag == b"maxp" {
                put_u16(data, 4, 5);
            }
        }
        src.push((*b"sbix", sbix));

        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::Bytes(sfnt(&src)))
                .build(&Control)
                .unwrap(),
        );
        let located = registry
            .locate(&FontQuery::new(["SbixExt"]), &Control)
            .unwrap()
            .unwrap();
        let reader = registry.open_glyph_reader(&located, &Control).unwrap();
        assert_eq!(reader.bitmap_strikes().len(), 1);
        assert_eq!(
            reader.bitmap_strikes()[0].format,
            ExternalBitmapFormat::Sbix
        );
        assert_eq!(reader.bitmap_strikes()[0].ppem_x, 128);
        assert_eq!(reader.bitmap_strikes()[0].ppi, Some(72));

        assert_eq!(reader.read_bitmap_glyph(0, 0, &Control).unwrap(), None);
        let g1 = reader.read_bitmap_glyph(0, 1, &Control).unwrap().unwrap();
        assert_eq!(g1.graphic_type, *b"png ");
        assert_eq!(g1.origin_x, -5);
        assert_eq!(g1.origin_y, 12);
        assert_eq!(g1.data, b"\x89PNG-EMOJI");

        // `dupe` transparently resolves to glyph 1.
        let g2 = reader.read_bitmap_glyph(0, 2, &Control).unwrap().unwrap();
        assert_eq!(g2, g1);

        // Cyclic `dupe` fails cleanly.
        assert_eq!(
            reader.read_bitmap_glyph(0, 3, &Control).unwrap_err().kind(),
            crate::ErrorKind::InvalidFont
        );
    }

    #[test]
    fn cblc_cbdt_supports_index_formats_1_2_3_4_5_and_png_payloads() {
        // Construct CBDT with:
        // - Format 17 (SmallGlyphMetrics + PNG) for subtable format 1 (gid 1)
        // - Format 19 (PNG only, shared BigGlyphMetrics) for subtable format 2 (gid 2)
        // - Format 18 (BigGlyphMetrics + PNG) for subtable format 3 (gid 3)
        // - Format 17 for subtable format 4 (sparse gid 5)
        // - Format 19 for subtable format 5 (sparse gid 7)
        let mut cbdt = Vec::new();
        cbdt.extend_from_slice(&3u16.to_be_bytes());
        cbdt.extend_from_slice(&0u16.to_be_bytes());

        let off_fmt1 = cbdt.len() as u32;
        cbdt.extend_from_slice(&[16, 16, 1, 14, 18]); // SmallGlyphMetrics
        cbdt.extend_from_slice(&(7u32).to_be_bytes());
        cbdt.extend_from_slice(b"PNG-F17");
        let len_fmt1 = cbdt.len() as u32 - off_fmt1;

        let off_fmt2 = cbdt.len() as u32;
        cbdt.extend_from_slice(&(7u32).to_be_bytes());
        cbdt.extend_from_slice(b"PNG-F19");
        let len_fmt2 = cbdt.len() as u32 - off_fmt2;

        let off_fmt3 = cbdt.len() as u32;
        cbdt.extend_from_slice(&[20, 20, 2, 18, 22, 0, 0, 20]); // BigGlyphMetrics
        cbdt.extend_from_slice(&(7u32).to_be_bytes());
        cbdt.extend_from_slice(b"PNG-F18");
        let len_fmt3 = cbdt.len() as u32 - off_fmt3;

        let off_fmt4 = cbdt.len() as u32;
        cbdt.extend_from_slice(&[12, 12, 0, 10, 12]);
        cbdt.extend_from_slice(&(7u32).to_be_bytes());
        cbdt.extend_from_slice(b"PNG-SP4");
        let len_fmt4 = cbdt.len() as u32 - off_fmt4;

        let off_fmt5 = cbdt.len() as u32;
        cbdt.extend_from_slice(&(7u32).to_be_bytes());
        cbdt.extend_from_slice(b"PNG-SP5");
        let len_fmt5 = cbdt.len() as u32 - off_fmt5;

        // Build the 5 IndexSubTables.
        let mut sub1 = Vec::new();
        sub1.extend_from_slice(&1u16.to_be_bytes());
        sub1.extend_from_slice(&17u16.to_be_bytes());
        sub1.extend_from_slice(&off_fmt1.to_be_bytes());
        sub1.extend_from_slice(&0u32.to_be_bytes());
        sub1.extend_from_slice(&len_fmt1.to_be_bytes());

        let mut sub2 = Vec::new();
        sub2.extend_from_slice(&2u16.to_be_bytes());
        sub2.extend_from_slice(&19u16.to_be_bytes());
        sub2.extend_from_slice(&off_fmt2.to_be_bytes());
        sub2.extend_from_slice(&len_fmt2.to_be_bytes());
        sub2.extend_from_slice(&[24, 24, 3, 20, 26, 0, 0, 24]); // BigGlyphMetrics

        let mut sub3 = Vec::new();
        sub3.extend_from_slice(&3u16.to_be_bytes());
        sub3.extend_from_slice(&18u16.to_be_bytes());
        sub3.extend_from_slice(&off_fmt3.to_be_bytes());
        sub3.extend_from_slice(&0u16.to_be_bytes());
        sub3.extend_from_slice(&(len_fmt3 as u16).to_be_bytes());

        let mut sub4 = Vec::new();
        sub4.extend_from_slice(&4u16.to_be_bytes());
        sub4.extend_from_slice(&17u16.to_be_bytes());
        sub4.extend_from_slice(&off_fmt4.to_be_bytes());
        sub4.extend_from_slice(&1u32.to_be_bytes()); // numGlyphs
        sub4.extend_from_slice(&5u16.to_be_bytes());
        sub4.extend_from_slice(&0u16.to_be_bytes());
        sub4.extend_from_slice(&0u16.to_be_bytes());
        sub4.extend_from_slice(&(len_fmt4 as u16).to_be_bytes());

        let mut sub5 = Vec::new();
        sub5.extend_from_slice(&5u16.to_be_bytes());
        sub5.extend_from_slice(&19u16.to_be_bytes());
        sub5.extend_from_slice(&off_fmt5.to_be_bytes());
        sub5.extend_from_slice(&len_fmt5.to_be_bytes());
        sub5.extend_from_slice(&[32, 32, 4, 28, 34, 0, 0, 32]);
        sub5.extend_from_slice(&1u32.to_be_bytes());
        sub5.extend_from_slice(&7u16.to_be_bytes());

        let subs: [(u16, u16, &[u8]); 5] = [
            (1, 1, &sub1),
            (2, 2, &sub2),
            (3, 3, &sub3),
            (5, 5, &sub4),
            (7, 7, &sub5),
        ];
        let array_offset = 8 + 48;
        let array_size = subs.len() * 8;
        let mut sub_body = Vec::new();
        let mut array_bytes = Vec::new();
        for (first, last, sub) in subs {
            let add_off = (array_size + sub_body.len()) as u32;
            array_bytes.extend_from_slice(&first.to_be_bytes());
            array_bytes.extend_from_slice(&last.to_be_bytes());
            array_bytes.extend_from_slice(&add_off.to_be_bytes());
            sub_body.extend_from_slice(sub);
        }

        let mut cblc = Vec::new();
        cblc.extend_from_slice(&3u16.to_be_bytes());
        cblc.extend_from_slice(&0u16.to_be_bytes());
        cblc.extend_from_slice(&1u32.to_be_bytes()); // numSizes
        let mut size_rec = [0u8; 48];
        size_rec[0..4].copy_from_slice(&(array_offset as u32).to_be_bytes());
        size_rec[4..8].copy_from_slice(&((array_size + sub_body.len()) as u32).to_be_bytes());
        size_rec[8..12].copy_from_slice(&(subs.len() as u32).to_be_bytes());
        size_rec[40..42].copy_from_slice(&1u16.to_be_bytes()); // startGlyphIndex
        size_rec[42..44].copy_from_slice(&7u16.to_be_bytes()); // endGlyphIndex
        size_rec[44] = 109; // ppemX
        size_rec[45] = 109; // ppemY
        size_rec[46] = 32; // bitDepth
        cblc.extend_from_slice(&size_rec);
        cblc.extend_from_slice(&array_bytes);
        cblc.extend_from_slice(&sub_body);

        let mut src = tables("CbdtExt", 400, &[('A', 1)]);
        src.retain(|(tag, _)| !matches!(tag, b"glyf" | b"loca"));
        for (tag, data) in &mut src {
            if tag == b"maxp" {
                put_u16(data, 4, 8);
            }
        }
        src.push((*b"CBLC", cblc));
        src.push((*b"CBDT", cbdt));

        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::Bytes(sfnt(&src)))
                .build(&Control)
                .unwrap(),
        );
        let located = registry
            .locate(&FontQuery::new(["CbdtExt"]), &Control)
            .unwrap()
            .unwrap();
        let reader = registry.open_glyph_reader(&located, &Control).unwrap();
        assert_eq!(reader.bitmap_strikes().len(), 1);
        assert_eq!(
            reader.bitmap_strikes()[0].format,
            ExternalBitmapFormat::Cbdt
        );
        assert_eq!(reader.bitmap_strikes()[0].ppem_x, 109);
        assert_eq!(reader.bitmap_strikes()[0].bit_depth, Some(32));

        let check = |gid, expected: &[u8], fmt: u16, width: u8| {
            let g = reader.read_bitmap_glyph(0, gid, &Control).unwrap().unwrap();
            assert_eq!(g.format, ExternalBitmapFormat::Cbdt);
            assert_eq!(g.graphic_type, *b"png ");
            assert_eq!(g.cbdt_image_format, Some(fmt));
            assert_eq!(g.metrics.unwrap().width, width);
            assert_eq!(g.data, expected);
        };
        check(1, b"PNG-F17", 17, 16);
        check(2, b"PNG-F19", 19, 24);
        check(3, b"PNG-F18", 18, 20);
        assert_eq!(reader.read_bitmap_glyph(0, 4, &Control).unwrap(), None);
        check(5, b"PNG-SP4", 17, 12);
        assert_eq!(reader.read_bitmap_glyph(0, 6, &Control).unwrap(), None);
        check(7, b"PNG-SP5", 19, 32);
    }

    #[test]
    fn svg_streams_plain_and_gzip_documents_without_full_table_load() {
        let plain_svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><g id=\"glyph1\"/></svg>";
        // Minimal RFC 1952 gzip header + synthetic body to verify `is_gzip_compressed()`.
        let gzip_svg = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\xffSYNTH-SVGZ-BODY";
        let huge_svg = vec![b'X'; 512 * 1024];

        // Build OpenType `SVG ` table:
        // Header (10 bytes): version=0, svgDocumentListOffset=10, reserved=0
        // SVGDocumentList at offset 10: numEntries=3, 3 * 12-byte records (total 38 bytes)
        let list_offset = 10u32;
        let list_header_len = 2 + 3 * 12;
        let doc0_rel = list_header_len as u32;
        let doc1_rel = doc0_rel + plain_svg.len() as u32;
        let doc2_rel = doc1_rel + gzip_svg.len() as u32;

        let mut svg_table = Vec::new();
        svg_table.extend_from_slice(&0u16.to_be_bytes());
        svg_table.extend_from_slice(&list_offset.to_be_bytes());
        svg_table.extend_from_slice(&0u32.to_be_bytes());
        svg_table.extend_from_slice(&3u16.to_be_bytes());
        // Entry 0: shared range gid 1..=3 -> plain_svg
        svg_table.extend_from_slice(&1u16.to_be_bytes());
        svg_table.extend_from_slice(&3u16.to_be_bytes());
        svg_table.extend_from_slice(&doc0_rel.to_be_bytes());
        svg_table.extend_from_slice(&(plain_svg.len() as u32).to_be_bytes());
        // Entry 1: gid 4..=4 -> gzip_svg
        svg_table.extend_from_slice(&4u16.to_be_bytes());
        svg_table.extend_from_slice(&4u16.to_be_bytes());
        svg_table.extend_from_slice(&doc1_rel.to_be_bytes());
        svg_table.extend_from_slice(&(gzip_svg.len() as u32).to_be_bytes());
        // Entry 2: gid 5..=5 -> huge_svg (never fetched!)
        svg_table.extend_from_slice(&5u16.to_be_bytes());
        svg_table.extend_from_slice(&5u16.to_be_bytes());
        svg_table.extend_from_slice(&doc2_rel.to_be_bytes());
        svg_table.extend_from_slice(&(huge_svg.len() as u32).to_be_bytes());
        svg_table.extend_from_slice(plain_svg);
        svg_table.extend_from_slice(gzip_svg);
        svg_table.extend_from_slice(&huge_svg);

        let mut src = tables("SvgExt", 400, &[('A', 1), ('B', 4), ('E', 5)]);
        src.push((*b"SVG ", svg_table));
        let font_bytes = sfnt(&src);

        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        let bytes_read = {
            let dir = crate::test_font::TempDir::new();
            let path = dir.path().join("svg_ext.ttf");
            std::fs::write(&path, &font_bytes).unwrap();
            let catalog = Catalog::builder()
                .with_source(FontSource::File(path))
                .build(&Control)
                .unwrap();
            let registry = FontRegistry::new(catalog.clone());
            let located = registry
                .locate(&FontQuery::new(["SvgExt"]), &Control)
                .unwrap()
                .unwrap();
            let reader = registry.open_glyph_reader(&located, &Control).unwrap();
            assert!(reader.has_svg());
            assert_eq!(reader.svg_document_range(1), reader.svg_document_range(2));
            assert_eq!(reader.svg_document_range(2), reader.svg_document_range(3));
            assert_eq!(reader.svg_document_range(99), None);

            let doc2 = reader.read_svg_document(2, &Control).unwrap().unwrap();
            assert_eq!(doc2.start_glyph_id, 1);
            assert_eq!(doc2.end_glyph_id, 3);
            assert!(!doc2.is_gzip_compressed());
            assert_eq!(doc2.data, plain_svg);

            let doc4 = reader.read_svg_document(4, &Control).unwrap().unwrap();
            assert_eq!(doc4.start_glyph_id, 4);
            assert_eq!(doc4.end_glyph_id, 4);
            assert!(doc4.is_gzip_compressed());
            assert_eq!(doc4.data, gzip_svg);

            assert_eq!(reader.read_svg_document(0, &Control).unwrap(), None);
            assert_eq!(reader.read_svg_document(99, &Control).unwrap(), None);
            catalog.open_files().bytes_read()
        };
        #[cfg(all(feature = "fs", not(target_family = "wasm")))]
        assert!(
            bytes_read < 32 * 1024,
            "streaming SVG read unexpectedly read {bytes_read} bytes (unused huge doc was 512 KiB)"
        );

        #[cfg(not(all(feature = "fs", not(target_family = "wasm"))))]
        {
            let catalog = Catalog::builder()
                .with_source(FontSource::Bytes(font_bytes))
                .build(&Control)
                .unwrap();
            let registry = FontRegistry::new(catalog);
            let located = registry
                .locate(&FontQuery::new(["SvgExt"]), &Control)
                .unwrap()
                .unwrap();
            let reader = registry.open_glyph_reader(&located, &Control).unwrap();
            assert!(reader.has_svg());
            let doc2 = reader.read_svg_document(2, &Control).unwrap().unwrap();
            assert_eq!(doc2.data, plain_svg);
            assert!(!doc2.is_gzip_compressed());
            let doc4 = reader.read_svg_document(4, &Control).unwrap().unwrap();
            assert_eq!(doc4.data, gzip_svg);
            assert!(doc4.is_gzip_compressed());
        }
    }

    #[test]
    fn parse_cff_dict_handles_cff2_variable_operators_22_through_25() {
        // CFF2 Top DICT with `maxstack` (25) and `vstore` (24) BEFORE CharStrings (17),
        // FDArray (12 36), and FDSelect (12 37).
        let mut top = Vec::new();
        push_cff_int(&mut top, 513);
        top.push(25); // maxstack
        push_cff_int(&mut top, 1024);
        top.push(24); // vstore
        push_cff_int(&mut top, 2048);
        top.push(17); // CharStrings
        push_cff_int(&mut top, 4096);
        top.extend_from_slice(&[12, 36]); // FDArray
        push_cff_int(&mut top, 8192);
        top.extend_from_slice(&[12, 37]); // FDSelect

        let top_fields = parse_cff_dict(&top);
        assert_eq!(top_fields.charstrings, Some(2048));
        assert_eq!(top_fields.fd_array, Some(4096));
        assert_eq!(top_fields.fd_select, Some(8192));

        // CFF2 Private DICT with `vsindex` (22) and a blended `StdHW` (`... 23 10`) BEFORE
        // `Subrs` (19).
        let mut priv_dict = Vec::new();
        push_cff_int(&mut priv_dict, 1);
        priv_dict.push(22); // vsindex
        push_cff_int(&mut priv_dict, 80); // base StdHW
        push_cff_int(&mut priv_dict, -12); // delta 0
        push_cff_int(&mut priv_dict, 18); // delta 1
        push_cff_int(&mut priv_dict, 1); // N = 1 blended operand
        priv_dict.push(23); // blend (non-terminating)
        priv_dict.push(10); // StdHW (consumes blended operand)
        push_cff_int(&mut priv_dict, 64);
        priv_dict.push(19); // Subrs

        let priv_fields = parse_cff_dict(&priv_dict);
        assert_eq!(priv_fields.subrs, Some(64));
    }

    #[test]
    fn external_reader_hardening_bounds_errors_and_cblc_validation() {
        assert_eq!(
            checked_range_end(u32::MAX, 4, u32::MAX).unwrap_err().kind(),
            crate::ErrorKind::InvalidFont
        );
        assert_eq!(
            checked_range_end(10, 10, 16).unwrap_err().kind(),
            crate::ErrorKind::InvalidFont
        );

        // Corrupt CBLC strike with out-of-bounds array or > 65_536 index subtables is skipped.
        let mut cblc = Vec::new();
        cblc.extend_from_slice(&3u16.to_be_bytes());
        cblc.extend_from_slice(&0u16.to_be_bytes());
        cblc.extend_from_slice(&2u32.to_be_bytes());
        // Strike 0: numIndexSubTables = 70_000 (> 65_536 cap).
        let mut rec0 = [0u8; 48];
        rec0[0..4].copy_from_slice(&104u32.to_be_bytes());
        rec0[8..12].copy_from_slice(&70_000u32.to_be_bytes());
        rec0[44] = 32;
        rec0[45] = 32;
        cblc.extend_from_slice(&rec0);
        // Strike 1: array_offset + num_subtables * 8 exceeds cblc.len().
        let mut rec1 = [0u8; 48];
        rec1[0..4].copy_from_slice(&104u32.to_be_bytes());
        rec1[8..12].copy_from_slice(&4u32.to_be_bytes());
        rec1[44] = 64;
        rec1[45] = 64;
        cblc.extend_from_slice(&rec1);
        cblc.extend_from_slice(&[0u8; 8]); // only 1 entry, not 4

        let mut src = tables("BadCblc", 400, &[('A', 1)]);
        src.push((*b"CBLC", cblc));
        src.push((*b"CBDT", vec![0, 3, 0, 0]));
        let registry = FontRegistry::new(
            Catalog::builder()
                .with_source(FontSource::Bytes(sfnt(&src)))
                .build(&Control)
                .unwrap(),
        );
        let located = registry
            .locate(&FontQuery::new(["BadCblc"]), &Control)
            .unwrap()
            .unwrap();
        let reader = registry.open_glyph_reader(&located, &Control).unwrap();
        assert!(reader.bitmap_strikes().is_empty());
    }
}
