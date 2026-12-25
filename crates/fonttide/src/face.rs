//! Font metadata, immutable bytes, and physical and instance identities.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::budget::{ResourceKind, check_limit};
use crate::control::{Checkpoint, Stage};
use crate::coverage;
use crate::error::Error;

pub use crate::coverage::FontClassification;

/// SHA-256 digest of the complete SFNT or collection bytes.
pub type ContentDigest = [u8; 32];

/// An OpenType weight class, also used for CSS-style matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontWeight(pub u16);

impl FontWeight {
    pub const NORMAL: Self = Self(400);
    pub const MEDIUM: Self = Self(500);
    pub const BOLD: Self = Self(700);
}

impl Default for FontWeight {
    fn default() -> Self {
        Self::NORMAL
    }
}

/// OpenType width classes from ultra-condensed to ultra-expanded.
#[repr(u16)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FontStretch {
    UltraCondensed = 1,
    ExtraCondensed,
    Condensed,
    SemiCondensed,
    #[default]
    Normal,
    SemiExpanded,
    Expanded,
    ExtraExpanded,
    UltraExpanded,
}

impl FontStretch {
    pub const fn to_number(self) -> u16 {
        self as u16
    }

    /// Width in percent of the normal width, as defined by CSS Fonts.
    pub const fn percentage(self) -> f32 {
        [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0][self as usize - 1]
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// Compact bitmask recording which OpenType color font tables a physical face exposes in
/// its SFNT table directory (populated from table tags only, without reading color payloads).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ColorTableFlags(u8);

impl ColorTableFlags {
    pub const NONE: Self = Self(0);
    pub const COLR: Self = Self(1 << 0);
    pub const CPAL: Self = Self(1 << 1);
    pub const SBIX: Self = Self(1 << 2);
    pub const CBDT: Self = Self(1 << 3);
    pub const SVG: Self = Self(1 << 4);

    /// Creates flags from raw bit representation, truncating unknown bits.
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & 0x1F)
    }

    /// Returns the raw bitmask value.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` when no color font tables are present.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` when every flag in `other` is set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns the union of two flag sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Maps a single 4-byte OpenType table tag to its corresponding color flag.
    pub const fn from_tag(tag: [u8; 4]) -> Self {
        match &tag {
            b"COLR" => Self::COLR,
            b"CPAL" => Self::CPAL,
            b"sbix" => Self::SBIX,
            b"CBDT" => Self::CBDT,
            b"SVG " => Self::SVG,
            _ => Self::NONE,
        }
    }

    /// Collects color flags from an iterator of 4-byte OpenType table directory tags.
    pub fn from_table_tags(tags: impl IntoIterator<Item = [u8; 4]>) -> Self {
        let mut flags = Self::NONE;
        for tag in tags {
            flags = flags.union(Self::from_tag(tag));
        }
        flags
    }

    /// Returns `true` when the face exposes any usable OpenType color glyph format
    /// (`COLR`+`CPAL`, `sbix`, `CBDT`, or `SVG `).
    pub const fn is_color(self) -> bool {
        self.is_vector_color() || self.is_bitmap_color()
    }

    /// Returns `true` when the face exposes bitmap color glyph tables (`sbix` or `CBDT`).
    pub const fn is_bitmap_color(self) -> bool {
        self.contains(Self::SBIX) || self.contains(Self::CBDT)
    }

    /// Returns `true` when the face exposes scalable vector color tables (`COLR`+`CPAL` or `SVG `).
    pub const fn is_vector_color(self) -> bool {
        (self.contains(Self::COLR) && self.contains(Self::CPAL)) || self.contains(Self::SVG)
    }

    #[cfg(any(
        all(feature = "system-scan", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "android"
            )
        )
    ))]
    pub(crate) fn from_raw_directory(dir: &[u8]) -> Self {
        let mut flags = Self::NONE;
        for entry in dir.as_chunks::<16>().0 {
            flags = flags.union(Self::from_tag([entry[0], entry[1], entry[2], entry[3]]));
        }
        flags
    }

    pub(crate) fn from_raw_face(raw: &crate::sfnt::RawFace<'_>) -> Self {
        Self::from_table_tags(
            raw.table_records()
                .iter()
                .map(|record| record.tag().to_be_bytes()),
        )
    }
}

impl std::ops::BitOr for ColorTableFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl std::ops::BitOrAssign for ColorTableFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

/// Synthetic styling hints indicating whether the renderer should emulate bold or oblique
/// presentation when a matched face cannot satisfy the requested style natively.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SyntheticStyle {
    /// `true` when requested weight is bold (`>= 600`) and exceeds the face's effective weight
    /// by at least `150` units without an eligible `wght` axis reaching it.
    pub bold: bool,
    /// `true` when italic or oblique was requested on an upright face without an active or
    /// capable `ital` / `slnt` variation axis.
    pub oblique: bool,
}

impl SyntheticStyle {
    /// Returns `true` when no synthetic bold or oblique emulation is needed.
    pub const fn is_empty(self) -> bool {
        !self.bold && !self.oblique
    }
}

/// A design-space coordinate for an OpenType variation axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variation {
    pub tag: [u8; 4],
    pub value: f32,
}

impl Variation {
    pub const fn new(tag: [u8; 4], value: f32) -> Self {
        Self { tag, value }
    }
}

/// An OpenType `fvar` variation axis tag and design-space range.
#[derive(Debug, Clone, Copy)]
pub struct VariationAxis {
    pub tag: [u8; 4],
    pub min_value: f32,
    pub default_value: f32,
    pub max_value: f32,
}

impl VariationAxis {
    pub const fn new(tag: [u8; 4], min_value: f32, default_value: f32, max_value: f32) -> Self {
        Self {
            tag,
            min_value,
            default_value,
            max_value,
        }
    }

    /// Clamps `value` into this axis's `[min_value, max_value]` design-space range.
    pub fn clamp(self, value: f32) -> f32 {
        let (lo, hi) = self.ordered_bounds();
        value.clamp(lo, hi)
    }

    /// Returns `true` when `value` lies within `[min_value, max_value]`.
    pub fn contains(self, value: f32) -> bool {
        let (lo, hi) = self.ordered_bounds();
        value >= lo && value <= hi
    }

    fn ordered_bounds(self) -> (f32, f32) {
        if self.min_value <= self.max_value {
            (self.min_value, self.max_value)
        } else {
            (self.max_value, self.min_value)
        }
    }

    pub(crate) fn canonical_key(self) -> ([u8; 4], u32, u32, u32) {
        (
            self.tag,
            canonical_f32_bits(self.min_value),
            canonical_f32_bits(self.default_value),
            canonical_f32_bits(self.max_value),
        )
    }
}

fn canonical_f32_bits(value: f32) -> u32 {
    if value.is_nan() {
        f32::NAN.to_bits()
    } else if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

impl PartialEq for VariationAxis {
    fn eq(&self, other: &Self) -> bool {
        self.canonical_key() == other.canonical_key()
    }
}

impl Eq for VariationAxis {}

impl std::hash::Hash for VariationAxis {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.canonical_key().hash(state);
    }
}

/// The name record from which a localized family was obtained.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FamilyNameKind {
    Typographic,
    Legacy,
    WeightStretchStyle,
}

/// A decoded OpenType family name and its language tag, when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalizedFamilyName {
    pub name: String,
    pub language: Option<String>,
    pub kind: FamilyNameKind,
}

/// Descriptive properties of a physical face. Instance coordinates live on [`ResolvedFace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceMetadata {
    /// Typographic names first, followed by legacy and WWS names.
    pub families: Vec<LocalizedFamilyName>,
    pub post_script_name: Option<String>,
    pub weight: FontWeight,
    pub stretch: FontStretch,
    pub style: FontStyle,
    pub monospaced: bool,
    pub classification: FontClassification,
    /// Color glyph tables advertised in this face's SFNT directory.
    pub color_tables: ColorTableFlags,
    /// OpenType `fvar` variation axes exposed by this physical face, in table order.
    pub variation_axes: Vec<VariationAxis>,
}

impl FaceMetadata {
    pub fn family(&self) -> Option<&str> {
        self.families.first().map(|family| family.name.as_str())
    }

    pub fn has_variation_axis(&self, tag: [u8; 4]) -> bool {
        self.variation_axes.iter().any(|axis| axis.tag == tag)
    }

    pub fn variation_axis(&self, tag: [u8; 4]) -> Option<VariationAxis> {
        self.variation_axes
            .iter()
            .copied()
            .find(|axis| axis.tag == tag)
    }

    /// Returns clamped OpenType variation coordinates (`wght`, `wdth`, `slnt`, `ital`, `opsz`)
    /// aligned against this face's declared `fvar` axes for the requested style and optional
    /// optical size (in points).
    ///
    /// Coordinates are emitted in `variation_axes` table order, omitting axes absent from this
    /// face and ignoring non-finite or non-positive `optical_size` values.
    pub fn clamped_variation_coordinates(
        &self,
        weight: FontWeight,
        stretch: FontStretch,
        style: FontStyle,
        optical_size: Option<f32>,
    ) -> Vec<Variation> {
        let has_slnt = self.has_variation_axis(*b"slnt");
        let mut coords = Vec::new();
        for axis in &self.variation_axes {
            let target = match &axis.tag {
                b"wght" => Some(f32::from(weight.0)),
                b"wdth" => Some(stretch.percentage()),
                b"slnt" => Some(match style {
                    FontStyle::Normal => 0.0,
                    FontStyle::Italic | FontStyle::Oblique => {
                        let (lo, hi) = axis.ordered_bounds();
                        if lo < 0.0 {
                            (-12.0_f32).clamp(lo, hi)
                        } else if hi > 0.0 {
                            12.0_f32.clamp(lo, hi)
                        } else {
                            axis.default_value
                        }
                    }
                }),
                b"ital" => Some(match style {
                    FontStyle::Normal => 0.0,
                    FontStyle::Italic => 1.0,
                    FontStyle::Oblique => {
                        if has_slnt {
                            0.0
                        } else {
                            1.0
                        }
                    }
                }),
                b"opsz" => optical_size.filter(|value| value.is_finite() && *value > 0.0),
                _ => None,
            };
            if let Some(value) = target {
                let clamped = axis.clamp(value);
                if clamped.is_finite() {
                    let normalized = if clamped == 0.0 { 0.0 } else { clamped };
                    coords.push(Variation::new(axis.tag, normalized));
                }
            }
        }
        coords
    }

    /// Computes synthetic bold/oblique emulation hints for this face given the requested style
    /// and active instance `variations`.
    ///
    /// - When `variations` supplies an explicit `wght`, `ital`, or `slnt` coordinate, that
    ///   clamped coordinate determines the effective style.
    /// - Otherwise, any declared `wght`, `ital`, or `slnt` axis on `self` is checked to see
    ///   whether it can reach the requested style without synthesis.
    pub fn synthetic_style_for(
        &self,
        requested_weight: FontWeight,
        requested_style: FontStyle,
        variations: &[Variation],
    ) -> SyntheticStyle {
        let requested_w = f32::from(requested_weight.0);
        let explicit_wght = variations
            .iter()
            .rev()
            .find(|v| v.tag == *b"wght" && v.value.is_finite())
            .map(|v| {
                self.variation_axis(*b"wght")
                    .map_or(v.value, |axis| axis.clamp(v.value))
            });
        let effective_weight = explicit_wght.unwrap_or_else(|| {
            self.variation_axis(*b"wght")
                .map_or_else(|| f32::from(self.weight.0), |axis| axis.clamp(requested_w))
        });
        let bold = requested_weight.0 >= 600 && (requested_w - effective_weight) >= 150.0;

        let explicit_ital = variations
            .iter()
            .rev()
            .find(|v| v.tag == *b"ital" && v.value.is_finite())
            .map(|v| {
                self.variation_axis(*b"ital")
                    .map_or(v.value, |axis| axis.clamp(v.value))
            });
        let explicit_slnt = variations
            .iter()
            .rev()
            .find(|v| v.tag == *b"slnt" && v.value.is_finite())
            .map(|v| {
                self.variation_axis(*b"slnt")
                    .map_or(v.value, |axis| axis.clamp(v.value))
            });
        let slant_satisfied = self.style != FontStyle::Normal
            || if explicit_ital.is_some() || explicit_slnt.is_some() {
                explicit_ital.is_some_and(|v| v >= 0.5)
                    || explicit_slnt.is_some_and(|v| v.abs() >= 1.0)
            } else {
                self.variation_axis(*b"ital")
                    .is_some_and(|axis| axis.ordered_bounds().1 >= 0.5)
                    || self.variation_axis(*b"slnt").is_some_and(|axis| {
                        let (lo, hi) = axis.ordered_bounds();
                        lo.abs() >= 1.0 || hi.abs() >= 1.0
                    })
            };
        let oblique = requested_style != FontStyle::Normal && !slant_satisfied;

        SyntheticStyle { bold, oblique }
    }

    pub(crate) fn matches_family(&self, requested: &str) -> bool {
        self.families
            .iter()
            .any(|family| unicase::eq(family.name.as_str(), requested))
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.post_script_name
            .as_ref()
            .map_or(0, String::len)
            .saturating_add(std::mem::size_of_val(self.variation_axes.as_slice()))
            .saturating_add(self.families.iter().fold(0usize, |total, family| {
                total
                    .saturating_add(size_of::<LocalizedFamilyName>())
                    .saturating_add(family.name.len())
                    .saturating_add(family.language.as_ref().map_or(0, String::len))
            }))
    }

    pub(crate) fn parse(
        face: &crate::sfnt::ParsedFace<'_>,
        metadata_bytes: usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        let Some(names) = face.table(b"name") else {
            return Ok(None);
        };
        let (families, post_script_name) =
            crate::names::read(names, metadata_bytes, limit, control, stage)?;
        if families.is_empty() {
            return Ok(None);
        }
        let style = if face.style() == FontStyle::Normal && face.is_italic() {
            FontStyle::Italic
        } else {
            face.style()
        };
        let metadata = Self {
            families,
            post_script_name,
            weight: face.weight(),
            stretch: face.width(),
            style,
            monospaced: face.is_monospaced(),
            classification: coverage::classify(face),
            color_tables: face
                .raw_face()
                .map(ColorTableFlags::from_raw_face)
                .unwrap_or_default(),
            variation_axes: face
                .raw_face()
                .map(parse_variation_axes)
                .unwrap_or_default(),
        };
        metadata.check_size(metadata_bytes, limit)?;
        Ok(Some(metadata))
    }

    pub(crate) fn parse_primary(
        raw: &crate::sfnt::RawFace<'_>,
        parsed: Option<&crate::sfnt::ParsedFace<'_>>,
        metadata_bytes: usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        let Some(names) = raw.table(b"name") else {
            return Ok(None);
        };
        let used = metadata_bytes.saturating_add(size_of::<Self>());
        let Some((families, post_script_name)) =
            crate::names::primary(names, used, limit, control, stage)?
        else {
            return Ok(None);
        };
        let os2 = raw.table(b"OS/2").and_then(crate::sfnt::parse_os2);
        let post = raw.table(b"post");
        let mut style = os2.map_or(FontStyle::Normal, |table| table.style);
        if style == FontStyle::Normal && post.is_some_and(|data| data.get(4..8) != Some(&[0; 4])) {
            style = FontStyle::Italic;
        }
        let metadata = Self {
            families,
            post_script_name: Some(post_script_name),
            weight: os2.map_or(FontWeight::NORMAL, |table| table.weight),
            stretch: os2.map_or(FontStretch::Normal, |table| table.width),
            style,
            monospaced: post.is_some_and(|data| data.get(12..16) != Some(&[0; 4])),
            classification: parsed.map(coverage::classify).unwrap_or_default(),
            color_tables: ColorTableFlags::from_raw_face(raw),
            variation_axes: parse_variation_axes(raw),
        };
        metadata.check_size(metadata_bytes, limit)?;
        Ok(Some(metadata))
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn parse_probed(
        primary_names: bool,
        parsed: Option<&crate::sfnt::ParsedFace<'_>>,
        head: Option<&[u8]>,
        name: Option<&[u8]>,
        os2: Option<&[u8]>,
        post: Option<&[u8]>,
        fvar: Option<&[u8]>,
        color_tables: ColorTableFlags,
        metadata_bytes: usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        let Some(names) = name else {
            return Ok(None);
        };
        let variation_axes = fvar
            .and_then(crate::sfnt::FvarTable::parse)
            .map(parse_fvar_table_axes)
            .unwrap_or_default();
        let post_header = post.and_then(crate::sfnt::parse_post_header);
        let post_italic = post_header.is_some_and(|(angle, _)| angle != 0.0);
        let post_monospaced = post_header.is_some_and(|(_, monospaced)| monospaced);
        if primary_names {
            let used = metadata_bytes.saturating_add(size_of::<Self>());
            let Some((families, post_script_name)) =
                crate::names::primary(names, used, limit, control, stage)?
            else {
                return Ok(None);
            };
            let os2_table = os2.and_then(crate::sfnt::parse_os2);
            let mut style = os2_table.map_or(FontStyle::Normal, |table| table.style);
            if style == FontStyle::Normal && post_italic {
                style = FontStyle::Italic;
            }
            let classification = match (parsed, head) {
                (Some(face), Some(head)) => coverage::classify_probed(face, head, os2),
                _ => FontClassification::default(),
            };
            let metadata = Self {
                families,
                post_script_name: Some(post_script_name),
                weight: os2_table.map_or(FontWeight::NORMAL, |table| table.weight),
                stretch: os2_table.map_or(FontStretch::Normal, |table| table.width),
                style,
                monospaced: post_monospaced,
                classification,
                color_tables,
                variation_axes,
            };
            metadata.check_size(metadata_bytes, limit)?;
            return Ok(Some(metadata));
        }
        let (Some(face), Some(head)) = (parsed, head) else {
            return Ok(None);
        };
        let (families, post_script_name) =
            crate::names::read(names, metadata_bytes, limit, control, stage)?;
        if families.is_empty() {
            return Ok(None);
        }
        let style = if face.style() == FontStyle::Normal && (face.is_italic() || post_italic) {
            FontStyle::Italic
        } else {
            face.style()
        };
        let metadata = Self {
            families,
            post_script_name,
            weight: face.weight(),
            stretch: face.width(),
            style,
            monospaced: face.is_monospaced() || post_monospaced,
            classification: coverage::classify_probed(face, head, os2),
            color_tables,
            variation_axes,
        };
        metadata.check_size(metadata_bytes, limit)?;
        Ok(Some(metadata))
    }

    fn check_size(&self, used: usize, limit: usize) -> Result<(), Error> {
        check_limit(
            ResourceKind::MetadataBytes,
            used.saturating_add(size_of::<Self>())
                .saturating_add(self.heap_bytes()),
            limit,
        )
    }
}

pub(crate) fn parse_variation_axes(raw: &crate::sfnt::RawFace<'_>) -> Vec<VariationAxis> {
    let Some(table) = raw.table(b"fvar").and_then(crate::sfnt::FvarTable::parse) else {
        return Vec::new();
    };
    parse_fvar_table_axes(table)
}

pub(crate) fn parse_fvar_table_axes(table: crate::sfnt::FvarTable<'_>) -> Vec<VariationAxis> {
    const MAX_VARIATION_AXES: u16 = 256;
    if table.len() > MAX_VARIATION_AXES {
        return Vec::new();
    }
    table.iter().collect()
}

/// Where the registry obtained a physical face. The location is diagnostic.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FaceProvenance {
    Memory,
    File(PathBuf),
    SystemScan(PathBuf),
    Platform {
        service: &'static str,
        path: Option<PathBuf>,
    },
}

impl FaceProvenance {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Memory => None,
            Self::File(path) | Self::SystemScan(path) => Some(path),
            Self::Platform { path, .. } => path.as_deref(),
        }
    }
}

/// Immutable SFNT or collection bytes shared across faces and snapshot forks.
#[derive(Clone)]
pub struct FontData {
    bytes: Arc<Vec<u8>>,
    digest: ContentDigest,
}

impl FontData {
    pub(crate) fn new(bytes: Vec<u8>, digest: ContentDigest) -> Self {
        Self {
            bytes: Arc::new(bytes.into_boxed_slice().into_vec()),
            digest,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    pub fn shared_bytes(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.bytes)
    }

    pub fn content_digest(&self) -> ContentDigest {
        self.digest
    }
}

impl AsRef<[u8]> for FontData {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl fmt::Debug for FontData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontData")
            .field("len", &self.bytes.len())
            .field("digest", &self.digest)
            .finish()
    }
}

pub(crate) fn digest(
    data: &[u8],
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<ContentDigest, Error> {
    let mut hasher = Sha256::new();
    for chunk in data.chunks(64 * 1024) {
        control.check(stage)?;
        hasher.update(chunk);
    }
    control.check(stage)?;
    Ok(hasher.finalize().into())
}

/// Physical face identity within immutable bytes. The index is into those bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FaceKey {
    pub content_digest: ContentDigest,
    pub face_index: u32,
}

/// Identity of a physical face at specific coordinates and relative size.
/// Coordinates are compared by tag and value regardless of their original order.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InstanceKey {
    face: FaceKey,
    scale: u32,
    coordinates: Arc<[([u8; 4], u32)]>,
}

impl InstanceKey {
    pub fn face_key(&self) -> FaceKey {
        self.face
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of_val(self.coordinates.as_ref())
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    pub(crate) fn is_default_for(&self, face: FaceKey) -> bool {
        self.face == face && self.scale == 1.0_f32.to_bits() && self.coordinates.is_empty()
    }

    pub(crate) fn matches_face(&self, face: FaceKey, variations: &[Variation], scale: f32) -> bool {
        if self.face != face || self.scale != scale.to_bits() {
            return false;
        }
        if self.coordinates.len() != variations.len() {
            return false;
        }
        if variations.is_empty() {
            return true;
        }
        let mut coords: Vec<([u8; 4], u32)> = variations
            .iter()
            .map(|axis| (axis.tag, (axis.value + 0.0).to_bits()))
            .collect();
        coords.sort_unstable();
        coords.as_slice() == self.coordinates.as_ref()
    }
}

/// An admitted face that can outlive the catalog, registry, and source file.
#[derive(Debug, Clone)]
pub struct ResolvedFace(Arc<ResolvedFaceInner>);

#[derive(Debug, Clone)]
struct ResolvedFaceInner {
    data: FontData,
    metadata: Arc<FaceMetadata>,
    variations: Vec<Variation>,
    scale: f32,
    provenance: FaceProvenance,
    key: InstanceKey,
}

impl ResolvedFace {
    pub(crate) fn new(
        data: FontData,
        face_index: u32,
        metadata: Arc<FaceMetadata>,
        provenance: FaceProvenance,
    ) -> Self {
        Self(Arc::new(ResolvedFaceInner {
            key: InstanceKey {
                face: FaceKey {
                    content_digest: data.content_digest(),
                    face_index,
                },
                scale: 1.0_f32.to_bits(),
                coordinates: Arc::default(),
            },
            data,
            metadata,
            variations: Vec::new(),
            scale: 1.0,
            provenance,
        }))
    }

    #[cfg(any(
        all(feature = "fs", not(target_family = "wasm")),
        all(
            feature = "platform-query",
            not(target_family = "wasm"),
            target_vendor = "apple"
        )
    ))]
    pub(crate) fn share_data(&mut self, data: FontData) {
        if self.0.data.content_digest() == data.content_digest()
            && !Arc::ptr_eq(&self.0.data.shared_bytes(), &data.shared_bytes())
        {
            Arc::make_mut(&mut self.0).data = data;
        }
    }

    pub fn data(&self) -> &FontData {
        &self.0.data
    }

    pub fn bytes(&self) -> &[u8] {
        self.data().as_bytes()
    }

    pub fn content_digest(&self) -> ContentDigest {
        self.face_key().content_digest
    }

    pub fn face_index(&self) -> u32 {
        self.face_key().face_index
    }

    pub fn metadata(&self) -> &FaceMetadata {
        &self.0.metadata
    }

    pub fn provenance(&self) -> &FaceProvenance {
        &self.0.provenance
    }

    pub fn variations(&self) -> &[Variation] {
        &self.0.variations
    }

    /// Computes synthetic bold/oblique hints for this resolved face against a requested
    /// weight and style, factoring in its active instance `variations()`.
    pub fn synthetic_style_for(
        &self,
        requested_weight: FontWeight,
        requested_style: FontStyle,
    ) -> SyntheticStyle {
        self.metadata()
            .synthetic_style_for(requested_weight, requested_style, self.variations())
    }

    /// Relative size of this instance, including any native fallback adjustment.
    pub fn scale(&self) -> f32 {
        self.0.scale
    }

    pub fn face_key(&self) -> FaceKey {
        self.0.key.face
    }

    pub fn instance_key(&self) -> &InstanceKey {
        &self.0.key
    }

    /// Creates an instance of this face with finite, in-range OpenType axis values.
    /// An omitted axis uses its font default. The scale must be finite and positive.
    pub fn with_instance(&self, variations: &[Variation], scale: f32) -> Result<Self, Error> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(Error::InvalidQuery(
                "font instance scale must be finite and positive",
            ));
        }
        if variations.len() > 256 {
            return Err(Error::InvalidQuery(
                "font instance has more than 256 coordinates",
            ));
        }
        if variations.is_empty()
            && scale == 1.0
            && self.variations().is_empty()
            && self.scale() == 1.0
        {
            return Ok(self.clone());
        }
        if !variations.is_empty() {
            let parsed = self.parser_face().ok_or(Error::InvalidQuery(
                "font instance has an invalid physical face",
            ))?;
            let axes = parsed
                .table(b"fvar")
                .and_then(crate::sfnt::FvarTable::parse);
            for variation in variations {
                let axis =
                    axes.and_then(|table| table.iter().find(|axis| axis.tag == variation.tag));
                if !variation.value.is_finite()
                    || axis.is_none_or(|axis| {
                        !(axis.min_value..=axis.max_value).contains(&variation.value)
                    })
                {
                    return Err(Error::InvalidQuery(
                        "font instance coordinate is unsupported or out of range",
                    ));
                }
            }
        }
        let mut coordinates: Vec<_> = variations
            .iter()
            .map(|variation| {
                let value = if variation.value == 0.0 {
                    0.0
                } else {
                    variation.value
                };
                (variation.tag, value.to_bits())
            })
            .collect();
        coordinates.sort_unstable_by_key(|pair| pair.0);
        if coordinates.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(Error::InvalidQuery(
                "font instance coordinates contain a duplicate axis",
            ));
        }
        Ok(Self(Arc::new(ResolvedFaceInner {
            key: InstanceKey {
                face: self.face_key(),
                scale: scale.to_bits(),
                coordinates: coordinates.into(),
            },
            scale,
            variations: variations.to_vec(),
            data: self.data().clone(),
            metadata: Arc::clone(&self.0.metadata),
            provenance: self.provenance().clone(),
        })))
    }

    pub(crate) fn parser_face(&self) -> Option<crate::sfnt::ParsedFace<'_>> {
        crate::sfnt::ParsedFace::parse(self.bytes(), self.face_index()).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        ColorTableFlags, FaceMetadata, FontClassification, FontData, FontStretch, FontStyle,
        FontWeight, SyntheticStyle, Variation, VariationAxis,
    };

    #[test]
    fn font_data_drops_spare_capacity_and_shares_the_bytes() {
        let mut bytes = Vec::with_capacity(4096);
        bytes.extend_from_slice(b"font payload");
        let data = FontData::new(bytes, [42; 32]);
        let shared: Arc<Vec<u8>> = data.shared_bytes();
        assert_eq!(shared.as_slice(), b"font payload");
        assert_eq!(shared.capacity(), shared.len());
        assert!(Arc::ptr_eq(&shared, &data.clone().shared_bytes()));
        assert_eq!(data.content_digest(), [42; 32]);
    }

    #[test]
    fn color_table_flags_classify_vector_and_bitmap_color_faces() {
        assert!(!ColorTableFlags::NONE.is_color());
        assert!(!ColorTableFlags::COLR.is_color());
        assert!(!ColorTableFlags::CPAL.is_color());
        let colr_cpal = ColorTableFlags::COLR | ColorTableFlags::CPAL;
        assert!(colr_cpal.is_color());
        assert!(colr_cpal.is_vector_color());
        assert!(!colr_cpal.is_bitmap_color());
        assert!(ColorTableFlags::SVG.is_vector_color());
        assert!(ColorTableFlags::SBIX.is_bitmap_color());
        assert!(ColorTableFlags::CBDT.is_bitmap_color());
        let from_tags = ColorTableFlags::from_table_tags([*b"head", *b"sbix", *b"COLR", *b"CPAL"]);
        assert!(from_tags.contains(ColorTableFlags::SBIX));
        assert!(from_tags.contains(colr_cpal));
        assert_eq!(
            ColorTableFlags::from_bits_truncate(0xFF),
            ColorTableFlags::COLR
                | ColorTableFlags::CPAL
                | ColorTableFlags::SBIX
                | ColorTableFlags::CBDT
                | ColorTableFlags::SVG
        );
    }

    #[test]
    fn clamped_variation_coordinates_and_synthetic_style_rules() {
        let static_regular = FaceMetadata {
            families: Vec::new(),
            post_script_name: None,
            weight: FontWeight::NORMAL,
            stretch: FontStretch::Normal,
            style: FontStyle::Normal,
            monospaced: false,
            classification: FontClassification::Sans,
            color_tables: ColorTableFlags::NONE,
            variation_axes: Vec::new(),
        };
        assert!(
            static_regular
                .clamped_variation_coordinates(
                    FontWeight::BOLD,
                    FontStretch::Condensed,
                    FontStyle::Italic,
                    Some(14.0),
                )
                .is_empty()
        );
        assert_eq!(
            static_regular.synthetic_style_for(FontWeight::BOLD, FontStyle::Italic, &[]),
            SyntheticStyle {
                bold: true,
                oblique: true,
            }
        );
        // 500 is below the 600 bold threshold -> no synthetic bold.
        assert_eq!(
            static_regular.synthetic_style_for(FontWeight::MEDIUM, FontStyle::Normal, &[]),
            SyntheticStyle::default()
        );
        // 600 vs static 500 is only 100 delta (< 150) -> no synthetic bold.
        let mut static_medium = static_regular.clone();
        static_medium.weight = FontWeight::MEDIUM;
        assert_eq!(
            static_medium.synthetic_style_for(FontWeight(600), FontStyle::Normal, &[]),
            SyntheticStyle::default()
        );

        // Variable font with full wght/wdth/slnt/opsz range satisfies bold + oblique cleanly.
        let mut var_full = static_regular.clone();
        var_full.variation_axes = vec![
            VariationAxis::new(*b"wght", 100.0, 400.0, 900.0),
            VariationAxis::new(*b"wdth", 75.0, 100.0, 125.0),
            VariationAxis::new(*b"slnt", -10.0, 0.0, 0.0),
            VariationAxis::new(*b"opsz", 8.0, 14.0, 72.0),
        ];
        let coords = var_full.clamped_variation_coordinates(
            FontWeight(950),
            FontStretch::UltraCondensed,
            FontStyle::Oblique,
            Some(96.0),
        );
        assert_eq!(
            coords,
            vec![
                Variation::new(*b"wght", 900.0),
                Variation::new(*b"wdth", 75.0),
                Variation::new(*b"slnt", -10.0),
                Variation::new(*b"opsz", 72.0),
            ]
        );
        assert!(
            var_full
                .synthetic_style_for(FontWeight::BOLD, FontStyle::Italic, &coords)
                .is_empty()
        );
        // Uninstantiated variable face with capable axes also reports no synthesis needed.
        assert!(
            var_full
                .synthetic_style_for(FontWeight::BOLD, FontStyle::Italic, &[])
                .is_empty()
        );
        // Explicitly pinned to Regular (400) + upright (0) DOES need synthesis for Bold Italic.
        assert_eq!(
            var_full.synthetic_style_for(
                FontWeight::BOLD,
                FontStyle::Italic,
                &[
                    Variation::new(*b"wght", 400.0),
                    Variation::new(*b"slnt", 0.0),
                ]
            ),
            SyntheticStyle {
                bold: true,
                oblique: true,
            }
        );

        // Variable font capped at wght=500 cannot reach Bold (700) -> synthetic bold = true.
        let mut var_light = static_regular;
        var_light.variation_axes = vec![VariationAxis::new(*b"wght", 200.0, 400.0, 500.0)];
        let light_coords = var_light.clamped_variation_coordinates(
            FontWeight::BOLD,
            FontStretch::Normal,
            FontStyle::Normal,
            None,
        );
        assert_eq!(light_coords, vec![Variation::new(*b"wght", 500.0)]);
        assert_eq!(
            var_light.synthetic_style_for(FontWeight::BOLD, FontStyle::Normal, &light_coords),
            SyntheticStyle {
                bold: true,
                oblique: false,
            }
        );
    }
}
