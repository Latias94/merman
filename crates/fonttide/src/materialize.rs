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

mod tables;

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
    /// Always keep head, maxp, hhea, hmtx and cmap. Selecting glyf also selects loca.
    Custom {
        /// Optional allowlist. None starts with every table.
        include: Option<Vec<[u8; 4]>>,
        /// Tags to remove. Excluding glyf removes loca as well.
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
            Self::Custom { include, exclude } => {
                let tag = if tag == b"loca" { b"glyf" } else { tag };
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
    /// Standalone snapshots always have index zero.
    pub const fn face_index(&self) -> u32 {
        0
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
        // Coverage can borrow explicit bytes while the catalog lives. A lazy handle
        // alone must not keep an entire disk collection resident.
        loaded: Option<std::sync::Weak<Vec<u8>>>,
        #[cfg(feature = "system-scan")]
        scanned: Option<IndexedCoverage>,
        #[cfg(all(
            feature = "platform-query",
            any(
                windows,
                target_os = "linux",
                target_os = "freebsd",
                target_os = "android"
            )
        ))]
        expected: Option<Arc<crate::platform::PlatformFace>>,
    },
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    CoreText(Arc<crate::platform::coretext::NativeFace>),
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
            Self::CoreText(_) => "CoreText",
        })
    }
}

#[derive(Debug)]
struct CoverageSnapshot {
    cmap: Arc<[u8]>,
    glyph_count: u16,
    #[cfg(feature = "cluster-fallback")]
    os2_prefix: Option<[u8; 78]>,
    #[cfg(feature = "cluster-fallback")]
    shaping: OnceLock<Option<ShapingTables>>,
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
    pub(crate) backing: Arc<LocatedSource>,
    pub(crate) owner: Arc<()>,
    pub(crate) limits: Arc<FontLimits>,
    #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
    pub(crate) native_stamp: Option<FileStamp>,
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(target_os = "linux", target_os = "freebsd")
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
            backing: Arc::new(backing),
            owner,
            limits,
            #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
            native_stamp: None,
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(target_os = "linux", target_os = "freebsd")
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
            any(target_os = "linux", target_os = "freebsd")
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
    /// Primary and exact-name queries carry no cluster variation decision.
    pub fn variation_match(&self) -> Option<VariationMatch> {
        None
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
            LocatedSource::CoreText(face) => {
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
            Ok(CoverageSnapshot {
                cmap: cmap.into(),
                glyph_count,
                #[cfg(feature = "cluster-fallback")]
                os2_prefix: tables.prefix(b"OS/2", 78)?.first_chunk().copied(),
                #[cfg(feature = "cluster-fallback")]
                shaping: OnceLock::new(),
            })
        })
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
            if coverage.shaping.get().is_none() {
                let layout = self.with_coverage_tables(control, |tables| tables.shaping())?;
                control.check(Stage::Query)?;
                coverage.shaping.get_or_init(|| layout);
            }
            let Some(layout) = coverage.shaping.get().unwrap() else {
                return Ok(true);
            };
            let mut tables = vec![(b"cmap", coverage.cmap.as_ref())];
            if let Some(os2) = os2 {
                tables.push((b"OS/2", os2));
            }
            tables.extend(layout.iter().map(|(tag, bytes)| (*tag, bytes.as_slice())));
            let result = cluster::may_shape_after_cmap(request, &tables);
            control.check(Stage::Query)?;
            Ok(result)
        }
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(target_os = "linux", target_os = "freebsd")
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
        budget: FontByteBudget,
        control: &dyn Checkpoint,
    ) -> Result<Vec<u8>, Error> {
        #[cfg(all(feature = "platform-query", target_vendor = "apple"))]
        if let LocatedSource::CoreText(face) = self.backing.as_ref() {
            return face.snapshot_filtered(filter, budget, control);
        }
        self.with_tables(control, |tables| {
            let bytes = tables.assemble(filter, budget)?;
            #[cfg(all(
                feature = "platform-query",
                any(
                    windows,
                    target_os = "linux",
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
