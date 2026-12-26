//! Lazy physical face handles and bounded, standalone SFNT snapshots.

use crate::budget::{FontByteBudget, ResourceKind, check_limit};
use crate::sfnt::{ParsedFace, RawFace};
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
use crate::source::FileStamp;
use crate::{
    Checkpoint, ContentDigest, Error, FaceKey, FaceMetadata, FaceProvenance, FontData, FontLimits,
    MatchSource, Stage, Variation, VariationMatch,
};
use std::sync::{Arc, OnceLock};

pub(crate) mod bitmap;
mod tables;
pub(crate) use tables::assemble_from_bytes;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) use tables::assemble_from_pooled_file;
#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
pub(crate) use tables::check_path;
#[cfg(all(feature = "fs", not(target_family = "wasm")))]
pub(crate) use tables::file_directory;
#[cfg(all(feature = "platform-query", target_vendor = "apple"))]
pub(crate) use tables::try_coretext_disk_directory;

/// Policy controlling which bitmap strikes (`sbix`, `CBLC`/`CBDT`, `EBLC`/`EBDT`) are retained
/// when assembling a standalone SFNT snapshot.
///
/// Pruning happens via positional disk I/O (`pread`/`seek_read`) **before** charging the resident
/// byte budget, reducing multi-strike emoji fonts such as 183 MiB `Apple Color Emoji.ttc` to a
/// standard ~8–20 MiB single-strike SFNT with zero custom rasterizer glue.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BitmapStrikeFilter {
    /// Keep every bitmap strike unchanged.
    #[default]
    All,
    /// Keep the single best strike: the smallest strike with `ppem >= target_ppem`, or if all
    /// strikes are smaller than `target_ppem`, the largest available strike.
    ///
    /// Never produces an empty 0-strike bitmap table when the source has at least one strike.
    NearestSingle { target_ppem: u16 },
    /// Keep every strike with `ppem <= max_ppem`, falling back to the smallest available strike
    /// if every strike exceeds `max_ppem`.
    ///
    /// Never produces an empty 0-strike bitmap table when the source has at least one strike.
    MaxPpem { max_ppem: u16 },
}

impl BitmapStrikeFilter {
    pub const fn is_all(self) -> bool {
        matches!(self, Self::All)
    }

    /// Selects the kept strike indices (in original table order) from a slice of per-strike ppems.
    pub(crate) fn select_indices(self, ppems: &[u16]) -> Vec<usize> {
        if ppems.is_empty() {
            return Vec::new();
        }
        match self {
            Self::All => (0..ppems.len()).collect(),
            Self::NearestSingle { target_ppem } => {
                let ge = ppems
                    .iter()
                    .enumerate()
                    .filter(|&(_, &ppem)| ppem >= target_ppem)
                    .min_by_key(|&(idx, &ppem)| (ppem, idx));
                let chosen = ge.or_else(|| {
                    ppems
                        .iter()
                        .enumerate()
                        .max_by(|&(idx_a, &ppem_a), &(idx_b, &ppem_b)| {
                            ppem_a.cmp(&ppem_b).then_with(|| idx_b.cmp(&idx_a))
                        })
                });
                chosen.map(|(idx, _)| vec![idx]).unwrap_or_default()
            }
            Self::MaxPpem { max_ppem } => {
                let kept: Vec<usize> = ppems
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, &ppem)| (ppem <= max_ppem).then_some(idx))
                    .collect();
                if !kept.is_empty() {
                    return kept;
                }
                let smallest = ppems
                    .iter()
                    .enumerate()
                    .min_by_key(|&(idx, &ppem)| (ppem, idx))
                    .map(|(idx, _)| idx);
                smallest.into_iter().collect()
            }
        }
    }
}

/// An entry in a located face's OpenType SFNT table directory.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableDirectoryEntry {
    /// Four-byte OpenType table tag (for example `*b"glyf"` or `*b"cmap"`).
    pub tag: [u8; 4],
    /// Unpadded table byte length, or `None` when the native handle advertises tags
    /// without exposing per-table lengths.
    pub length: Option<u32>,
}

/// Controls whether a successful snapshot occupies the registry's resident budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterializeMode {
    /// Share the snapshot with subsequent requests until eviction.
    Cached,
    /// Charge only the single-result ceiling and leave the registry caches untouched.
    Uncached,
}

/// Table policy for rebuilding a physical face at index zero. Signatures are always removed.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TableSnapshotFilter {
    /// Preserve every table except DSIG.
    All,
    /// Keep metrics, names, Unicode mapping, layout and variation metrics. Unsuitable for
    /// rendering, glyph extents, bitmap, COLR or SVG access. Without HVAR/VVAR, advances
    /// that depend on gvar fall back to static metrics.
    MetricsAndShaping,
    /// Remove outlines, glyph variations and color/bitmap artwork. Keep unknown tables.
    SkipOutlines,
    /// Strip large glyph outline and bitmap payload tables (`glyf`, `CFF `, `CFF2`, `gvar`,
    /// `sbix`, `CBDT`, `EBDT`, `SVG `) while **retaining** compact index, vector-color, metric,
    /// and shaping tables (`loca`, `CBLC`, `EBLC`, `COLR`, `CPAL`, `GSUB`, `GPOS`, `fvar`, etc.)
    /// so callers can pair a compact resident snapshot directly with [`crate::ExternalGlyphReader`].
    ExternalOutlines,
    /// Always keep `head`, `maxp`, `hhea`, `hmtx` and `cmap`.
    ///
    /// Retaining `glyf` automatically retains `loca`; excluding `glyf` drops `loca` unless
    /// `loca` is explicitly listed in `include` (and not in `exclude`).
    Custom {
        /// Optional allowlist. `None` starts with every table.
        include: Option<Vec<[u8; 4]>>,
        /// Tags to remove. Excluding `glyf` removes `loca` unless `include` explicitly lists `loca`.
        exclude: Vec<[u8; 4]>,
    },
}

const REQUIRED: [[u8; 4]; 5] = [*b"head", *b"maxp", *b"hhea", *b"hmtx", *b"cmap"];

impl TableSnapshotFilter {
    pub(crate) fn canonical(&self) -> Self {
        let mut filter = self.clone();
        if let Self::Custom { include, exclude } = &mut filter {
            for tags in include.iter_mut().chain([exclude]) {
                tags.sort_unstable();
                tags.dedup();
            }
        }
        filter
    }

    pub(crate) fn retains(&self, tag: &[u8; 4]) -> bool {
        if tag == b"DSIG" {
            return false;
        }
        if REQUIRED.contains(tag) {
            return true;
        }
        match self {
            Self::All => true,
            Self::MetricsAndShaping => matches!(
                tag,
                b"OS/2"
                    | b"name"
                    | b"post"
                    | b"vhea"
                    | b"vmtx"
                    | b"VORG"
                    | b"GDEF"
                    | b"GSUB"
                    | b"GPOS"
                    | b"morx"
                    | b"feat"
                    | b"kern"
                    | b"kerx"
                    | b"ankr"
                    | b"trak"
                    | b"BASE"
                    | b"MATH"
                    | b"fvar"
                    | b"avar"
                    | b"STAT"
                    | b"HVAR"
                    | b"VVAR"
                    | b"MVAR"
            ),
            Self::SkipOutlines => !matches!(
                tag,
                b"glyf"
                    | b"loca"
                    | b"CFF "
                    | b"CFF2"
                    | b"gvar"
                    | b"sbix"
                    | b"CBDT"
                    | b"CBLC"
                    | b"EBDT"
                    | b"EBLC"
                    | b"SVG "
                    | b"COLR"
                    | b"CPAL"
                    | b"VARC"
            ),
            Self::ExternalOutlines => !matches!(
                tag,
                b"glyf" | b"CFF " | b"CFF2" | b"gvar" | b"sbix" | b"CBDT" | b"EBDT" | b"SVG "
            ),
            Self::Custom { include, exclude } => {
                if tag == b"loca" {
                    let retains_glyf = include.as_ref().is_none_or(|tags| tags.contains(b"glyf"))
                        && !exclude.contains(b"glyf");
                    if retains_glyf {
                        return true;
                    }
                    return include.as_ref().is_some_and(|tags| tags.contains(b"loca"))
                        && !exclude.contains(b"loca");
                }
                include.as_ref().is_none_or(|tags| tags.contains(tag)) && !exclude.contains(tag)
            }
        }
    }

    pub(crate) fn validate(&self, has: impl Fn(&[u8; 4]) -> bool) -> Result<(), Error> {
        if !REQUIRED.iter().all(&has) {
            return Err(invalid("missing required SFNT table"));
        }
        if self.retains(b"glyf") && has(b"glyf") != has(b"loca") {
            return Err(invalid("incomplete glyf/loca pair"));
        }
        Ok(())
    }
}

pub(crate) fn invalid(message: &str) -> Error {
    Error::InvalidFont {
        path: None,
        message: message.into(),
    }
}

/// Snapshot storage and table policy. Defaults to a cached full face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializeOptions {
    /// Registry retention policy.
    pub mode: MaterializeMode,
    /// Tables to include in the standalone SFNT.
    pub filter: TableSnapshotFilter,
    /// Bitmap strike pruning policy for `sbix`, `CBLC`/`CBDT`, and `EBLC`/`EBDT`.
    pub bitmap_strikes: BitmapStrikeFilter,
}

impl Default for MaterializeOptions {
    fn default() -> Self {
        Self::full_cached()
    }
}

impl MaterializeOptions {
    /// Cache a full standalone face.
    pub fn full_cached() -> Self {
        Self {
            mode: MaterializeMode::Cached,
            filter: TableSnapshotFilter::All,
            bitmap_strikes: BitmapStrikeFilter::All,
        }
    }
    /// Return a full face owned by the caller.
    pub fn full_uncached() -> Self {
        Self::full_cached().with_mode(MaterializeMode::Uncached)
    }
    /// Cache a metrics and shaping snapshot.
    pub fn metrics_and_shaping_cached() -> Self {
        Self::full_cached().with_filter(TableSnapshotFilter::MetricsAndShaping)
    }
    /// Return a metrics and shaping snapshot owned by the caller.
    pub fn metrics_and_shaping_uncached() -> Self {
        Self::metrics_and_shaping_cached().with_mode(MaterializeMode::Uncached)
    }
    /// Cache a compact snapshot stripped of large outline/bitmap payloads (`glyf`, `CFF `,
    /// `CFF2`, `gvar`, `sbix`, `CBDT`, `EBDT`, `SVG `) while keeping index and vector-color
    /// tables (`loca`, `CBLC`, `EBLC`, `COLR`, `CPAL`) ready for [`crate::ExternalGlyphReader`].
    pub fn external_outlines_cached() -> Self {
        Self::full_cached().with_filter(TableSnapshotFilter::ExternalOutlines)
    }
    /// Return an uncached snapshot using [`TableSnapshotFilter::ExternalOutlines`].
    pub fn external_outlines_uncached() -> Self {
        Self::external_outlines_cached().with_mode(MaterializeMode::Uncached)
    }
    /// Change the retention policy.
    pub fn with_mode(mut self, mode: MaterializeMode) -> Self {
        self.mode = mode;
        self
    }
    /// Change the retained tables.
    pub fn with_filter(mut self, filter: TableSnapshotFilter) -> Self {
        self.filter = filter;
        self
    }
    /// Change the bitmap strike pruning policy (`sbix`, `CBLC`/`CBDT`, `EBLC`/`EBDT`).
    pub fn with_bitmap_strike_filter(mut self, bitmap_strikes: BitmapStrikeFilter) -> Self {
        self.bitmap_strikes = bitmap_strikes;
        self
    }
    /// Shorthand for `.with_bitmap_strike_filter(BitmapStrikeFilter::NearestSingle { target_ppem })`.
    pub fn with_target_bitmap_ppem(self, target_ppem: u16) -> Self {
        self.with_bitmap_strike_filter(BitmapStrikeFilter::NearestSingle { target_ppem })
    }
    /// Shorthand for `.with_bitmap_strike_filter(BitmapStrikeFilter::MaxPpem { max_ppem })`.
    pub fn with_max_bitmap_ppem(self, max_ppem: u16) -> Self {
        self.with_bitmap_strike_filter(BitmapStrikeFilter::MaxPpem { max_ppem })
    }

    pub(crate) fn is_default_full(&self) -> bool {
        self.filter == TableSnapshotFilter::All && self.bitmap_strikes.is_all()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FaceInfo {
    pub metadata: Arc<FaceMetadata>,
    pub provenance: FaceProvenance,
    pub variations: Vec<Variation>,
    pub scale: f32,
}

/// Immutable single-face SFNT. Caller-held bytes survive cache eviction.
#[derive(Debug, Clone)]
pub struct FontSnapshot {
    pub(crate) bytes: Arc<[u8]>,
    pub(crate) digest: ContentDigest,
    pub(crate) info: FaceInfo,
    pub(crate) filter: TableSnapshotFilter,
    pub(crate) bitmap_strikes: BitmapStrikeFilter,
}

impl AsRef<[u8]> for FontSnapshot {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl FontSnapshot {
    /// Borrow the standalone SFNT.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Share the standalone bytes without copying them.
    pub fn shared_bytes(&self) -> Arc<[u8]> {
        self.bytes.clone()
    }
    /// Metadata of the original physical face, including names omitted by a filter.
    pub fn metadata(&self) -> &FaceMetadata {
        &self.info.metadata
    }
    /// Origin of the physical face.
    pub fn provenance(&self) -> &FaceProvenance {
        &self.info.provenance
    }
    /// Selected design coordinates to apply when shaping.
    pub fn variations(&self) -> &[Variation] {
        &self.info.variations
    }
    /// Selected size multiplier.
    pub fn scale(&self) -> f32 {
        self.info.scale
    }
    /// SHA-256 of the serialized standalone SFNT.
    pub fn content_digest(&self) -> ContentDigest {
        self.digest
    }
    /// Requested table policy.
    pub fn filter(&self) -> &TableSnapshotFilter {
        &self.filter
    }
    /// Requested bitmap strike pruning policy.
    pub const fn bitmap_strikes(&self) -> BitmapStrikeFilter {
        self.bitmap_strikes
    }
    /// Standalone snapshots always have index zero.
    pub const fn face_index(&self) -> u32 {
        0
    }
    /// Computes synthetic bold/oblique hints for this snapshot against an explicit requested
    /// weight and style.
    pub fn synthetic_style_for(
        &self,
        requested_weight: crate::FontWeight,
        requested_style: crate::FontStyle,
    ) -> crate::SyntheticStyle {
        self.metadata()
            .synthetic_style_for(requested_weight, requested_style, self.variations())
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum SourceIdentity {
    #[cfg(all(feature = "platform-query", windows))]
    DirectWrite(DirectWriteIdentity),
    Memory(ContentDigest),
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    Disk {
        path: std::path::PathBuf,
        stamp: FileStamp,
        #[cfg(all(feature = "platform-query", windows))]
        direct_write: Option<Arc<crate::platform::DwriteLocationIdentity>>,
        #[cfg(feature = "system-scan")]
        probe: Option<Arc<crate::scan::FaceProbe>>,
    },
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    CoreText(
        Arc<crate::platform::coretext::NativeFace>,
        Option<FileStamp>,
    ),
}

#[cfg(all(feature = "platform-query", windows))]
type DwriteFace = windows::Win32::Graphics::DirectWrite::IDWriteFontFace;

#[cfg(all(feature = "platform-query", windows))]
#[derive(Clone)]
pub(crate) struct DirectWriteIdentity(DwriteFace);

#[cfg(all(feature = "platform-query", windows))]
impl PartialEq for DirectWriteIdentity {
    fn eq(&self, other: &Self) -> bool {
        use windows_core::Interface;
        self.0.as_raw() == other.0.as_raw()
    }
}

#[cfg(all(feature = "platform-query", windows))]
impl Eq for DirectWriteIdentity {}

#[cfg(all(feature = "platform-query", windows))]
impl std::hash::Hash for DirectWriteIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        use windows_core::Interface;
        self.0.as_raw().hash(state);
    }
}

#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
pub(crate) struct IndexedCoverage {
    pub(crate) cmap: Arc<[u8]>,
    pub(crate) glyph_count: u16,
    pub(crate) probe: Option<Arc<crate::scan::FaceProbe>>,
    #[cfg(feature = "cluster-fallback")]
    pub(crate) os2: Option<[u8; 78]>,
}

pub(crate) enum LocatedSource {
    #[cfg(all(feature = "platform-query", windows))]
    DirectWrite(DwriteFace),
    Memory(FontData),
    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    Disk {
        path: std::path::PathBuf,
        strict_symlinks: bool,
        stamp: OnceLock<FileStamp>,
        pool: Arc<crate::io_pool::OpenFilePool>,
        // Coverage can borrow explicit bytes while the catalog lives. A lazy handle
        // alone must not keep an entire disk collection resident.
        loaded: Option<std::sync::Weak<Vec<u8>>>,
        #[cfg(feature = "system-scan")]
        scanned: Option<IndexedCoverage>,
        #[cfg(all(
            feature = "platform-query",
            any(
                windows,
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        expected: Option<Arc<crate::platform::PlatformFace>>,
    },
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    CoreText(
        Arc<crate::platform::coretext::NativeFace>,
        Arc<crate::io_pool::OpenFilePool>,
    ),
}

impl std::fmt::Debug for LocatedSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Memory(_) => "Memory",
            #[cfg(all(feature = "platform-query", windows))]
            Self::DirectWrite(_) => "DirectWrite",
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            Self::Disk { .. } => "Disk",
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            Self::CoreText(..) => "CoreText",
        })
    }
}

#[derive(Debug)]
struct CoverageSnapshot {
    cmap: Arc<[u8]>,
    glyph_count: u16,
    #[cfg(feature = "cluster-fallback")]
    last_resort: bool,
    #[cfg(feature = "cluster-fallback")]
    os2_prefix: Option<[u8; 78]>,
    #[cfg(feature = "cluster-fallback")]
    shaping: OnceLock<Option<crate::coverage::cluster::ShapingProbe>>,
}

#[cfg(feature = "cluster-fallback")]
type ShapingTables = Vec<(&'static [u8; 4], Vec<u8>)>;

/// A selected face without a new admission or selection pin. Clones share lazy coverage.
#[derive(Debug, Clone)]
pub struct LocatedFace {
    pub(crate) info: FaceInfo,
    pub(crate) index: u32,
    pub(crate) key: Option<FaceKey>,
    pub(crate) origin: MatchSource,
    pub(crate) fallback: bool,
    pub(crate) variation_match: Option<VariationMatch>,
    pub(crate) backing: Arc<LocatedSource>,
    pub(crate) owner: Arc<()>,
    pub(crate) limits: Arc<FontLimits>,
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    pub(crate) native_stamp: Option<FileStamp>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        )
    ))]
    pub(crate) instance: Arc<OnceLock<Vec<Variation>>>,
    coverage: Arc<OnceLock<CoverageSnapshot>>,
}

impl LocatedFace {
    pub(crate) fn new(
        info: FaceInfo,
        index: u32,
        key: Option<FaceKey>,
        origin: MatchSource,
        backing: LocatedSource,
        owner: Arc<()>,
        limits: Arc<FontLimits>,
    ) -> Self {
        Self {
            info,
            index,
            key,
            origin,
            fallback: false,
            variation_match: None,
            backing: Arc::new(backing),
            owner,
            limits,
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            native_stamp: None,
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd"
                )
            ))]
            instance: Arc::default(),
            coverage: Arc::default(),
        }
    }

    /// Physical metadata available before any coverage query.
    pub fn metadata(&self) -> &FaceMetadata {
        &self.info.metadata
    }
    /// Origin of the matched face.
    pub fn provenance(&self) -> &FaceProvenance {
        &self.info.provenance
    }
    /// Original collection index, or zero for standalone native handles.
    pub fn face_index(&self) -> u32 {
        self.index
    }
    /// Full source identity when the file digest was already known at location time.
    pub fn face_key(&self) -> Option<FaceKey> {
        self.key
    }
    /// Selected design coordinates. For a Fontconfig named instance obtained by
    /// family enumeration, first access can read the bounded fvar table. If the
    /// source has disappeared, only coordinates advertised by the service are available.
    pub fn variations(&self) -> &[Variation] {
        #[cfg(all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd"
            )
        ))]
        if let Ok(axes) = self.instance_coordinates(None, &crate::NoopCheckpoint) {
            return axes;
        }
        &self.info.variations
    }
    /// Selected size multiplier.
    pub fn scale(&self) -> f32 {
        self.info.scale
    }
    /// Provider that supplied this face.
    pub fn source(&self) -> MatchSource {
        self.origin
    }
    /// Whether selection reached the query's generic fallback.
    pub fn family_fallback_used(&self) -> bool {
        self.fallback
    }
    /// Variation-selector (`cmap` format 14) match quality when produced by a cluster
    /// fallback lookup containing Unicode variation sequences.
    pub fn variation_match(&self) -> Option<VariationMatch> {
        self.variation_match
    }

    /// Computes synthetic bold/oblique hints for this located face against `query`.
    pub fn synthetic_style(&self, query: &crate::FontQuery) -> crate::SyntheticStyle {
        self.synthetic_style_for(query.weight, query.style)
    }

    /// Computes synthetic bold/oblique hints for this located face against an explicit
    /// weight and style.
    pub fn synthetic_style_for(
        &self,
        requested_weight: crate::FontWeight,
        requested_style: crate::FontStyle,
    ) -> crate::SyntheticStyle {
        self.metadata()
            .synthetic_style_for(requested_weight, requested_style, self.variations())
    }

    /// Returns `true` when `self` and `other` identify the same physical face without
    /// performing filesystem I/O or full-file admission.
    pub fn is_same_face(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.backing, &other.backing) && self.index == other.index {
            return true;
        }
        if let (Some(a), Some(b)) = (self.key, other.key) {
            return a == b;
        }
        match (self.backing.as_ref(), other.backing.as_ref()) {
            (LocatedSource::Memory(a), LocatedSource::Memory(b)) => {
                self.index == other.index && a.content_digest() == b.content_digest()
            }
            #[cfg(all(feature = "platform-query", windows))]
            (LocatedSource::DirectWrite(a), LocatedSource::DirectWrite(b)) => {
                self.index == other.index
                    && DirectWriteIdentity(a.clone()) == DirectWriteIdentity(b.clone())
            }
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            (
                LocatedSource::Disk {
                    path: pa,
                    stamp: sa,
                    #[cfg(all(feature = "platform-query", windows))]
                        expected: ea,
                    ..
                },
                LocatedSource::Disk {
                    path: pb,
                    stamp: sb,
                    #[cfg(all(feature = "platform-query", windows))]
                        expected: eb,
                    ..
                },
            ) => {
                if self.index != other.index || !same_font_path(pa, pb) {
                    return false;
                }
                if let (Some(a), Some(b)) = (sa.get(), sb.get()) {
                    return a == b;
                }
                #[cfg(all(feature = "platform-query", windows))]
                if let (Some(a), Some(b)) = (
                    sa.get().map(|s| s.last_write_time).or_else(|| {
                        ea.as_ref()
                            .and_then(|f| f.location_identity.as_ref())
                            .map(|id| id.last_write_time)
                    }),
                    sb.get().map(|s| s.last_write_time).or_else(|| {
                        eb.as_ref()
                            .and_then(|f| f.location_identity.as_ref())
                            .map(|id| id.last_write_time)
                    }),
                ) {
                    return a == b;
                }
                true
            }
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            (LocatedSource::CoreText(a, _), LocatedSource::CoreText(b, _)) => {
                let stamps_ok = match (self.native_stamp, other.native_stamp) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
                stamps_ok && a.is_same_physical_face(b)
            }
            #[cfg(all(
                feature = "fs",
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            (
                LocatedSource::Disk {
                    path: disk_path,
                    stamp: disk_stamp,
                    ..
                },
                LocatedSource::CoreText(native, _),
            ) => same_disk_and_coretext_face(
                disk_path,
                disk_stamp.get().copied(),
                self.metadata().post_script_name.as_deref(),
                native,
                other.native_stamp,
            ),
            #[cfg(all(
                feature = "fs",
                feature = "platform-query",
                not(target_family = "wasm"),
                target_vendor = "apple"
            ))]
            (
                LocatedSource::CoreText(native, _),
                LocatedSource::Disk {
                    path: disk_path,
                    stamp: disk_stamp,
                    ..
                },
            ) => same_disk_and_coretext_face(
                disk_path,
                disk_stamp.get().copied(),
                other.metadata().post_script_name.as_deref(),
                native,
                self.native_stamp,
            ),
            #[cfg(any(
                all(feature = "fs", not(target_family = "wasm")),
                all(feature = "platform-query", any(windows, target_vendor = "apple"))
            ))]
            _ => false,
        }
    }

    pub(crate) fn matches_resolved_instance(&self, key: &crate::InstanceKey) -> bool {
        self.face_key()
            .is_some_and(|fk| key.matches_face(fk, self.variations(), self.scale()))
    }

    pub(crate) fn matches_resolved_face(&self, resolved: &crate::ResolvedFace) -> bool {
        if self.matches_resolved_instance(resolved.instance_key()) {
            return true;
        }
        let same_path = matches!(
            (self.provenance().path(), resolved.provenance().path()),
            (Some(a), Some(b)) if same_font_path(a, b)
        );
        if self.face_key().is_none()
            && same_path
            && self.scale().to_bits() == resolved.scale().to_bits()
            && self.variations() == resolved.variations()
        {
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            if matches!(self.backing.as_ref(), LocatedSource::CoreText(..)) {
                return self.metadata().post_script_name.is_some()
                    && self.metadata().post_script_name == resolved.metadata().post_script_name;
            }
            if self.index == resolved.face_index() {
                return match (
                    self.metadata().post_script_name.as_deref(),
                    resolved.metadata().post_script_name.as_deref(),
                ) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
            }
            // A pruned/repackaged standalone snapshot resets `face_index` to 0 while preserving
            // provenance path and PostScript name of the original TTC member (`self.index > 0`).
            if resolved.face_index() == 0 && self.index > 0 {
                return self.metadata().post_script_name.is_some()
                    && self.metadata().post_script_name == resolved.metadata().post_script_name;
            }
        }
        false
    }

    /// Lists OpenType SFNT tables advertised by this face in canonical tag order without
    /// reading table payloads.
    pub fn table_directory(
        &self,
        control: &dyn Checkpoint,
    ) -> Result<Vec<TableDirectoryEntry>, Error> {
        self.with_tables(control, |tables| tables.directory_entries())
    }

    /// Returns `true` when this face's SFNT directory contains `tag`.
    pub fn has_table(&self, tag: [u8; 4], control: &dyn Checkpoint) -> Result<bool, Error> {
        self.with_tables(control, |tables| tables.has_table(&tag))
    }

    /// Reads one complete SFNT table up to `max_bytes`, returning `Ok(None)` when `tag` is absent
    /// or `Err(Error::Limit(ResourceKind::SystemTableBytes))` before allocation when the table
    /// exceeds `max_bytes`.
    pub fn read_table(
        &self,
        tag: [u8; 4],
        max_bytes: usize,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        self.with_tables(control, |tables| tables.read_table(&tag, max_bytes))
    }

    /// Reads a positional byte subrange `[offset..offset + len)` from one SFNT table without
    /// loading the rest of the table on disk, DirectWrite, or memory backings.
    ///
    /// Returns `Ok(None)` when `tag` is absent and `Err(Error::InvalidQuery(_))` when the
    /// requested range overflows or extends beyond the table length.
    pub fn read_table_range(
        &self,
        tag: [u8; 4],
        offset: u32,
        len: usize,
        control: &dyn Checkpoint,
    ) -> Result<Option<Vec<u8>>, Error> {
        self.with_tables(control, |tables| tables.read_table_range(&tag, offset, len))
    }

    /// Opens a bounded on-demand glyph and color-bitmap reader backed by this face's physical
    /// source (`OpenFilePool` positional I/O on disk, zero-copy slice in memory, or native table
    /// reads on pathless/sandboxed OS handles) without loading full `glyf`, `CFF `, `CFF2`,
    /// `sbix`, or `CBDT` tables into memory.
    pub fn open_glyph_reader(
        &self,
        limits: crate::ExternalGlyphLimits,
        control: &dyn Checkpoint,
    ) -> Result<crate::ExternalGlyphReader, Error> {
        crate::external::ExternalGlyphReader::open(self, limits, control)
    }

    /// Inspects OpenType `cmap` format 14 support for `(base, selector)` using this face's
    /// cached bounded coverage tables without full-file admission.
    pub fn variation_coverage(
        &self,
        base: char,
        selector: char,
        control: &dyn Checkpoint,
    ) -> Result<crate::VariationCoverage, Error> {
        #[cfg(feature = "cluster-fallback")]
        {
            self.variation_coverage_in_direction(
                base,
                selector,
                crate::TextDirection::LeftToRight,
                control,
            )
        }
        #[cfg(not(feature = "cluster-fallback"))]
        {
            let coverage = self.coverage(control)?;
            let has_nominal = crate::sfnt::parse_cmap(&coverage.cmap).is_some_and(|cmap| {
                crate::coverage::best_subtable_covers_character(cmap, coverage.glyph_count, base)
            });
            Ok(crate::coverage::cmap_format14_variation_coverage(
                &coverage.cmap,
                coverage.glyph_count,
                base,
                selector,
                has_nominal,
            ))
        }
    }

    /// Inspects OpenType `cmap` format 14 support for `(base, selector)`, applying RTL bidi
    /// mirroring to `base` when `direction` is [`crate::TextDirection::RightToLeft`].
    #[cfg(feature = "cluster-fallback")]
    pub fn variation_coverage_in_direction(
        &self,
        base: char,
        selector: char,
        direction: crate::TextDirection,
        control: &dyn Checkpoint,
    ) -> Result<crate::VariationCoverage, Error> {
        let coverage = self.coverage(control)?;
        let os2 = coverage.os2_prefix.as_ref().map(|table| table.as_slice());
        let Some(cmap) = crate::coverage::PlatformCmap::parse_with_os2(
            &coverage.cmap,
            os2,
            coverage.glyph_count,
        ) else {
            return Ok(crate::VariationCoverage::Unsupported);
        };
        Ok(cmap.variation_coverage(
            base,
            selector,
            direction == crate::TextDirection::RightToLeft,
        ))
    }

    pub(crate) fn identity(&self) -> SourceIdentity {
        match self.backing.as_ref() {
            #[cfg(all(feature = "platform-query", windows))]
            LocatedSource::DirectWrite(face) => {
                SourceIdentity::DirectWrite(DirectWriteIdentity(face.clone()))
            }
            LocatedSource::Memory(data) => SourceIdentity::Memory(data.content_digest()),
            #[cfg(all(feature = "fs", not(target_family = "wasm")))]
            LocatedSource::Disk {
                path,
                stamp,
                #[cfg(all(feature = "platform-query", windows))]
                expected,
                #[cfg(feature = "system-scan")]
                scanned,
                ..
            } => SourceIdentity::Disk {
                path: path.clone(),
                stamp: *stamp.get().expect("verified file identity"),
                #[cfg(all(feature = "platform-query", windows))]
                direct_write: expected
                    .as_ref()
                    .and_then(|face| face.location_identity.clone()),
                #[cfg(feature = "system-scan")]
                probe: scanned.as_ref().and_then(|face| face.probe.clone()),
            },
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            LocatedSource::CoreText(face, _) => {
                SourceIdentity::CoreText(face.clone(), self.native_stamp)
            }
        }
    }

    fn coverage(&self, control: &dyn Checkpoint) -> Result<&CoverageSnapshot, Error> {
        control.check(Stage::Query)?;
        if let Some(coverage) = self.coverage.get() {
            return Ok(coverage);
        }
        let coverage = self.load_coverage(control)?;
        control.check(Stage::Query)?;
        Ok(self.coverage.get_or_init(|| coverage))
    }

    fn load_coverage(&self, control: &dyn Checkpoint) -> Result<CoverageSnapshot, Error> {
        #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
        if let LocatedSource::Disk {
            scanned: Some(face),
            ..
        } = self.backing.as_ref()
        {
            return Ok(CoverageSnapshot {
                cmap: face.cmap.clone(),
                glyph_count: face.glyph_count,
                #[cfg(feature = "cluster-fallback")]
                last_resort: self.info.metadata.classification
                    == crate::FontClassification::LastResort,
                #[cfg(feature = "cluster-fallback")]
                os2_prefix: face.os2,
                #[cfg(feature = "cluster-fallback")]
                shaping: OnceLock::new(),
            });
        }
        self.with_coverage_tables(control, |tables| {
            let maxp = tables.prefix(b"maxp", 32)?;
            let glyph_count = crate::sfnt::parse_maxp_glyph_count(&maxp)
                .ok_or_else(|| invalid("invalid maxp"))?
                .get();
            let cmap = tables.cmap(&self.limits)?;
            crate::budget::checked_cmap_bytes(&cmap, control, Stage::Query, 0, &self.limits)?;
            #[cfg(feature = "cluster-fallback")]
            let last_resort = crate::coverage::is_last_resort_head(&tables.prefix(b"head", 18)?);
            Ok(CoverageSnapshot {
                cmap: cmap.into(),
                glyph_count,
                #[cfg(feature = "cluster-fallback")]
                last_resort,
                #[cfg(feature = "cluster-fallback")]
                os2_prefix: tables.prefix(b"OS/2", 78)?.first_chunk().copied(),
                #[cfg(feature = "cluster-fallback")]
                shaping: OnceLock::new(),
            })
        })
    }

    #[cfg(feature = "cluster-fallback")]
    fn shaping_probe<'a>(
        &self,
        coverage: &'a CoverageSnapshot,
        control: &dyn Checkpoint,
    ) -> Result<Option<&'a crate::coverage::cluster::ShapingProbe>, Error> {
        if let Some(cached) = coverage.shaping.get() {
            return Ok(cached.as_ref());
        }
        let layout = self.with_coverage_tables(control, |tables| tables.shaping())?;
        control.check(Stage::Query)?;
        let os2 = coverage.os2_prefix.as_ref().map(|table| table.as_slice());
        let probe = layout.and_then(|tables| {
            crate::coverage::cluster::ShapingProbe::from_owned_tables(&coverage.cmap, os2, tables)
        });
        Ok(coverage.shaping.get_or_init(|| probe).as_ref())
    }

    pub(crate) fn supports_located_fallback(
        &self,
        query: &crate::LocatedClusterQuery<'_>,
        implicit: bool,
        require_exact_variation: bool,
        control: &dyn Checkpoint,
    ) -> Result<Option<Option<VariationMatch>>, Error> {
        control.check(Stage::Fallback)?;
        if implicit && self.info.metadata.classification == crate::FontClassification::LastResort {
            return Ok(None);
        }
        #[cfg(not(feature = "cluster-fallback"))]
        {
            let _ = require_exact_variation;
            if implicit && !self.info.metadata.classification.allows_implicit_text() {
                return Ok(None);
            }
            let Some(ch) = query.text.chars().next() else {
                return Ok(None);
            };
            Ok(self.covers_scalar(ch, control)?.then_some(None))
        }
        #[cfg(feature = "cluster-fallback")]
        {
            use crate::coverage::cluster;
            let coverage = self.coverage(control)?;
            let request = query
                .glyph_fallback()
                .with_exact_variation(require_exact_variation);
            let os2 = coverage.os2_prefix.as_ref().map(|table| table.as_slice());
            if !cluster::cmap_may_cover_with_os2(
                &coverage.cmap,
                os2,
                coverage.glyph_count,
                request.text,
                request.rtl,
                request.require_exact_variation,
            ) {
                return Ok(None);
            }
            if implicit
                && !crate::coverage::allows_font_tables_parsed(
                    coverage.last_resort,
                    os2,
                    &coverage.cmap,
                    coverage.glyph_count,
                    Some((request.text, request.rtl)),
                )
            {
                return Ok(None);
            }
            if cluster::needs_isolated_shaping_probe(request)
                && let Some(probe) = self.shaping_probe(coverage, control)?
                && !probe.may_shape(request)
            {
                return Ok(None);
            }
            control.check(Stage::Fallback)?;
            let variation_match = if cluster::has_variation_sequence(request.text) {
                crate::coverage::PlatformCmap::parse_with_os2(
                    &coverage.cmap,
                    os2,
                    coverage.glyph_count,
                )
                .and_then(|cmap| cmap.cluster_variation_match(request.text, request.rtl))
            } else {
                None
            };
            Ok(Some(variation_match))
        }
    }

    /// Checks Unicode cmap mappings, excluding glyph zero and out-of-range glyphs.
    pub fn covers_scalar(&self, character: char, control: &dyn Checkpoint) -> Result<bool, Error> {
        let coverage = self.coverage(control)?;
        Ok(coverage.maps(character))
    }

    /// Checks a caller-segmented cluster, including format 14 variation sequences.
    /// With cluster-fallback, complex clusters can trigger a bounded shaping probe.
    pub fn covers_cluster(&self, text: &str, control: &dyn Checkpoint) -> Result<bool, Error> {
        control.check(Stage::Query)?;
        check_limit(
            ResourceKind::QueryBytes,
            text.len(),
            self.limits.max_query_bytes,
        )?;
        if text.is_empty() {
            return Ok(false);
        }
        let coverage = self.coverage(control)?;
        #[cfg(not(feature = "cluster-fallback"))]
        {
            let mut chars = text.chars().peekable();
            while let Some(base) = chars.next() {
                control.check(Stage::Query)?;
                let nominal = coverage.maps(base);
                if let Some(selector) = chars
                    .next_if(|ch| matches!(u32::from(*ch), 0xfe00..=0xfe0f | 0xe0100..=0xe01ef))
                {
                    if !crate::coverage::cmap_format14_variation_coverage(
                        &coverage.cmap,
                        coverage.glyph_count,
                        base,
                        selector,
                        nominal,
                    )
                    .is_supported()
                    {
                        return Ok(false);
                    }
                } else if !nominal {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        #[cfg(feature = "cluster-fallback")]
        {
            use crate::coverage::cluster;
            let request = crate::ClusterQuery::new(text).glyph_fallback();
            let os2 = coverage.os2_prefix.as_ref().map(|table| table.as_slice());
            if !cluster::cmap_may_cover_with_os2(
                &coverage.cmap,
                os2,
                coverage.glyph_count,
                text,
                false,
                false,
            ) {
                return Ok(false);
            }
            if !cluster::needs_isolated_shaping_probe(request) {
                return Ok(true);
            }
            let result = match self.shaping_probe(coverage, control)? {
                Some(probe) => probe.may_shape(request),
                None => true,
            };
            control.check(Stage::Query)?;
            Ok(result)
        }
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd"
        )
    ))]
    pub(crate) fn read_fvar(&self, control: &dyn Checkpoint) -> Result<Vec<u8>, Error> {
        self.with_tables(control, |tables| {
            let limit = crate::platform::MAX_FVAR_TABLE_BYTES;
            let bytes = tables.prefix(b"fvar", limit + 1)?;
            check_limit(ResourceKind::SystemTableBytes, bytes.len(), limit)?;
            Ok(bytes)
        })
    }

    pub(crate) fn build(
        &self,
        filter: &TableSnapshotFilter,
        bitmap_strikes: BitmapStrikeFilter,
        budget: FontByteBudget,
        control: &dyn Checkpoint,
    ) -> Result<Vec<u8>, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let LocatedSource::CoreText(face, pool) = self.backing.as_ref() {
            self.verify(control)?;
            return face.snapshot_with_options(
                filter,
                bitmap_strikes,
                Some((pool.as_ref(), self.limits.max_open_files, self.native_stamp)),
                budget,
                control,
            );
        }
        self.with_tables(control, |tables| {
            let bytes = tables.assemble(filter, bitmap_strikes, budget)?;
            #[cfg(all(
                feature = "platform-query",
                any(
                    windows,
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            if let LocatedSource::Disk {
                expected: Some(expected),
                ..
            } = self.backing.as_ref()
            {
                tables.validate_platform(expected, &bytes)?;
            }
            Ok(bytes)
        })
    }
}

impl CoverageSnapshot {
    fn maps(&self, ch: char) -> bool {
        crate::sfnt::parse_cmap(&self.cmap)
            .is_some_and(|cmap| crate::coverage::cmap_covers_character(&cmap, self.glyph_count, ch))
    }
}

pub(crate) fn validate_output(bytes: &[u8]) -> Result<(), Error> {
    let face = ParsedFace::parse(bytes, 0).map_err(invalid)?;
    let raw = read_fonts::FontRef::from_index(bytes, 0)
        .map_err(|_| invalid("invalid standalone SFNT"))?;
    use read_fonts::TableProvider;
    let count = raw
        .hhea()
        .map_err(|_| invalid("invalid hhea"))?
        .number_of_h_metrics();
    if !(1..=face.number_of_glyphs()).contains(&count)
        || raw.hmtx().is_err()
        || !face
            .cmap()
            .is_some_and(|cmap| crate::sfnt::cmap_subtables(&cmap).next().is_some())
    {
        return Err(invalid("invalid hmtx or cmap"));
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn normalize_windows_font_path(path: &str) -> String {
    let mut normalized = String::with_capacity(path.len());
    for ch in path.chars() {
        normalized.push(if ch == '/' { '\\' } else { ch });
    }
    let stripped = if normalized.len() >= 8
        && normalized.as_bytes()[..4] == *br"\\?\"
        && normalized.as_bytes()[4..8].eq_ignore_ascii_case(br"UNC\")
    {
        let mut unc = String::with_capacity(normalized.len() - 6);
        unc.push_str(r"\\");
        unc.push_str(&normalized[8..]);
        unc
    } else if let Some(rest) = normalized.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        normalized
    };
    let (prefix, rest) = match stripped.strip_prefix(r"\\") {
        Some(rest) => (r"\\", rest),
        None => ("", stripped.as_str()),
    };
    let mut collapsed = String::with_capacity(stripped.len());
    collapsed.push_str(prefix);
    let mut prev_sep = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if !prev_sep {
                collapsed.push('\\');
                prev_sep = true;
            }
        } else {
            collapsed.push(ch);
            prev_sep = false;
        }
    }
    collapsed
}

#[cfg(any(windows, test))]
fn same_windows_font_path_str(a: &str, b: &str) -> bool {
    let a = normalize_windows_font_path(a);
    let b = normalize_windows_font_path(b);
    unicase::UniCase::new(a.as_str()) == unicase::UniCase::new(b.as_str())
}

/// Zero-I/O lexical path equality for font paths.
///
/// On Windows, strips `\\?\UNC\` and `\\?\` verbatim prefixes, normalizes `/` vs `\`, and
/// compares case-insensitively so canonicalized catalog paths match raw platform paths.
pub(crate) fn same_font_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        if a == b {
            return true;
        }
        if let (Some(a_str), Some(b_str)) = (a.to_str(), b.to_str()) {
            return same_windows_font_path_str(a_str, b_str);
        }
        false
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

#[cfg(all(
    feature = "fs",
    feature = "platform-query",
    not(target_family = "wasm"),
    target_vendor = "apple"
))]
fn same_disk_and_coretext_face(
    disk_path: &std::path::Path,
    disk_stamp: Option<FileStamp>,
    disk_post_script_name: Option<&str>,
    native: &crate::platform::coretext::NativeFace,
    native_stamp: Option<FileStamp>,
) -> bool {
    let Some(native_path) = native.path.as_deref() else {
        return false;
    };
    if !same_font_path(disk_path, native_path) {
        return false;
    }
    if let (Some(a), Some(b)) = (disk_stamp, native_stamp)
        && a != b
    {
        return false;
    }
    !native.post_script_name.is_empty()
        && disk_post_script_name == Some(native.post_script_name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_normalization_handles_verbatim_unc_slashes_and_case() {
        assert!(same_windows_font_path_str(
            r"\\?\C:\Windows\Fonts\arial.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ));
        assert!(same_windows_font_path_str(
            r"\\?\C:\Windows\Fonts\arial.ttf",
            "c:/windows/fonts/ARIAL.TTF",
        ));
        assert!(same_windows_font_path_str(
            r"\\?\UNC\fileserver\Fonts\Arial.ttf",
            r"\\FILESERVER\fonts/arial.ttf",
        ));
        assert!(same_windows_font_path_str(
            r"\\?\unc\server\share\dir\\sub\font.otf",
            r"\\server\share\DIR\SUB\FONT.OTF",
        ));
        assert!(!same_windows_font_path_str(
            r"\\?\C:\Windows\Fonts\arial.ttf",
            r"\\?\C:\Windows\Fonts\times.ttf",
        ));
        assert!(!same_windows_font_path_str(
            r"\\?\C:\Windows\Fonts\arial.ttf",
            r"D:\Windows\Fonts\arial.ttf",
        ));
        assert!(!same_windows_font_path_str(
            r"\\?\UNC\serverA\share\font.ttf",
            r"\\serverB\share\font.ttf",
        ));
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    fn synthetic_disk_located(
        path: std::path::PathBuf,
        index: u32,
        post_script_name: Option<&str>,
    ) -> LocatedFace {
        let info = FaceInfo {
            metadata: Arc::new(FaceMetadata {
                families: Vec::new(),
                post_script_name: post_script_name.map(str::to_owned),
                weight: Default::default(),
                stretch: Default::default(),
                style: Default::default(),
                classification: Default::default(),
                color_tables: Default::default(),
                monospaced: false,
                variation_axes: Vec::new(),
            }),
            provenance: FaceProvenance::File(path.clone()),
            variations: Vec::new(),
            scale: 1.0,
        };
        let backing = LocatedSource::Disk {
            path,
            strict_symlinks: false,
            stamp: OnceLock::new(),
            pool: Arc::new(crate::io_pool::OpenFilePool::new()),
            loaded: None,
            #[cfg(feature = "system-scan")]
            scanned: None,
            #[cfg(all(
                feature = "platform-query",
                any(
                    windows,
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            expected: None,
        };
        LocatedFace::new(
            info,
            index,
            None,
            MatchSource::Platform,
            backing,
            Arc::default(),
            Arc::default(),
        )
    }

    #[cfg(all(feature = "fs", not(target_family = "wasm")))]
    #[test]
    fn matches_resolved_face_handles_pruned_standalone_ttc_member() {
        let path = std::path::PathBuf::from("/fonts/PingFang.ttc");
        let member2 = synthetic_disk_located(path.clone(), 2, Some("PingFangSC-Semibold"));
        let member0 = synthetic_disk_located(path.clone(), 0, Some("PingFangSC-Regular"));

        let standalone_meta = Arc::new(FaceMetadata {
            families: Vec::new(),
            post_script_name: Some("PingFangSC-Semibold".to_owned()),
            weight: Default::default(),
            stretch: Default::default(),
            style: Default::default(),
            classification: Default::default(),
            color_tables: Default::default(),
            monospaced: false,
            variation_axes: Vec::new(),
        });
        let standalone = crate::ResolvedFace::new(
            FontData::new(Vec::new(), [7u8; 32]),
            0,
            standalone_meta,
            FaceProvenance::File(path),
        );

        assert!(member2.matches_resolved_face(&standalone));
        assert!(!member0.matches_resolved_face(&standalone));
    }

    #[cfg(all(windows, feature = "fs"))]
    #[test]
    fn windows_is_same_face_and_matches_resolved_face_ignore_verbatim_prefix_and_case() {
        let verbatim = std::path::PathBuf::from(r"\\?\C:\Windows\Fonts\arial.ttf");
        let raw_upper = std::path::PathBuf::from("c:/Windows/Fonts/ARIAL.TTF");
        let a = synthetic_disk_located(verbatim, 0, Some("ArialMT"));
        let b = synthetic_disk_located(raw_upper.clone(), 0, Some("ArialMT"));
        assert!(a.is_same_face(&b));
        assert!(b.is_same_face(&a));

        let resolved = crate::ResolvedFace::new(
            FontData::new(Vec::new(), [9u8; 32]),
            0,
            Arc::clone(&b.info.metadata),
            FaceProvenance::File(raw_upper),
        );
        assert!(a.matches_resolved_face(&resolved));
    }
}
