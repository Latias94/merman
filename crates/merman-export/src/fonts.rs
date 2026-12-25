//! Closed, bounded font acquisition and shared native text measurement.

use super::font_selection::FontSelectionPolicy;
#[cfg(target_family = "wasm")]
use super::font_source::source_error;
pub use super::font_source::{NativeFontError, NativeFontErrorKind};
use super::font_source::{check_limit, checkpoint};
use fonttide::{Catalog, CatalogBuilder, FontLimits, FontRegistry};
use merman_model::{
    OperationControl, OperationLedgerError, OperationPhase, OperationResourceDomain,
    OperationResourceLimitExceeded, OperationResourceOverride, OperationResourceProvenance,
};
use merman_render::environment::{
    HostMeasurementResult, HostTextMeasurement, HostTextMeasurementError,
    HostTextMeasurementRequest, HostTextMeasurer, TextMeasurementOperation,
};
use merman_render::text::{
    TextStyle, WrapMode, split_html_br_lines, try_measure_wrapped_text_with_line_metrics,
};
use sha2::{Digest, Sha256};
use std::borrow::{Borrow, Cow};
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(not(target_family = "wasm"), any(test, feature = "system-fonts"))
))]
use std::collections::BTreeMap;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(not(target_family = "wasm"), any(test, feature = "system-fonts"))
))]
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

mod face;
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
mod resolver;
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
mod system;
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
use face::{fontdb_stretch, fontdb_style, stretch, style};

/// Explicit sources are processed in order; directory contents use stable path order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontSource {
    File(PathBuf),
    /// Resolves root and ancestor aliases before bounded traversal. Discovered symlinks are skipped.
    Directory(PathBuf),
}

/// Independent ceilings for font acquisition, residency, and shaping probes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeFontLimits {
    /// Maximum input sources, including duplicate files or memory buffers.
    pub max_files: usize,
    /// Font data budget (default: 256 MiB). Explicit inputs are checked before deduplication.
    /// Selected system data shares the resident budget with the retained explicit sources.
    pub max_bytes: usize,
    pub max_faces: usize,
    pub max_directory_entries: usize,
    pub max_directory_depth: usize,
    pub max_label_bytes: usize,
    /// Maximum uncached, nonempty shaping probes within one operation (default: 16384).
    /// Cached metrics and missing-glyph outcomes do not consume this budget. This provider limit
    /// is independent of render resource profiles; set it with `NativeFontOptions::with_limits`
    /// before loading fonts.
    pub max_measurements: usize,
    pub max_cache_entries: usize,
    pub max_cache_bytes: usize,
    /// Successful native font selections pinned for one operation, including exports.
    /// Unlike the optional measurement cache, exhausting these limits is terminal.
    pub max_selection_entries: usize,
    pub max_selection_bytes: usize,
    /// Metadata discovery is separate from resident font bytes.
    pub max_system_files: usize,
    /// Cumulative temporary discovery reads; selected snapshots use `max_bytes` instead.
    pub max_system_scan_bytes: usize,
    /// Maximum size of a single font file considered during bounded system discovery
    /// (default: 256 MiB). Larger files are skipped before reserving or reading scan bytes.
    pub max_single_source_bytes: usize,
    pub max_system_faces: usize,
    /// Cumulative character-map (`cmap`) bytes retained across bounded system font discovery
    /// (default: 64 MiB).
    pub max_system_cmap_bytes: usize,
    pub max_system_cmap_table_bytes: usize,
}

impl Default for NativeFontLimits {
    fn default() -> Self {
        Self {
            max_files: 256,
            max_bytes: 256 * 1024 * 1024,
            max_faces: 1024,
            max_directory_entries: 16_384,
            max_directory_depth: 16,
            max_label_bytes: 64 * 1024,
            max_measurements: 16_384,
            max_cache_entries: 1024,
            max_cache_bytes: 4 * 1024 * 1024,
            max_selection_entries: 16_384,
            max_selection_bytes: 4 * 1024 * 1024,
            max_system_files: 4096,
            max_system_scan_bytes: 2 * 1024 * 1024 * 1024,
            max_single_source_bytes: 256 * 1024 * 1024,
            max_system_faces: 16_384,
            max_system_cmap_bytes: 64 * 1024 * 1024,
            max_system_cmap_table_bytes: 1024 * 1024,
        }
    }
}

/// No system discovery occurs unless requested and compiled with `system-fonts`.
#[derive(Debug, Clone, Default)]
pub struct NativeFontOptions {
    pub sources: Vec<FontSource>,
    pub system_fonts: bool,
    pub limits: NativeFontLimits,
}

impl NativeFontOptions {
    /// Adds an explicit font file (`.ttf`, `.otf`, `.ttc`, `.otc`) in priority order.
    pub fn with_font_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.sources.push(FontSource::File(path.into()));
        self
    }

    /// Adds a directory to scan in stable path order for font files (symlinks are skipped).
    pub fn with_font_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.sources.push(FontSource::Directory(path.into()));
        self
    }

    /// Enables bounded, cancellable discovery from standard platform font roots when loaded
    /// with [`Self::load`]. On Linux this scan does not interpret `FONTCONFIG_FILE`.
    /// Use [`Self::with_font_dir`] or [`Self::with_font_file`] to add custom sources.
    pub fn with_system_fonts(mut self, enabled: bool) -> Self {
        self.system_fonts = enabled;
        self
    }

    /// Replaces the acquisition, residency, and shaping quotas applied by [`Self::load`].
    pub fn with_limits(mut self, limits: NativeFontLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Loads explicit font sources and optionally indexes bounded system fonts under `control`.
    ///
    /// # Errors
    ///
    /// Returns [`NativeFontError`] if system discovery is unavailable, explicit sources cannot be
    /// read or contain no valid faces, any [`NativeFontLimits`] quota is exceeded, or `control` is
    /// cancelled.
    pub fn load(self, control: &OperationControl) -> Result<NativeFontContext, NativeFontError> {
        self.load_inner(control, false)
    }

    /// Authorizes platform-managed discovery when system fonts are requested.
    /// Platform metadata access is outside Merman's acquisition limits; selected
    /// font bytes remain bounded and shared by measurement and painting.
    #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
    pub fn load_platform(
        self,
        control: &OperationControl,
    ) -> Result<NativeFontContext, NativeFontError> {
        self.load_inner(control, true)
    }

    fn load_inner(
        self,
        control: &OperationControl,
        platform_requested: bool,
    ) -> Result<NativeFontContext, NativeFontError> {
        control.terminal_checkpoint_at(OperationPhase::Admission)?;
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        if self.system_fonts {
            return Err(NativeFontError::SystemDiscoveryUnavailable);
        }
        let admission = checkpoint(control, OperationPhase::Admission);
        #[allow(unused_mut)]
        let mut builder = catalog_builder(&self.limits);
        #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
        let platform = self.system_fonts && platform_requested;
        #[cfg(not(all(feature = "platform-font-query", not(target_family = "wasm"))))]
        let platform = {
            let _ = platform_requested;
            false
        };
        #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
        if platform {
            builder = builder.with_platform(fonttide::PlatformCatalog::open(&admission)?);
        }
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        if self.system_fonts && !platform {
            builder = builder.with_system_scanner(fonttide::SystemScanner::standard_roots());
        }
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        let _ = platform;
        #[cfg(target_family = "wasm")]
        if let Some(FontSource::File(path) | FontSource::Directory(path)) = self.sources.first() {
            return Err(source_error(
                path,
                "filesystem font acquisition is unavailable on WebAssembly; provide font bytes",
            ));
        }
        #[cfg(not(target_family = "wasm"))]
        for source in self.sources {
            builder.add_source(match source {
                FontSource::File(path) => fonttide::FontSource::File(path),
                FontSource::Directory(path) => fonttide::FontSource::Directory(path),
            });
        }
        finish_catalog(builder.build(&admission)?, self.limits, control)
    }
}

/// Shared font bytes and selection policy for text measurement and native export.
/// Fonts are not embedded in SVG output. Missing glyph coverage is declined by default;
/// [`Self::with_strict_glyph_coverage`] makes it an operation error.
#[derive(Clone)]
pub struct NativeFontContext(Arc<FontContextInner>);

/// Operation-local evidence emitted by the exact resolver installed into usvg.
///
/// This tracks the admission provenance for the exact font database used by one export parse.
/// Initial context faces are caller-owned; the discovery resolver records later admissions.
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(not(target_family = "wasm"), any(test, feature = "system-fonts"))
))]
#[derive(Clone)]
pub(crate) struct NativeExportFontObserver {
    admitted_faces: Arc<Mutex<BTreeMap<usvg::FontKey, NativeExportFontSource>>>,
    family_fallback: Arc<AtomicBool>,
    glyph_fallback: Arc<AtomicBool>,
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(not(target_family = "wasm"), any(test, feature = "system-fonts"))
))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeExportFontSource {
    Caller,
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    System,
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(not(target_family = "wasm"), any(test, feature = "system-fonts"))
))]
impl NativeExportFontObserver {
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg",
        all(test, not(target_family = "wasm"))
    ))]
    fn new(database: &usvg::fontdb::Database) -> Self {
        Self {
            admitted_faces: Arc::new(Mutex::new(
                database
                    .faces()
                    .enumerate()
                    .map(|(index, _)| (usvg::FontKey(index as u64), NativeExportFontSource::Caller))
                    .collect(),
            )),
            family_fallback: Arc::new(AtomicBool::new(false)),
            glyph_fallback: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    pub(crate) fn admit(
        &self,
        key: usvg::FontKey,
        source: NativeExportFontSource,
    ) -> Result<(), NativeFontError> {
        let mut faces = self.admitted_faces.lock().map_err(|_| {
            NativeFontError::Measurement("font admission observer state is poisoned".to_owned())
        })?;
        // A system catalog can point at an already-explicit face. Its caller ownership wins.
        faces.entry(key).or_insert(source);
        Ok(())
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg",
        all(test, not(target_family = "wasm"))
    ))]
    pub(crate) fn admitted_faces(
        &self,
    ) -> Result<
        std::sync::MutexGuard<'_, BTreeMap<usvg::FontKey, NativeExportFontSource>>,
        NativeFontError,
    > {
        self.admitted_faces.lock().map_err(|_| {
            NativeFontError::Measurement("font admission observer state is poisoned".to_owned())
        })
    }

    pub(crate) fn mark_family_fallback(&self) {
        self.family_fallback.store(true, Ordering::Relaxed);
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg",
        all(test, feature = "system-fonts", not(target_family = "wasm"))
    ))]
    pub(crate) fn family_fallback_used(&self) -> bool {
        self.family_fallback.load(Ordering::Relaxed)
    }

    pub(crate) fn mark_glyph_fallback(&self) {
        self.glyph_fallback.store(true, Ordering::Relaxed);
    }

    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg",
        all(test, not(target_family = "wasm"))
    ))]
    pub(crate) fn glyph_fallback_used(&self) -> bool {
        self.glyph_fallback.load(Ordering::Relaxed)
    }
}

impl PartialEq for NativeFontContext {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for NativeFontContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeFontContext")
            .field("identity", &self.identity())
            .finish()
    }
}

struct FontContextInner {
    database: Arc<usvg::fontdb::Database>,
    selection: Arc<FontSelectionPolicy>,
    registry: FontRegistry,
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    selection_gate: Mutex<()>,
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    installations: Mutex<face::Installations>,
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    system_selection: Option<Arc<system::SystemSelection>>,
    default_family: String,
    language: Option<String>,
    identity: String,
    limits: NativeFontLimits,
    control: OperationControl,
    strict_glyph_coverage: bool,
    state: RwLock<MeasurementState>,
    fatal: OnceLock<NativeFontError>,
}

#[derive(Default)]
pub(super) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    const K: u64 = 0x517cc1b727220a95;

    #[inline]
    fn add_to_hash(&mut self, value: u64) {
        self.hash = (self.hash.rotate_left(5) ^ value).wrapping_mul(Self::K);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let chunk = u64::from_ne_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            self.add_to_hash(chunk);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let chunk = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            self.add_to_hash(u64::from(chunk));
            bytes = &bytes[4..];
        }
        if bytes.len() >= 2 {
            let chunk = u16::from_ne_bytes([bytes[0], bytes[1]]);
            self.add_to_hash(u64::from(chunk));
            bytes = &bytes[2..];
        }
        if let Some(&byte) = bytes.first() {
            self.add_to_hash(u64::from(byte));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_to_hash(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

pub(super) type FxBuildHasher = BuildHasherDefault<FxHasher>;

struct ShapeCacheKey {
    text: Box<str>,
    preserve: bool,
    tspan_preserve: bool,
    baseline: Option<TextMeasurementOperation>,
    font_family: Option<Box<str>>,
    font_size_bits: u64,
    font_weight: Option<Box<str>>,
    font_style: Option<Box<str>>,
    language: Option<Box<str>>,
}

#[derive(Clone, Copy)]
struct ShapeCacheKeyRef<'a> {
    text: &'a str,
    preserve: bool,
    tspan_preserve: bool,
    baseline: Option<TextMeasurementOperation>,
    font_family: Option<&'a str>,
    font_size_bits: u64,
    font_weight: Option<&'a str>,
    font_style: Option<&'a str>,
    language: Option<&'a str>,
}

impl ShapeCacheKeyRef<'_> {
    fn to_owned_key(self) -> ShapeCacheKey {
        ShapeCacheKey {
            text: self.text.into(),
            preserve: self.preserve,
            tspan_preserve: self.tspan_preserve,
            baseline: self.baseline,
            font_family: self.font_family.map(Into::into),
            font_size_bits: self.font_size_bits,
            font_weight: self.font_weight.map(Into::into),
            font_style: self.font_style.map(Into::into),
            language: self.language.map(Into::into),
        }
    }

    fn retained_bytes(self) -> usize {
        std::mem::size_of::<ShapeCacheKey>()
            .saturating_add(self.text.len())
            .saturating_add(self.font_family.map_or(0, str::len))
            .saturating_add(self.font_weight.map_or(0, str::len))
            .saturating_add(self.font_style.map_or(0, str::len))
            .saturating_add(self.language.map_or(0, str::len))
    }
}

trait ShapeCacheKeyView {
    fn as_key_ref(&self) -> ShapeCacheKeyRef<'_>;
}

impl ShapeCacheKeyView for ShapeCacheKey {
    #[inline]
    fn as_key_ref(&self) -> ShapeCacheKeyRef<'_> {
        ShapeCacheKeyRef {
            text: &self.text,
            preserve: self.preserve,
            tspan_preserve: self.tspan_preserve,
            baseline: self.baseline,
            font_family: self.font_family.as_deref(),
            font_size_bits: self.font_size_bits,
            font_weight: self.font_weight.as_deref(),
            font_style: self.font_style.as_deref(),
            language: self.language.as_deref(),
        }
    }
}

impl ShapeCacheKeyView for ShapeCacheKeyRef<'_> {
    #[inline]
    fn as_key_ref(&self) -> ShapeCacheKeyRef<'_> {
        *self
    }
}

impl PartialEq for ShapeCacheKeyRef<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.font_size_bits == other.font_size_bits
            && self.preserve == other.preserve
            && self.tspan_preserve == other.tspan_preserve
            && self.baseline == other.baseline
            && self.text == other.text
            && self.font_family == other.font_family
            && self.font_weight == other.font_weight
            && self.font_style == other.font_style
            && self.language == other.language
    }
}

impl Eq for ShapeCacheKeyRef<'_> {}

impl Hash for ShapeCacheKeyRef<'_> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.font_size_bits.hash(state);
        self.preserve.hash(state);
        self.tspan_preserve.hash(state);
        self.baseline.hash(state);
        self.text.hash(state);
        self.font_family.hash(state);
        self.font_weight.hash(state);
        self.font_style.hash(state);
        self.language.hash(state);
    }
}

impl PartialEq for ShapeCacheKey {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_key_ref() == other.as_key_ref()
    }
}

impl Eq for ShapeCacheKey {}

impl Hash for ShapeCacheKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_key_ref().hash(state);
    }
}

impl PartialEq for dyn ShapeCacheKeyView + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_key_ref() == other.as_key_ref()
    }
}

impl Eq for dyn ShapeCacheKeyView + '_ {}

impl Hash for dyn ShapeCacheKeyView + '_ {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_key_ref().hash(state);
    }
}

impl<'a> Borrow<dyn ShapeCacheKeyView + 'a> for ShapeCacheKey {
    #[inline]
    fn borrow(&self) -> &(dyn ShapeCacheKeyView + 'a) {
        self
    }
}

#[derive(Default)]
struct MeasurementState {
    // None records proven missing glyph coverage for the same complete probe and font context.
    cache: HashMap<ShapeCacheKey, Option<NativeMetrics>, FxBuildHasher>,
    cache_bytes: usize,
    measurements: usize,
    selected_faces: BTreeSet<String>,
}

#[derive(Clone, Copy, Default)]
struct NativeMetrics {
    advance: f64,
    width: f64,
    height: f64,
    x: f64,
    ink_x: f64,
    ink_right: f64,
    raw_y: f64,
}

struct ProbeSemantics {
    preserve: bool,
    tspan_preserve: bool,
    baseline: Option<TextMeasurementOperation>,
}

impl NativeFontContext {
    /// Sets the default BCP 47 language for native measurements and untagged SVG text.
    /// An empty string restores the platform preference. SVG `xml:lang` overrides
    /// this default when the renderer supports language-aware shaping.
    #[must_use]
    pub fn with_language(self, language: impl Into<String>) -> Self {
        let mut inner = self.operation_inner(&self.0.control);
        let language = language.into();
        inner.language = (!language.is_empty()).then_some(language);
        inner.update_policy_identity(self.strict_glyph_coverage());
        Self(Arc::new(inner))
    }

    /// Admits owned OpenType buffers in caller order without filesystem or system discovery.
    ///
    /// Files and buffers share byte validation, deduplication, face ceilings, and identity
    /// ordering. `max_files` counts buffers and `max_bytes` charges all input bytes before
    /// deduplication. Earlier equal family/style descriptors win. Malformed buffers report
    /// [`NativeFontError::Source`] with a synthetic `<memory-font-N>` diagnostic path.
    pub fn from_font_bytes(
        fonts: impl IntoIterator<Item = Vec<u8>>,
        limits: NativeFontLimits,
        control: &OperationControl,
    ) -> Result<Self, NativeFontError> {
        let catalog = catalog_builder(&limits)
            .build_with_sources(fonts, &checkpoint(control, OperationPhase::Admission))?;
        finish_catalog(catalog, limits, control)
    }

    /// Starts an independent operation scope with the selected glyph coverage policy.
    ///
    /// Strict contexts return an error instead of declining unsupported shaping requests.
    /// Native export (`merman-usvg 0.51.0`) checks visible positioned glyphs and omitted text
    /// under strict coverage rather than silently painting missing glyphs.
    /// Font bytes and selection order are shared; caches, counters, and failures are reset.
    /// Both [`Self::for_operation`] and [`Self::for_export`] preserve this policy.
    #[must_use]
    pub fn with_strict_glyph_coverage(self, enabled: bool) -> Self {
        let mut inner = self.operation_inner(&self.0.control);
        inner.strict_glyph_coverage = enabled;
        inner.state = RwLock::new(MeasurementState::default());
        inner.update_policy_identity(enabled);
        Self(Arc::new(inner))
    }

    /// Trims cached font bytes, open file descriptors, and native lookup caches under memory
    /// pressure while keeping the context usable for subsequent measurements and exports.
    ///
    /// When `aggressive` is `true`, clears the shaping measurement cache alongside all
    /// dynamically admitted fonttide caches and catalog caches.
    pub fn trim_caches(&self, aggressive: bool) {
        self.0.registry.trim_caches(aggressive);
        self.0.registry.catalog().trim_caches(aggressive);
        if aggressive && let Ok(mut state) = self.0.state.write() {
            state.cache.clear();
            state.cache_bytes = 0;
        }
    }

    pub(crate) fn strict_glyph_coverage(&self) -> bool {
        self.0.strict_glyph_coverage
    }

    #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
    pub(crate) fn uses_platform_discovery(&self) -> bool {
        self.0.registry.catalog().platform().is_some()
    }

    /// Names and indices within admitted font data selected by successful shaping probes.
    /// A standalone representation of a system collection face has data index zero.
    /// This does not describe deterministic fallback or other painting operations.
    pub fn selected_faces(&self) -> Vec<String> {
        self.0
            .state
            .read()
            .map(|state| state.selected_faces.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Compatibility alias for the formerly title-only backend.
    pub fn selected_title_faces(&self) -> Vec<String> {
        self.selected_faces()
    }

    /// Context policy and initially admitted bytes. Platform discovery can also
    /// contribute the default family name. Later snapshots aren't fingerprinted here.
    pub fn identity(&self) -> &str {
        &self.0.identity
    }

    pub fn face_count(&self) -> usize {
        if self.0.registry.catalog().scan_fingerprint().is_some() {
            self.0.registry.catalog().face_count()
        } else {
            self.0.registry.admitted_face_count()
        }
    }

    /// Configures `options` with this context's default font family and returns a
    /// [`usvg::FontResolver`] backed by this context for use in [`usvg::Resolvers`].
    /// Use [`crate::usvg::Options`] and [`crate::usvg::Resolvers`] to share parser types with
    /// this crate.
    pub fn apply_to_usvg_options(
        &self,
        options: &mut usvg::Options,
    ) -> Box<dyn usvg::FontResolver> {
        Box::new(self.usvg_resolver_controlled(options, &self.0.control))
    }

    #[cfg(all(test, not(target_family = "wasm")))]
    pub(crate) fn apply_to_usvg_options_controlled(
        &self,
        options: &mut usvg::Options,
        control: &OperationControl,
    ) -> Box<dyn usvg::FontResolver> {
        Box::new(self.usvg_resolver_controlled(options, control))
    }

    fn usvg_resolver_controlled(
        &self,
        options: &mut usvg::Options,
        control: &OperationControl,
    ) -> NativeUsvgResolver {
        options.font_family.clone_from(&self.0.default_family);
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        if self.uses_system_fonts() {
            return NativeUsvgResolver::Discovery(resolver::DiscoveryFontResolver::new(
                self.clone(),
                control.clone(),
                None,
            ));
        }
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        let _ = control;
        NativeUsvgResolver::Explicit(super::BrowserLikeFontResolver::new(
            Arc::clone(&self.0.database),
            Arc::clone(&self.0.selection),
            self.0.language.clone(),
        ))
    }

    /// Configures `options` and returns an observed font resolver for export.
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg",
        all(test, not(target_family = "wasm"))
    ))]
    pub(crate) fn apply_to_usvg_options_for_export(
        &self,
        options: &mut usvg::Options,
        control: &OperationControl,
    ) -> (Box<dyn usvg::FontResolver>, NativeExportFontObserver) {
        let observer = NativeExportFontObserver::new(&self.0.database);
        options.font_family.clone_from(&self.0.default_family);
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        if self.uses_system_fonts() {
            let font_resolver = resolver::DiscoveryFontResolver::new(
                self.clone(),
                control.clone(),
                Some(observer.clone()),
            );
            return (Box::new(font_resolver), observer);
        }
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        let _ = control;
        let font_resolver = NativeExportFontResolver {
            store: super::font_selection::FontKeyStore::new(Arc::clone(&self.0.database)),
            observer: observer.clone(),
            selection: Arc::clone(&self.0.selection),
            default_language: self.0.language.clone(),
        };
        (Box::new(font_resolver), observer)
    }

    /// Reuses font metadata without inheriting operation failures or measurement counts.
    pub fn for_operation(&self, control: &OperationControl) -> Self {
        Self(Arc::new(self.operation_inner(control)))
    }

    fn operation_inner(&self, control: &OperationControl) -> FontContextInner {
        FontContextInner {
            database: Arc::clone(&self.0.database),
            selection: Arc::clone(&self.0.selection),
            registry: self.0.registry.for_operation(),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            selection_gate: Mutex::new(()),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            installations: Mutex::default(),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            system_selection: self.0.system_selection.clone(),
            default_family: self.0.default_family.clone(),
            language: self.0.language.clone(),
            identity: self.0.identity.clone(),
            limits: self.0.limits.clone(),
            control: control.clone(),
            strict_glyph_coverage: self.0.strict_glyph_coverage,
            state: RwLock::new(MeasurementState::default()),
            fatal: OnceLock::new(),
        }
    }

    /// Returns whether this active context is bound to the exact same operation scope.
    pub fn shares_operation(&self, control: &OperationControl) -> bool {
        self.0.control.shares_scope(control)
    }

    /// Starts an independently controlled export while retaining already admitted font bytes.
    /// Source snapshots and their acquisition charges are preserved; later export failures do
    /// not poison the source context. Existing fatal font errors are replayed before forking.
    pub fn for_export(&self, control: &OperationControl) -> Result<Self, NativeFontError> {
        control.terminal_checkpoint_at(OperationPhase::Export)?;
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        let _selection = self.lock_selection()?;
        let check_source = fonttide::CheckpointFn::new(|_| {
            if let Some(error) = self.0.fatal.get() {
                return Err(fonttide::Abort::Host(Box::new(Self::replay_failure(
                    control, true, error,
                ))));
            }
            control
                .terminal_checkpoint_at(OperationPhase::Export)
                .map_err(|error| fonttide::Abort::Host(Box::new(error)))
        });
        let registry = self.0.registry.fork_snapshot_with(&check_source)?;
        let context = Self(Arc::new(FontContextInner {
            database: Arc::clone(&self.0.database),
            selection: Arc::clone(&self.0.selection),
            registry,
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            selection_gate: Mutex::new(()),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            installations: Mutex::new(
                self.0
                    .installations
                    .lock()
                    .map_err(|_| face::poisoned())?
                    .clone(),
            ),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            system_selection: self.0.system_selection.clone(),
            default_family: self.0.default_family.clone(),
            language: self.0.language.clone(),
            identity: self.0.identity.clone(),
            limits: self.0.limits.clone(),
            control: control.clone(),
            strict_glyph_coverage: self.0.strict_glyph_coverage,
            state: RwLock::new(MeasurementState::default()),
            fatal: OnceLock::new(),
        }));
        control.terminal_checkpoint_at(OperationPhase::Export)?;
        Ok(context)
    }

    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    fn lock_selection(&self) -> Result<std::sync::MutexGuard<'_, ()>, NativeFontError> {
        self.0.selection_gate.lock().map_err(|_| {
            NativeFontError::Measurement("font selection state is poisoned".to_owned())
        })
    }

    /// Whether the explicitly authorized font set includes host-system discovery.
    pub fn uses_system_fonts(&self) -> bool {
        #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
        if self.uses_platform_discovery() {
            return true;
        }
        self.0.registry.catalog().scan_fingerprint().is_some()
    }

    /// Font bytes retained by the context, excluding temporary discovery buffers.
    pub fn resident_font_bytes(&self) -> usize {
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        {
            self.0.registry.resident_font_bytes()
        }
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        {
            binary_bytes(self.0.database.as_ref())
        }
    }

    /// Replay this context's fatal outcome at every fallible rendering/export boundary.
    pub fn check(&self) -> Result<(), NativeFontError> {
        if let Some(error) = self.0.fatal.get() {
            return Err(error.clone());
        }
        self.0
            .control
            .terminal_checkpoint_at(OperationPhase::Layout)?;
        Ok(())
    }
}

impl Eq for NativeFontContext {}

impl FontContextInner {
    fn update_policy_identity(&mut self, strict: bool) {
        // Acquisition produces a hex digest. Mode-specific policy is appended after it.
        if let Some(end) = self.identity.find('/') {
            self.identity.truncate(end);
        }
        if let Some(language) = &self.language {
            use std::fmt::Write;
            self.identity.push_str("/font-language-v1=");
            for byte in Sha256::digest(language.as_bytes()) {
                let _ = write!(self.identity, "{byte:02x}");
            }
        }
        if strict {
            self.identity.push_str("/strict-glyph-coverage-v1");
        }
    }
}

enum NativeUsvgResolver {
    Explicit(super::BrowserLikeFontResolver),
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    Discovery(resolver::DiscoveryFontResolver),
}

impl NativeUsvgResolver {
    fn face_label(&self, key: usvg::FontKey) -> Option<String> {
        match self {
            Self::Explicit(resolver) => resolver.face_label(key),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.face_label(key),
        }
    }
}

impl usvg::FontResolver for NativeUsvgResolver {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        match self {
            Self::Explicit(resolver) => resolver.select_font(font),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.select_font(font),
        }
    }

    fn select_fallback(
        &self,
        c: char,
        font: &usvg::Font,
        used: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        match self {
            Self::Explicit(resolver) => resolver.select_fallback(c, font, used),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.select_fallback(c, font, used),
        }
    }

    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        match self {
            Self::Explicit(resolver) => resolver.load(key),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.load(key),
        }
    }

    fn default_language(&self) -> Option<&str> {
        match self {
            Self::Explicit(resolver) => resolver.default_language(),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.default_language(),
        }
    }

    fn select_font_instance(&self, font: &usvg::Font) -> Option<usvg::FontInstance> {
        match self {
            Self::Explicit(resolver) => resolver.select_font_instance(font),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.select_font_instance(font),
        }
    }

    fn select_cluster_fallback(
        &self,
        font: &usvg::Font,
        text: &str,
        language: Option<&str>,
        rtl: bool,
        used: &[usvg::FontInstance],
    ) -> Option<usvg::FontInstance> {
        match self {
            Self::Explicit(resolver) => {
                resolver.select_cluster_fallback(font, text, language, rtl, used)
            }
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => {
                resolver.select_cluster_fallback(font, text, language, rtl, used)
            }
        }
    }

    fn uses_cluster_fallback(&self) -> bool {
        match self {
            Self::Explicit(resolver) => resolver.uses_cluster_fallback(),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            Self::Discovery(resolver) => resolver.uses_cluster_fallback(),
        }
    }
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(test, not(target_family = "wasm"))
))]
struct NativeExportFontResolver {
    store: super::font_selection::FontKeyStore,
    observer: NativeExportFontObserver,
    selection: Arc<FontSelectionPolicy>,
    default_language: Option<String>,
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    all(test, not(target_family = "wasm"))
))]
impl usvg::FontResolver for NativeExportFontResolver {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        let db = self.store.database();
        if let Some(id) = self.selection.requested(font, db) {
            return self.store.key_of(id);
        }
        let selected = self.selection.fallback(font, db);
        if selected.is_some() {
            self.observer.mark_family_fallback();
        }
        selected.and_then(|id| self.store.key_of(id))
    }

    fn select_fallback(
        &self,
        character: char,
        _font: &usvg::Font,
        used: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        let excluded: Vec<_> = used.iter().filter_map(|&key| self.store.id(key)).collect();
        let selected = self
            .selection
            .glyph_fallback(character, &excluded, self.store.database());
        if selected.is_some() {
            self.observer.mark_glyph_fallback();
        }
        selected.and_then(|id| self.store.key_of(id))
    }

    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        self.store.load(key)
    }

    fn default_language(&self) -> Option<&str> {
        self.default_language.as_deref()
    }
}

fn catalog_builder(limits: &NativeFontLimits) -> CatalogBuilder {
    let mut builder = Catalog::builder()
        .with_primary_names()
        .with_explicit_cmap_preflight(false)
        .with_limits(FontLimits {
            max_files: limits.max_files,
            max_bytes: limits.max_bytes,
            max_faces: limits.max_faces,
            max_directory_entries: limits.max_directory_entries,
            max_directory_depth: limits.max_directory_depth,
            max_cache_entries: limits.max_cache_entries,
            max_cache_bytes: limits.max_cache_bytes,
            max_selection_entries: limits.max_selection_entries,
            max_selection_bytes: limits.max_selection_bytes,
            max_system_files: limits.max_system_files,
            max_system_scan_bytes: limits.max_system_scan_bytes,
            max_single_source_bytes: limits.max_single_source_bytes,
            max_system_faces: limits.max_system_faces,
            max_system_cmap_bytes: limits.max_system_cmap_bytes,
            max_system_cmap_table_bytes: limits.max_system_cmap_table_bytes,
            // Merman applies its own label and selection limits.
            max_query_bytes: usize::MAX,
            max_metadata_bytes: usize::MAX,
            ..FontLimits::default()
        });
    if cfg!(all(feature = "system-fonts", not(target_family = "wasm"))) {
        builder = builder.with_retained_memory_sources();
    }
    builder
}

fn finish_catalog(
    catalog: Catalog,
    limits: NativeFontLimits,
    control: &OperationControl,
) -> Result<NativeFontContext, NativeFontError> {
    let admission = checkpoint(control, OperationPhase::Admission);
    let mut database = Arc::new(usvg::fontdb::Database::new());
    let mut selection = FontSelectionPolicy::default();
    let mut hash = Sha256::new();
    face::install_initial(
        catalog.initial_faces(),
        Arc::make_mut(&mut database),
        &mut selection,
        &admission,
    )?;
    for font in catalog.initial_faces() {
        hash.update(font.content_digest());
        hash.update(font.face_index().to_be_bytes());
    }
    selection.configure_generics(Arc::make_mut(&mut database));
    let default_family = database
        .faces()
        .next()
        .map(|_| selection.default_family(&database).unwrap_or_default());
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    let system_selection = catalog
        .scan_fingerprint()
        .map(|_| system::SystemSelection::new(&catalog, &database));
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    let default_family = if let Some(system) = &system_selection {
        (catalog.face_count() != 0).then(|| system.default_family(&catalog).unwrap_or_default())
    } else {
        default_family
    };
    #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
    let default_family = match (default_family, catalog.platform()) {
        (None, Some(platform)) => {
            let family = platform
                .default_family(&admission)?
                .ok_or(NativeFontError::EmptyFontSet)?;
            hash.update(b"platform-default-family\0");
            hash.update(family.as_bytes());
            // An empty default arrives as Named("") and uses implicit platform matching.
            Some(String::new())
        }
        (name, _) => name,
    };
    let default_family = default_family.ok_or(NativeFontError::EmptyFontSet)?;
    hash.update(b"merman-native-text-v3/usvg-0.47/resolver-v3");
    #[cfg(all(feature = "platform-font-query", not(target_family = "wasm")))]
    if catalog.platform().is_some() {
        hash.update(b"\0platform-query/native/v7");
    }
    if let Some(digest) = catalog.scan_fingerprint() {
        hash.update(digest);
    }
    let identity = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    control.terminal_checkpoint_at(OperationPhase::Admission)?;
    Ok(NativeFontContext(Arc::new(FontContextInner {
        database,
        selection: Arc::new(selection),
        registry: FontRegistry::new(catalog),
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        selection_gate: Mutex::new(()),
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        installations: Mutex::default(),
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        system_selection: system_selection.map(Arc::new),
        default_family,
        language: None,
        identity,
        limits,
        control: control.clone(),
        strict_glyph_coverage: false,
        state: RwLock::new(MeasurementState::default()),
        fatal: OnceLock::new(),
    })))
}

#[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
fn binary_bytes(database: &usvg::fontdb::Database) -> usize {
    let mut sources = BTreeSet::new();
    database
        .faces()
        .filter_map(|face| match &face.source {
            usvg::fontdb::Source::Binary(data) => {
                let key = Arc::as_ptr(data) as *const () as usize;
                sources.insert(key).then(|| data.as_ref().as_ref().len())
            }
            #[allow(unreachable_patterns)]
            _ => None,
        })
        .sum()
}

impl HostTextMeasurer for NativeFontContext {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        self.measure_with_control(request, &self.0.control)
    }

    fn measure_with_control(
        &self,
        request: HostTextMeasurementRequest<'_>,
        control: &OperationControl,
    ) -> HostMeasurementResult {
        match self.measure_operation(request, control) {
            Ok(result) => Ok(Some(result)),
            Err(NativeFontError::MissingGlyphCoverage) if !self.strict_glyph_coverage() => Ok(None),
            Err(error) => {
                let error = self.record_failure(control, false, error);
                Err(HostTextMeasurementError::new(error.to_string()))
            }
        }
    }
}

impl NativeFontContext {
    fn record_failure(
        &self,
        control: &OperationControl,
        exporting: bool,
        error: NativeFontError,
    ) -> NativeFontError {
        let mut recorded_here = false;
        let error = self.0.fatal.get_or_init(|| {
            recorded_here = true;
            Self::replay_failure(control, exporting, &error)
        });
        if recorded_here {
            error.clone()
        } else {
            Self::replay_failure(control, exporting, error)
        }
    }

    fn replay_failure(
        control: &OperationControl,
        exporting: bool,
        error: &NativeFontError,
    ) -> NativeFontError {
        let phase = if exporting {
            OperationPhase::Export
        } else {
            OperationPhase::Layout
        };
        let current_terminal = control.terminal_checkpoint_at(phase).err();
        let Some((id, actual, maximum)) = error.resource_limit() else {
            return current_terminal.map_or_else(|| error.clone(), NativeFontError::Operation);
        };
        let (resource_phase, provenance) = if exporting {
            (
                "native-font-export",
                OperationResourceProvenance::new(OperationResourceDomain::Export, None, []),
            )
        } else {
            (
                "native-font-measurement",
                OperationResourceProvenance::new(
                    OperationResourceDomain::Render,
                    None,
                    [OperationResourceOverride { id, value: maximum }],
                ),
            )
        };
        let event = OperationResourceLimitExceeded {
            id,
            phase,
            resource_phase,
            limit: maximum,
            consumed: 0,
            requested: actual,
            provenance,
        };
        let terminal =
            current_terminal.unwrap_or_else(|| control.terminate_resource_limit(event.clone()));
        if terminal == OperationLedgerError::ResourceLimitExceeded(event) {
            error.clone()
        } else {
            NativeFontError::Operation(terminal)
        }
    }

    fn measure_operation(
        &self,
        request: HostTextMeasurementRequest<'_>,
        control: &OperationControl,
    ) -> Result<HostTextMeasurement, NativeFontError> {
        use TextMeasurementOperation as Op;
        self.checkpoint(control)?;
        let style = request.style;
        self.check_label(request.text, style)?;
        if !(style.font_size.is_finite() && style.font_size >= 0.0) {
            return Err(NativeFontError::MissingGlyphCoverage);
        }
        let result = match request.operation {
            Op::Measure | Op::Wrapped | Op::WrappedWithRawWidth => {
                let (mut layout, line_metrics) = try_measure_wrapped_text_with_line_metrics(
                    request.text,
                    style,
                    request.max_width,
                    request.wrap_mode,
                    |line, style| {
                        let metrics = self.shape_with_space(
                            line,
                            style,
                            control,
                            request.wrap_mode == WrapMode::HtmlLike,
                        )?;
                        Ok::<_, NativeFontError>((metrics.advance, metrics))
                    },
                )?;
                layout.metrics.height = match request.wrap_mode {
                    WrapMode::HtmlLike => layout.metrics.line_count as f64 * style.font_size * 1.5,
                    WrapMode::SvgLike | WrapMode::SvgLikeSingleRun => {
                        // Mermaid emits one outer tspan per row. Use the emitted rows' actual
                        // font bbox height; subsequent row baselines advance by dy=1.1em.
                        let mut top = f64::INFINITY;
                        let mut bottom = f64::NEG_INFINITY;
                        for (index, metrics) in line_metrics.iter().enumerate() {
                            if metrics.height > 0.0 {
                                let baseline = index as f64 * style.font_size * 1.1;
                                top = top.min(baseline + metrics.raw_y);
                                bottom = bottom.max(baseline + metrics.raw_y + metrics.height);
                            }
                        }
                        if top.is_finite() {
                            (bottom - top).max(0.0)
                        } else {
                            0.0
                        }
                    }
                };
                if request.operation == Op::WrappedWithRawWidth {
                    HostTextMeasurement::WrappedWithRawWidth {
                        metrics: layout.metrics,
                        raw_width: layout.raw_width,
                    }
                } else {
                    HostTextMeasurement::Metrics(layout.metrics)
                }
            }
            operation => {
                // drawSimpleText replaces explicit HTML breaks before creating its tspan.
                let simple_text;
                let text = if matches!(
                    operation,
                    Op::SimpleBBoxWidth | Op::SimpleBBoxHeight | Op::MermaidCalculateTextDimensions
                ) {
                    simple_text = split_html_br_lines(request.text).join(" ");
                    simple_text.as_str()
                } else {
                    request.text
                };
                let baseline = matches!(
                    operation,
                    Op::CreateTextBBoxYOffset
                        | Op::CreateTextMiddleBBoxYOffset
                        | Op::RawMiddleBBoxYOffset
                        | Op::RawHangingBBoxYOffset
                )
                .then_some(operation);
                let metrics = self.shape_probe(
                    text,
                    style,
                    control,
                    operation == Op::CanvasMeasureTextWidth
                        || request.wrap_mode == WrapMode::HtmlLike,
                    matches!(operation, Op::TspanBBoxWidth | Op::TspanBBoxHeight)
                        && request.wrap_mode == WrapMode::HtmlLike,
                    baseline,
                )?;
                match operation {
                    Op::ComputedLength | Op::CanvasMeasureTextWidth => {
                        HostTextMeasurement::Length(metrics.advance)
                    }
                    Op::BBoxX | Op::BBoxXWithAsciiOverhang | Op::TitleBBoxX => {
                        let half = metrics.advance / 2.0;
                        let (x, right) = if operation == Op::BBoxX {
                            (metrics.x, metrics.x + metrics.width)
                        } else {
                            (
                                metrics.x.min(metrics.ink_x),
                                (metrics.x + metrics.width).max(metrics.ink_right),
                            )
                        };
                        HostTextMeasurement::HorizontalExtents {
                            left: (half - x).max(0.0),
                            right: (right - half).max(0.0),
                        }
                    }
                    Op::SimpleBBoxWidth
                    | Op::RawBBoxWidth
                    | Op::TspanBBoxWidth
                    | Op::WrapProbeBBoxWidth
                    | Op::BoundingClientRectWidth => HostTextMeasurement::Length(metrics.width),
                    Op::HtmlLineHeight => {
                        // Empty or collapsed whitespace does not create an HTML inline line box.
                        let empty = request
                            .text
                            .chars()
                            .filter(|&ch| is_xml_probe_char(ch))
                            .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r'));
                        HostTextMeasurement::Length(if empty { 0.0 } else { style.font_size * 1.5 })
                    }
                    Op::SimpleBBoxHeight | Op::RawBBoxHeight | Op::TspanBBoxHeight => {
                        HostTextMeasurement::Length(metrics.height)
                    }
                    Op::CreateTextBBoxYOffset
                    | Op::CreateTextMiddleBBoxYOffset
                    | Op::RawBBoxYOffset
                    | Op::RawMiddleBBoxYOffset
                    | Op::RawHangingBBoxYOffset => HostTextMeasurement::Length(metrics.raw_y),
                    Op::MermaidCalculateTextDimensions => {
                        HostTextMeasurement::Metrics(merman_render::text::TextMetrics {
                            width: metrics.width,
                            height: metrics.height,
                            line_count: 1,
                        })
                    }
                    Op::Measure | Op::Wrapped | Op::WrappedWithRawWidth => unreachable!(),
                }
            }
        };
        self.checkpoint(control)?;
        Ok(result)
    }

    fn checkpoint(&self, control: &OperationControl) -> Result<(), NativeFontError> {
        control.terminal_checkpoint_at(OperationPhase::Layout)?;
        self.check()
    }

    #[cfg(test)]
    fn shape_line(
        &self,
        text: &str,
        style: &TextStyle,
        control: &OperationControl,
    ) -> Result<NativeMetrics, NativeFontError> {
        self.shape_with_space(text, style, control, true)
    }

    fn shape_with_space(
        &self,
        text: &str,
        style: &TextStyle,
        control: &OperationControl,
        preserve: bool,
    ) -> Result<NativeMetrics, NativeFontError> {
        self.shape_probe(text, style, control, preserve, false, None)
    }

    fn shape_probe(
        &self,
        text: &str,
        style: &TextStyle,
        control: &OperationControl,
        preserve: bool,
        tspan_preserve: bool,
        baseline: Option<TextMeasurementOperation>,
    ) -> Result<NativeMetrics, NativeFontError> {
        self.checkpoint(control)?;
        // Measure the original byte count before dropping scalars XML cannot serialize.
        self.check_label(text, style)?;
        let normalized_text = xml_safe_probe_text(text);
        let text = normalized_text.as_ref();
        // A zero font or a row of non-painting scalars needs no shaping probe. Keep joiners,
        // variation selectors and bidi controls in mixed text, where they affect shaping.
        if style.font_size == 0.0
            || text.chars().all(|ch| {
                is_zero_width_probe_char(ch)
                    || (!preserve && matches!(ch, ' ' | '\t' | '\r' | '\n'))
            })
        {
            return Ok(NativeMetrics::default());
        }
        let key_ref = ShapeCacheKeyRef {
            text,
            preserve,
            tspan_preserve,
            baseline,
            font_family: style.font_family.as_deref(),
            font_size_bits: style.font_size.to_bits(),
            font_weight: style.font_weight.as_deref(),
            font_style: style.font_style.as_deref(),
            language: self.0.language.as_deref(),
        };
        let lookup: &dyn ShapeCacheKeyView = &key_ref;
        {
            let state = self.0.state.read().map_err(|_| {
                NativeFontError::Measurement("measurement state is poisoned".to_owned())
            })?;
            self.checkpoint(control)?;
            if let Some(&metrics) = state.cache.get(lookup) {
                return metrics.ok_or(NativeFontError::MissingGlyphCoverage);
            }
        }
        {
            let mut state = self.0.state.write().map_err(|_| {
                NativeFontError::Measurement("measurement state is poisoned".to_owned())
            })?;
            self.checkpoint(control)?;
            if let Some(&metrics) = state.cache.get(lookup) {
                return metrics.ok_or(NativeFontError::MissingGlyphCoverage);
            }
            state.measurements = state.measurements.saturating_add(1);
            check_limit(
                "measurements",
                state.measurements,
                self.0.limits.max_measurements,
            )?;
        }
        let result = self.shape_uncached(
            text,
            style,
            control,
            ProbeSemantics {
                preserve,
                tspan_preserve,
                baseline,
            },
        );
        let (result, selected_faces, cacheable) = match result {
            Ok((metrics, faces)) => (Ok(metrics), faces, Some(Some(metrics))),
            Err(NativeFontError::MissingGlyphCoverage) => (
                Err(NativeFontError::MissingGlyphCoverage),
                Vec::new(),
                Some(None),
            ),
            Err(error) => (Err(error), Vec::new(), None),
        };
        if !selected_faces.is_empty() || cacheable.is_some() {
            let mut state = self.0.state.write().map_err(|_| {
                NativeFontError::Measurement("measurement state is poisoned".to_owned())
            })?;
            state.selected_faces.extend(selected_faces);
            if let Some(metrics) = cacheable
                && !state.cache.contains_key(lookup)
            {
                let bytes = key_ref
                    .retained_bytes()
                    .saturating_add(std::mem::size_of::<Option<NativeMetrics>>());
                if state.cache.len() < self.0.limits.max_cache_entries
                    && bytes
                        <= self
                            .0
                            .limits
                            .max_cache_bytes
                            .saturating_sub(state.cache_bytes)
                {
                    state.cache_bytes += bytes;
                    state.cache.insert(key_ref.to_owned_key(), metrics);
                }
            }
        }
        result
    }

    fn check_label(&self, text: &str, style: &TextStyle) -> Result<(), NativeFontError> {
        let label_bytes = text
            .len()
            .saturating_add(style.font_family.as_deref().map_or(0, str::len))
            .saturating_add(style.font_weight.as_deref().map_or(0, str::len))
            .saturating_add(style.font_style.as_deref().map_or(0, str::len))
            .saturating_add(self.0.language.as_deref().map_or(0, str::len));
        check_limit("label-bytes", label_bytes, self.0.limits.max_label_bytes)?;
        Ok(())
    }

    fn shape_uncached(
        &self,
        text: &str,
        style: &TextStyle,
        control: &OperationControl,
        semantics: ProbeSemantics,
    ) -> Result<(NativeMetrics, Vec<String>), NativeFontError> {
        let ProbeSemantics {
            preserve,
            tspan_preserve,
            baseline,
        } = semantics;
        let whitespace_only = text
            .chars()
            .all(|ch| ch.is_whitespace() || is_zero_width_probe_char(ch));
        // usvg prunes text with neither outlines nor decorations. Retain whitespace probes
        // with a decoration; their metric bbox and shaped advance are unaffected.
        let decoration = if whitespace_only { "underline" } else { "none" };
        let space = if preserve && !tspan_preserve {
            "preserve"
        } else {
            "default"
        };
        let escaped = escape_xml(text);
        let payload = if tspan_preserve {
            format!(r#"<tspan xml:space="preserve">{escaped}</tspan>"#)
        } else {
            escaped
        };
        use TextMeasurementOperation as Op;
        let nodes = match baseline {
            None => format!(r#"<text id="start" x="0" y="0" text-anchor="start">{payload}</text>"#),
            Some(Op::CreateTextBBoxYOffset) => format!(
                r#"<text id="start" x="0" y="-10.1"><tspan y="-0.1em" dy="1.1em">{payload}</tspan></text>"#
            ),
            Some(Op::CreateTextMiddleBBoxYOffset) => format!(
                r#"<text id="start" x="0" y="-10.1" dominant-baseline="middle"><tspan y="-0.1em" dy="1.1em">{payload}</tspan></text>"#
            ),
            Some(Op::RawMiddleBBoxYOffset) => format!(
                r#"<text id="start" x="0" y="0" dominant-baseline="middle">{payload}</text>"#
            ),
            Some(Op::RawHangingBBoxYOffset) => format!(
                r#"<text id="start" x="0" y="0" dominant-baseline="hanging">{payload}</text>"#
            ),
            Some(_) => {
                return Err(NativeFontError::Measurement(
                    "invalid baseline probe operation".to_owned(),
                ));
            }
        };
        let weight = style
            .font_weight
            .as_deref()
            .map_or_else(String::new, |weight| {
                format!(r#" font-weight="{}""#, escape_xml(weight))
            });
        let slant = style
            .font_style
            .as_deref()
            .map_or_else(String::new, |style| {
                format!(r#" font-style="{}""#, escape_xml(style))
            });
        let svg = |nodes: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><g font-family="{}" font-size="{}"{weight}{slant} xml:space="{space}" text-decoration="{decoration}">{nodes}</g></svg>"#,
                escape_xml(
                    style
                        .font_family
                        .as_deref()
                        .unwrap_or(&self.0.default_family)
                ),
                style.font_size,
            )
        };
        let mut options = usvg::Options::default();
        let font_resolver = self.usvg_resolver_controlled(&mut options, control);
        let resolvers = usvg::Resolvers {
            font: &font_resolver,
            ..Default::default()
        };
        let (tree, end_x) = parse_text_probe(
            svg,
            &nodes,
            baseline.is_none().then_some(payload.as_str()),
            &options,
            &resolvers,
        )
        .map_err(|error| NativeFontError::Measurement(error.to_string()))?;
        if let Some(error) = self.0.fatal.get() {
            return Err(error.clone());
        }
        self.checkpoint(control)?;
        let Some(usvg::Node::Text(start)) = tree.node_by_id("start") else {
            return Err(NativeFontError::MissingGlyphCoverage);
        };
        if start
            .layouted()
            .iter()
            .flat_map(|span| &span.positioned_glyphs)
            .any(|glyph| glyph.id.0 == 0)
        {
            // Native glyph coverage is incomplete; the report records this operation's fallback.
            return Err(NativeFontError::MissingGlyphCoverage);
        }
        let mut selected_faces = Vec::new();
        for glyph in start
            .layouted()
            .iter()
            .flat_map(|span| &span.positioned_glyphs)
        {
            if let Some(label) = font_resolver.face_label(glyph.font) {
                selected_faces.push(label);
            }
        }
        let metric = start.bounding_box();
        let ink = if whitespace_only {
            metric
        } else {
            start
                .flattened()
                .bounding_box()
                .ok_or(NativeFontError::MissingGlyphCoverage)?
        };
        let advance = if baseline.is_none() {
            let end_x = end_x.ok_or_else(|| {
                NativeFontError::Measurement("missing end-anchor probe".to_owned())
            })?;
            f64::from(metric.x() - end_x).abs()
        } else {
            0.0
        };
        // usvg applies text anchors to the shaped cluster advance, including kerning and fallback.
        let metrics = NativeMetrics {
            advance,
            width: f64::from(metric.width()),
            height: f64::from(metric.height()),
            x: f64::from(metric.x()),
            ink_x: f64::from(ink.x()),
            ink_right: f64::from(ink.right()),
            raw_y: f64::from(metric.y()),
        };
        if ![
            metrics.advance,
            metrics.width,
            metrics.height,
            metrics.x,
            metrics.ink_x,
            metrics.ink_right,
            metrics.raw_y,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Err(NativeFontError::Measurement(
                "non-finite native text metrics".to_owned(),
            ));
        }
        self.checkpoint(control)?;
        Ok((metrics, selected_faces))
    }
}

type AnchorProbe = (usvg::Tree, Option<f32>);

fn parse_text_probe(
    svg: impl Fn(&str) -> String,
    start: &str,
    anchor_payload: Option<&str>,
    options: &usvg::Options,
    resolvers: &usvg::Resolvers<'_>,
) -> Result<AnchorProbe, usvg::Error> {
    let Some(payload) = anchor_payload else {
        return usvg::Tree::from_str(&svg(start), options, resolvers).map(|tree| (tree, None));
    };
    if let Some(probe) =
        usvg::Tree::try_from_str_with_text_anchor_probe(|| svg(start), options, resolvers, "start")?
    {
        return Ok(probe);
    }

    let nodes = format!(r#"{start}<text id="end" x="0" y="0" text-anchor="end">{payload}</text>"#);
    let tree = usvg::Tree::from_str(&svg(&nodes), options, resolvers)?;
    let end_x = match tree.node_by_id("end") {
        Some(usvg::Node::Text(end)) => Some(end.bounding_box().x()),
        _ => None,
    };
    Ok((tree, end_x))
}

fn xml_safe_probe_text(value: &str) -> Cow<'_, str> {
    let Some(index) = value.find(|ch| !is_xml_probe_char(ch)) else {
        return Cow::Borrowed(value);
    };
    let mut normalized = String::with_capacity(value.len());
    normalized.push_str(&value[..index]);
    normalized.extend(value[index..].chars().filter(|&ch| is_xml_probe_char(ch)));
    Cow::Owned(normalized)
}

fn is_xml_probe_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}

fn is_zero_width_probe_char(ch: char) -> bool {
    // Controls and default-ignorable formatting scalars. Spacing fillers and combining
    // marks that can paint on their own still go through native shaping.
    matches!(
        ch,
        '\u{7f}'..='\u{9f}' | '\u{ad}' | '\u{34f}' | '\u{61c}'
            | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{fff0}'..='\u{fff8}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn escape_xml(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars().filter(|&ch| is_xml_probe_char(ch)) {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests;
