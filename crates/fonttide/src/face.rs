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

impl From<ttf_parser::Width> for FontStretch {
    fn from(width: ttf_parser::Width) -> Self {
        match width {
            ttf_parser::Width::UltraCondensed => Self::UltraCondensed,
            ttf_parser::Width::ExtraCondensed => Self::ExtraCondensed,
            ttf_parser::Width::Condensed => Self::Condensed,
            ttf_parser::Width::SemiCondensed => Self::SemiCondensed,
            ttf_parser::Width::Normal => Self::Normal,
            ttf_parser::Width::SemiExpanded => Self::SemiExpanded,
            ttf_parser::Width::Expanded => Self::Expanded,
            ttf_parser::Width::ExtraExpanded => Self::ExtraExpanded,
            ttf_parser::Width::UltraExpanded => Self::UltraExpanded,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

impl From<ttf_parser::Style> for FontStyle {
    fn from(style: ttf_parser::Style) -> Self {
        match style {
            ttf_parser::Style::Normal => Self::Normal,
            ttf_parser::Style::Italic => Self::Italic,
            ttf_parser::Style::Oblique => Self::Oblique,
        }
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
        face: &ttf_parser::Face<'_>,
        metadata_bytes: usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        let Some(names) = face.raw_face().table(ttf_parser::Tag::from_bytes(b"name")) else {
            return Ok(None);
        };
        let (families, post_script_name) =
            crate::names::read(names, metadata_bytes, limit, control, stage)?;
        if families.is_empty() {
            return Ok(None);
        }
        let style = if face.style() == ttf_parser::Style::Normal && face.is_italic() {
            FontStyle::Italic
        } else {
            face.style().into()
        };
        let metadata = Self {
            families,
            post_script_name,
            weight: FontWeight(face.weight().to_number()),
            stretch: face.width().into(),
            style,
            monospaced: face.is_monospaced(),
            classification: coverage::classify(face),
            variation_axes: parse_variation_axes(face.raw_face()),
        };
        metadata.check_size(metadata_bytes, limit)?;
        Ok(Some(metadata))
    }

    pub(crate) fn parse_primary(
        raw: &ttf_parser::RawFace<'_>,
        parsed: Option<&ttf_parser::Face<'_>>,
        metadata_bytes: usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        let Some(names) = raw.table(ttf_parser::Tag::from_bytes(b"name")) else {
            return Ok(None);
        };
        let used = metadata_bytes.saturating_add(size_of::<Self>());
        let Some((families, post_script_name)) =
            crate::names::primary(names, used, limit, control, stage)?
        else {
            return Ok(None);
        };
        let os2 = raw.table(ttf_parser::Tag::from_bytes(b"OS/2"));
        let os2 = os2.and_then(ttf_parser::os2::Table::parse);
        let post = raw.table(ttf_parser::Tag::from_bytes(b"post"));
        let mut style = os2.map_or(FontStyle::Normal, |table| table.style().into());
        if style == FontStyle::Normal && post.is_some_and(|data| data.get(4..8) != Some(&[0; 4])) {
            style = FontStyle::Italic;
        }
        let metadata = Self {
            families,
            post_script_name: Some(post_script_name),
            weight: os2.map_or(FontWeight::NORMAL, |table| {
                FontWeight(table.weight().to_number())
            }),
            stretch: os2.map_or(FontStretch::Normal, |table| table.width().into()),
            style,
            monospaced: post.is_some_and(|data| data.get(12..16) != Some(&[0; 4])),
            classification: parsed.map(coverage::classify).unwrap_or_default(),
            variation_axes: parse_variation_axes(raw),
        };
        metadata.check_size(metadata_bytes, limit)?;
        Ok(Some(metadata))
    }

    #[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn parse_probed(
        primary_names: bool,
        parsed: Option<&ttf_parser::Face<'_>>,
        head: Option<&[u8]>,
        name: Option<&[u8]>,
        os2: Option<&[u8]>,
        post: Option<&[u8]>,
        fvar: Option<&[u8]>,
        metadata_bytes: usize,
        limit: usize,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Option<Self>, Error> {
        let Some(names) = name else {
            return Ok(None);
        };
        let variation_axes = fvar
            .and_then(ttf_parser::fvar::Table::parse)
            .map(parse_fvar_table_axes)
            .unwrap_or_default();
        let post_header = post.and_then(parse_post_header);
        let post_italic = post_header.is_some_and(|(angle, _)| angle != 0.0);
        let post_monospaced = post_header.is_some_and(|(_, monospaced)| monospaced);
        if primary_names {
            let used = metadata_bytes.saturating_add(size_of::<Self>());
            let Some((families, post_script_name)) =
                crate::names::primary(names, used, limit, control, stage)?
            else {
                return Ok(None);
            };
            let os2_table = os2.and_then(ttf_parser::os2::Table::parse);
            let mut style = os2_table.map_or(FontStyle::Normal, |table| table.style().into());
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
                weight: os2_table.map_or(FontWeight::NORMAL, |table| {
                    FontWeight(table.weight().to_number())
                }),
                stretch: os2_table.map_or(FontStretch::Normal, |table| table.width().into()),
                style,
                monospaced: post_monospaced,
                classification,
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
        let style =
            if face.style() == ttf_parser::Style::Normal && (face.is_italic() || post_italic) {
                FontStyle::Italic
            } else {
                face.style().into()
            };
        let metadata = Self {
            families,
            post_script_name,
            weight: FontWeight(face.weight().to_number()),
            stretch: face.width().into(),
            style,
            monospaced: face.is_monospaced() || post_monospaced,
            classification: coverage::classify_probed(face, head, os2),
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

/// Extracts `(italic_angle, is_monospaced)` from the 32-byte OpenType `post` fixed header.
///
/// Reading the fixed header directly handles `post` version 2.0/2.5 fonts where full table
/// parsing requires trailing glyph-name indices beyond the probed 32-byte prefix.
#[cfg(all(feature = "system-scan", not(target_family = "wasm")))]
fn parse_post_header(post: &[u8]) -> Option<(f32, bool)> {
    let header = post.get(..32)?;
    let version = u32::from_be_bytes(*header[0..4].first_chunk()?);
    if !matches!(
        version,
        0x0001_0000 | 0x0002_0000 | 0x0002_5000 | 0x0003_0000 | 0x0004_0000
    ) {
        return None;
    }
    let italic_angle_fixed = i32::from_be_bytes(*header[4..8].first_chunk()?);
    let italic_angle = italic_angle_fixed as f32 / 65536.0;
    let is_fixed_pitch = u32::from_be_bytes(*header[12..16].first_chunk()?) != 0;
    Some((italic_angle, is_fixed_pitch))
}

pub(crate) fn parse_variation_axes(raw: &ttf_parser::RawFace<'_>) -> Vec<VariationAxis> {
    let Some(table) = raw
        .table(ttf_parser::Tag::from_bytes(b"fvar"))
        .and_then(ttf_parser::fvar::Table::parse)
    else {
        return Vec::new();
    };
    parse_fvar_table_axes(table)
}

pub(crate) fn parse_fvar_table_axes(table: ttf_parser::fvar::Table<'_>) -> Vec<VariationAxis> {
    const MAX_VARIATION_AXES: u16 = 256;
    if table.axes.len() > MAX_VARIATION_AXES {
        return Vec::new();
    }
    table
        .axes
        .into_iter()
        .map(|axis| VariationAxis {
            tag: axis.tag.to_bytes(),
            min_value: axis.min_value,
            default_value: axis.def_value,
            max_value: axis.max_value,
        })
        .collect()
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
            let axes = self
                .parser_face()
                .ok_or(Error::InvalidQuery(
                    "font instance has an invalid physical face",
                ))?
                .variation_axes();
            for variation in variations {
                let axis = axes
                    .into_iter()
                    .find(|axis| axis.tag.to_bytes() == variation.tag);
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

    pub(crate) fn parser_face(&self) -> Option<ttf_parser::Face<'_>> {
        ttf_parser::Face::parse(self.bytes(), self.face_index()).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::FontData;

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
}
