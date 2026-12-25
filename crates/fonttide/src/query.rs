//! Requests for ordered families and fallback for caller-segmented text.

use crate::face::{
    ColorTableFlags, FaceMetadata, FontStretch, FontStyle, FontWeight, InstanceKey, ResolvedFace,
    SyntheticStyle,
};
use crate::materialize::LocatedFace;
use crate::preset::{CjkFallbackPreset, CjkScript};

/// Generic family hints used for classified or native matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GenericFamily {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
}

/// A literal family name or an explicit generic request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FamilyName {
    Named(String),
    Generic(GenericFamily),
    /// A host UI request carrying the original spelling for native alias substitution.
    SystemUiAlias(String),
}

impl From<&str> for FamilyName {
    fn from(name: &str) -> Self {
        Self::Named(name.to_owned())
    }
}

impl From<String> for FamilyName {
    fn from(name: String) -> Self {
        Self::Named(name)
    }
}

impl From<GenericFamily> for FamilyName {
    fn from(family: GenericFamily) -> Self {
        Self::Generic(family)
    }
}

/// Ordered family preferences and the style used within each family.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FontQuery {
    pub families: Vec<FamilyName>,
    pub weight: FontWeight,
    pub stretch: FontStretch,
    pub style: FontStyle,
    /// Optional language tag for native selection and fallback.
    pub language: Option<String>,
    /// Optional generic family to try after the requested stack is exhausted.
    pub family_fallback: Option<GenericFamily>,
    /// Optional OpenType variation axis tags (for example `*b"opsz"`, `*b"GRAD"`)
    /// preferred when multiple faces in the same family match the requested style.
    pub preferred_axes: Vec<[u8; 4]>,
}

impl FontQuery {
    pub fn new(families: impl IntoIterator<Item = impl Into<FamilyName>>) -> Self {
        Self {
            families: families.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// Requests preference for faces that expose these OpenType variation axis tags.
    pub fn with_preferred_axes(mut self, axes: impl IntoIterator<Item = [u8; 4]>) -> Self {
        self.preferred_axes = axes.into_iter().collect();
        self
    }

    /// Appends OS- and display-density-appropriate CJK fallback families from `preset` to this
    /// query's family stack, skipping any named family already present (case-insensitively).
    pub fn with_cjk_fallback(
        mut self,
        script: CjkScript,
        generic: GenericFamily,
        preset: CjkFallbackPreset,
    ) -> Self {
        for &family in preset.families(script, generic) {
            let already_present = self.families.iter().any(|existing| match existing {
                FamilyName::Named(name) => unicase::eq(name.as_str(), family),
                FamilyName::SystemUiAlias(_) | FamilyName::Generic(_) => false,
            });
            if !already_present {
                self.families.push(FamilyName::Named(family.to_owned()));
            }
        }
        self
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.families.iter().fold(
            self.language
                .as_ref()
                .map_or(0, String::len)
                .saturating_add(std::mem::size_of_val(self.preferred_axes.as_slice())),
            |sum, family| {
                sum.saturating_add(size_of::<FamilyName>())
                    .saturating_add(match family {
                        FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => name.len(),
                        FamilyName::Generic(_) => 0,
                    })
            },
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextDirection {
    #[default]
    LeftToRight,
    RightToLeft,
}

/// A fallback request for a scalar or one cluster already segmented by the caller.
#[derive(Debug, Clone, Copy)]
pub struct ClusterQuery<'a> {
    pub text: &'a str,
    /// Authored family and style request, if one was used for the base face.
    pub font: Option<&'a FontQuery>,
    /// The base supplies style and, for native queries, a fallback starting point.
    pub base: Option<&'a ResolvedFace>,
    /// Instance identities already tried by the caller. The base is also excluded.
    pub excluded: &'a [InstanceKey],
    /// Overrides the language inherited from `font` when supplied.
    pub language: Option<&'a str>,
    pub direction: TextDirection,
}

impl<'a> ClusterQuery<'a> {
    pub const fn new(text: &'a str) -> Self {
        Self {
            text,
            font: None,
            base: None,
            excluded: &[],
            language: None,
            direction: TextDirection::LeftToRight,
        }
    }

    #[cfg(feature = "cluster-fallback")]
    pub(crate) fn glyph_fallback(&self) -> GlyphFallback<'a> {
        GlyphFallback {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            font: self.font,
            text: self.text,
            language: self
                .language
                .or_else(|| self.font.and_then(|font| font.language.as_deref())),
            rtl: self.direction == TextDirection::RightToLeft,
            require_exact_variation: false,
        }
    }
}

/// A lazy fallback request for a scalar or caller-segmented cluster that locates a
/// [`LocatedFace`] without admitting full font bytes into resident memory.
#[non_exhaustive]
#[derive(Debug, Clone, Copy)]
pub struct LocatedClusterQuery<'a> {
    pub text: &'a str,
    /// Authored family and style request, if one was used for the base face.
    pub font: Option<&'a FontQuery>,
    /// Located base face supplying style and, for native queries, a fallback starting point.
    pub base: Option<&'a LocatedFace>,
    /// Resolved base face used when bridging from [`ClusterQuery`] or mixing resolved and
    /// located queries. Ignored for style/origin when `base` is also set.
    pub resolved_base: Option<&'a ResolvedFace>,
    /// Located faces already tried by the caller. `base` is also excluded.
    pub excluded: &'a [&'a LocatedFace],
    /// Resolved instance identities already tried by the caller.
    pub excluded_instances: &'a [InstanceKey],
    /// Overrides the language inherited from `font` when supplied.
    pub language: Option<&'a str>,
    pub direction: TextDirection,
}

impl<'a> LocatedClusterQuery<'a> {
    /// Creates a lazy fallback query for `text` with left-to-right direction.
    pub const fn new(text: &'a str) -> Self {
        Self {
            text,
            font: None,
            base: None,
            resolved_base: None,
            excluded: &[],
            excluded_instances: &[],
            language: None,
            direction: TextDirection::LeftToRight,
        }
    }

    /// Converts a [`ClusterQuery`] into an equivalent lazy [`LocatedClusterQuery`].
    pub const fn from_cluster(query: &ClusterQuery<'a>) -> Self {
        Self {
            text: query.text,
            font: query.font,
            base: None,
            resolved_base: query.base,
            excluded: &[],
            excluded_instances: query.excluded,
            language: query.language,
            direction: query.direction,
        }
    }

    /// Attaches the authored [`FontQuery`] stack to search before general fallback.
    pub const fn with_font(mut self, font: &'a FontQuery) -> Self {
        self.font = Some(font);
        self
    }

    /// Attaches the located base face (supplies fallback style/origin and is excluded).
    pub const fn with_base(mut self, base: &'a LocatedFace) -> Self {
        self.base = Some(base);
        self
    }

    /// Attaches a resolved base face (supplies fallback style/origin and is excluded).
    pub const fn with_resolved_base(mut self, base: &'a ResolvedFace) -> Self {
        self.resolved_base = Some(base);
        self
    }

    /// Excludes already-tried [`LocatedFace`] handles from matching again.
    pub const fn with_excluded(mut self, excluded: &'a [&'a LocatedFace]) -> Self {
        self.excluded = excluded;
        self
    }

    /// Excludes already-tried [`InstanceKey`] handles from matching again.
    pub const fn with_excluded_instances(mut self, excluded: &'a [InstanceKey]) -> Self {
        self.excluded_instances = excluded;
        self
    }

    /// Overrides the BCP 47 language tag for native fallback ranking.
    pub const fn with_language(mut self, language: &'a str) -> Self {
        self.language = Some(language);
        self
    }

    /// Sets the paragraph/run text direction (used for RTL bidi mirroring).
    pub const fn with_direction(mut self, direction: TextDirection) -> Self {
        self.direction = direction;
        self
    }

    pub(crate) fn base_metadata(&self) -> Option<&'a FaceMetadata> {
        self.base
            .map(LocatedFace::metadata)
            .or_else(|| self.resolved_base.map(ResolvedFace::metadata))
    }

    pub(crate) fn excludes_located(&self, candidate: &LocatedFace) -> bool {
        if self.base.is_some_and(|base| candidate.is_same_face(base)) {
            return true;
        }
        if self
            .excluded
            .iter()
            .any(|excluded| candidate.is_same_face(excluded))
        {
            return true;
        }
        if let Some(resolved_base) = self.resolved_base
            && candidate.matches_resolved_face(resolved_base)
        {
            return true;
        }
        self.excluded_instances
            .iter()
            .any(|key| candidate.matches_resolved_instance(key))
    }

    #[cfg(feature = "cluster-fallback")]
    pub(crate) fn glyph_fallback(&self) -> GlyphFallback<'a> {
        GlyphFallback {
            #[cfg(all(
                feature = "platform-query",
                not(target_family = "wasm"),
                any(
                    windows,
                    target_vendor = "apple",
                    all(target_os = "linux", not(target_env = "ohos")),
                    target_os = "freebsd",
                    target_os = "android"
                )
            ))]
            font: self.font,
            text: self.text,
            language: self
                .language
                .or_else(|| self.font.and_then(|font| font.language.as_deref())),
            rtl: self.direction == TextDirection::RightToLeft,
            require_exact_variation: false,
        }
    }
}

#[cfg(feature = "cluster-fallback")]
#[derive(Clone, Copy)]
pub(crate) struct GlyphFallback<'a> {
    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    pub(crate) font: Option<&'a FontQuery>,
    pub(crate) text: &'a str,
    pub(crate) language: Option<&'a str>,
    pub(crate) rtl: bool,
    pub(crate) require_exact_variation: bool,
}

#[cfg(feature = "cluster-fallback")]
impl GlyphFallback<'_> {
    pub(crate) const fn with_exact_variation(mut self, require_exact_variation: bool) -> Self {
        self.require_exact_variation = require_exact_variation;
        self
    }
}

#[cfg(all(feature = "cluster-fallback", test))]
impl<'a> From<&'a str> for GlyphFallback<'a> {
    fn from(text: &'a str) -> Self {
        ClusterQuery::new(text).glyph_fallback()
    }
}

#[cfg(feature = "cluster-fallback")]
impl GlyphFallback<'_> {
    pub(crate) fn scalar(self) -> Option<char> {
        let mut chars = self.text.chars();
        let first = chars.next()?;
        chars.next().is_none().then_some(first)
    }

    #[cfg(all(
        feature = "platform-query",
        not(target_family = "wasm"),
        any(
            windows,
            target_vendor = "apple",
            all(target_os = "linux", not(target_env = "ohos")),
            target_os = "freebsd",
            target_os = "android"
        )
    ))]
    pub(crate) fn style(self, base: Option<&FaceMetadata>) -> (FontWeight, FontStretch, FontStyle) {
        if let Some(font) = self.font {
            (font.weight, font.stretch, font.style)
        } else if let Some(base) = base {
            (base.weight, base.stretch, base.style)
        } else {
            (
                FontWeight::default(),
                FontStretch::default(),
                FontStyle::default(),
            )
        }
    }
}

/// How a match entered the registry.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatchSource {
    Explicit,
    SystemScan,
    Platform,
}

/// Variation-selector (`cmap` format 14) match quality for a cluster containing UVS/IVS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VariationMatch {
    /// Every variation sequence in the cluster matched `cmap` format 14 and at least one
    /// mapped to a dedicated non-default glyph.
    ExactVariant,
    /// Every variation sequence in the cluster matched a `cmap` format 14 default sequence.
    DefaultSequence,
    /// At least one variation sequence in the cluster lacked a `cmap` format 14 declaration
    /// and degraded to the face's nominal base glyph.
    DegradedBase,
}

/// The selected face and family matching evidence.
#[derive(Debug, Clone)]
pub struct FontMatch {
    pub face: ResolvedFace,
    pub source: MatchSource,
    pub family_fallback_used: bool,
    /// Present when a cluster fallback query contained one or more Unicode variation sequences
    /// (`U+FE00..=U+FE0F` or `U+E0100..=U+E01EF`).
    pub variation_match: Option<VariationMatch>,
}

impl FontMatch {
    /// Computes synthetic bold/oblique hints for this matched face against `query`.
    pub fn synthetic_style(&self, query: &FontQuery) -> SyntheticStyle {
        self.face.synthetic_style_for(query.weight, query.style)
    }

    /// Computes synthetic bold/oblique hints for this matched face against an explicit
    /// weight and style.
    pub fn synthetic_style_for(
        &self,
        requested_weight: FontWeight,
        requested_style: FontStyle,
    ) -> SyntheticStyle {
        self.face
            .synthetic_style_for(requested_weight, requested_style)
    }
}

/// Emoji vs. monochrome text presentation preference derived from a cluster's Unicode controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresentationPreference {
    Neutral,
    /// Explicit `U+FE0E` (VS15 Text Presentation Selector).
    Text,
    /// Explicit `U+FE0F` (VS16 Emoji Presentation Selector), ZWJ (`U+200D`),
    /// Fitzpatrick skin-tone modifiers (`U+1F3FB..=U+1F3FF`), or keycap (`U+20E3`).
    Emoji,
}

pub(crate) fn presentation_preference(text: &str) -> PresentationPreference {
    let mut saw_text = false;
    for ch in text.chars() {
        match ch {
            '\u{FE0F}' | '\u{200D}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{20E3}' => {
                return PresentationPreference::Emoji;
            }
            '\u{FE0E}' => saw_text = true,
            _ => {}
        }
    }
    if saw_text {
        PresentationPreference::Text
    } else {
        PresentationPreference::Neutral
    }
}

/// Lower rank is preferred during cluster fallback candidate ordering.
pub(crate) const fn presentation_rank(
    preference: PresentationPreference,
    color_tables: ColorTableFlags,
) -> u8 {
    match preference {
        PresentationPreference::Neutral => 0,
        PresentationPreference::Text => {
            if !color_tables.is_color() {
                0
            } else if color_tables.is_vector_color() && !color_tables.is_bitmap_color() {
                1
            } else {
                2
            }
        }
        PresentationPreference::Emoji => {
            if color_tables.is_color() {
                0
            } else {
                1
            }
        }
    }
}

/// CSS Fonts 4 orders width, style, then weight. The caller preserves input order on ties.
pub(crate) fn style_rank(
    weight: f32,
    width: f32,
    style: FontStyle,
    candidate_weight: f32,
    candidate_width: f32,
    candidate_style: FontStyle,
) -> (bool, u32, usize, u8, u32) {
    let style_order = match style {
        FontStyle::Normal => [FontStyle::Normal, FontStyle::Oblique, FontStyle::Italic],
        FontStyle::Italic => [FontStyle::Italic, FontStyle::Oblique, FontStyle::Normal],
        FontStyle::Oblique => [FontStyle::Oblique, FontStyle::Italic, FontStyle::Normal],
    };
    let other_direction = if width <= 100.0 {
        candidate_width > width
    } else {
        candidate_width < width
    };
    let style_rank = style_order
        .iter()
        .position(|&style| style == candidate_style)
        .unwrap_or(3);
    let weight_group = if (400.0..=500.0).contains(&weight) {
        if (weight..=500.0).contains(&candidate_weight) {
            0
        } else if candidate_weight < weight {
            1
        } else {
            2
        }
    } else {
        u8::from(if weight < 400.0 {
            candidate_weight > weight
        } else {
            candidate_weight < weight
        })
    };
    (
        other_direction,
        (candidate_width - width).abs().to_bits(),
        style_rank,
        weight_group,
        (candidate_weight - weight).abs().to_bits(),
    )
}

pub(crate) fn missing_preferred_axes(
    preferred_axes: &[[u8; 4]],
    available: &[crate::face::VariationAxis],
) -> usize {
    preferred_axes
        .iter()
        .filter(|tag| !available.iter().any(|axis| axis.tag == **tag))
        .count()
}

pub(crate) fn ranked_style(
    query: &FontQuery,
    metadata: &FaceMetadata,
) -> (bool, usize, bool, u32, u8, u8, u32) {
    let (other_direction, width_diff, style_rank, weight_group, weight_diff) = style_rank(
        f32::from(query.weight.0),
        query.stretch.percentage(),
        query.style,
        f32::from(metadata.weight.0),
        metadata.stretch.percentage(),
        metadata.style,
    );
    if query.preferred_axes.is_empty() {
        // Exact CSS Fonts 4 ordering: width, style, weight.
        (
            false,
            0,
            other_direction,
            width_diff,
            style_rank as u8,
            weight_group,
            weight_diff,
        )
    } else {
        // When custom OpenType axes are requested, preserve exact slant match before preferring
        // faces that expose the requested axes, then tie-break in exact CSS Fonts 4 order.
        let missing = missing_preferred_axes(&query.preferred_axes, &metadata.variation_axes);
        (
            style_rank > 0,
            missing,
            other_direction,
            width_diff,
            style_rank as u8,
            weight_group,
            weight_diff,
        )
    }
}

pub(crate) fn generic_rank(generic: GenericFamily, metadata: &FaceMetadata) -> Option<u8> {
    use crate::face::FontClassification as Class;
    let class = metadata.classification;
    if !class.allows_implicit_text() {
        return None;
    }
    let monospaced = metadata.monospaced || class == Class::Monospace;
    let rank = match generic {
        GenericFamily::Serif if class == Class::Serif && !monospaced => 0,
        GenericFamily::SansSerif | GenericFamily::SystemUi
            if class == Class::Sans && !monospaced =>
        {
            0
        }
        GenericFamily::Serif | GenericFamily::SansSerif | GenericFamily::SystemUi
            if class == Class::Unclassified && !monospaced =>
        {
            1
        }
        GenericFamily::Monospace if monospaced => 0,
        GenericFamily::Cursive | GenericFamily::Fantasy => 0,
        _ => 2,
    };
    Some(rank)
}

pub(crate) fn choose_family<'a>(
    metadata: impl Iterator<Item = &'a FaceMetadata> + Clone,
    family: &FamilyName,
    query: &FontQuery,
    control: &dyn crate::control::Checkpoint,
    stage: crate::control::Stage,
) -> Result<Option<usize>, crate::Error> {
    let mut best = None;
    visit_family(metadata, family, control, stage, |index, face| {
        let rank = ranked_style(query, face);
        if best.is_none_or(|(_, current)| rank < current) {
            best = Some((index, rank));
        }
    })?;
    Ok(best.map(|(index, _)| index))
}

pub(crate) fn visit_family<'a>(
    metadata: impl Iterator<Item = &'a FaceMetadata> + Clone,
    family: &FamilyName,
    control: &dyn crate::control::Checkpoint,
    stage: crate::control::Stage,
    mut visit: impl FnMut(usize, &'a FaceMetadata),
) -> Result<(), crate::Error> {
    let (name, implicit) = match family {
        FamilyName::Named(name) => (name.as_str(), false),
        FamilyName::SystemUiAlias(name) => (name.as_str(), true),
        FamilyName::Generic(generic) => {
            let mut best = None;
            for face in metadata.clone() {
                control.check(stage)?;
                if let Some(rank) = generic_rank(*generic, face)
                    && best.is_none_or(|(current, _)| rank < current)
                {
                    best = Some((rank, face));
                    if rank == 0 {
                        break;
                    }
                }
            }
            let Some((_, face)) = best else {
                return Ok(());
            };
            (face.family().unwrap_or_default(), true)
        }
    };
    for (index, face) in metadata.enumerate() {
        control.check(stage)?;
        if face.matches_family(name) && (!implicit || face.classification.allows_implicit_text()) {
            visit(index, face);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{FamilyName, FontQuery, GenericFamily};
    use crate::preset::{CjkFallbackPreset, CjkScript, DisplayDensity, TargetPlatform};

    #[test]
    fn with_cjk_fallback_appends_preset_families_deduplicating_case_insensitively() {
        let preset = CjkFallbackPreset::new(TargetPlatform::Windows, DisplayDensity::Standard);
        let query = FontQuery::new(["Inter", "microsoft yahei"]).with_cjk_fallback(
            CjkScript::SimplifiedChinese,
            GenericFamily::SansSerif,
            preset,
        );
        assert_eq!(query.language, None);
        let names: Vec<&str> = query
            .families
            .iter()
            .filter_map(|family| match family {
                FamilyName::Named(name) => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names[0], "Inter");
        assert_eq!(names[1], "microsoft yahei");
        assert_eq!(
            names
                .iter()
                .filter(|name| name.eq_ignore_ascii_case("Microsoft YaHei"))
                .count(),
            1
        );
        assert!(names.contains(&"DengXian"));
        assert!(names.contains(&"Noto Sans CJK SC"));

        // Re-applying the same preset does not duplicate entries, while a `SystemUiAlias`
        // with the same spelling does NOT suppress adding the explicit named fallback.
        let alias_query = FontQuery::new([FamilyName::SystemUiAlias("Microsoft YaHei".to_owned())])
            .with_cjk_fallback(
                CjkScript::SimplifiedChinese,
                GenericFamily::SansSerif,
                preset,
            )
            .with_cjk_fallback(
                CjkScript::SimplifiedChinese,
                GenericFamily::SansSerif,
                preset,
            );
        assert_eq!(
            alias_query
                .families
                .iter()
                .filter(|f| matches!(f, FamilyName::Named(n) if n == "Microsoft YaHei"))
                .count(),
            1
        );
        assert!(matches!(
            &alias_query.families[0],
            FamilyName::SystemUiAlias(name) if name == "Microsoft YaHei"
        ));
    }

    #[test]
    fn presentation_preference_and_rank_separate_vs15_text_and_vs16_zwj_emoji() {
        use super::{PresentationPreference, presentation_preference, presentation_rank};
        use crate::face::ColorTableFlags;

        assert_eq!(
            presentation_preference("A"),
            PresentationPreference::Neutral
        );
        assert_eq!(
            presentation_preference("\u{2764}\u{FE0E}"),
            PresentationPreference::Text
        );
        assert_eq!(
            presentation_preference("\u{2764}\u{FE0F}"),
            PresentationPreference::Emoji
        );
        assert_eq!(
            presentation_preference("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"),
            PresentationPreference::Emoji
        );
        assert_eq!(
            presentation_preference("\u{1F44B}\u{1F3FD}"),
            PresentationPreference::Emoji
        );
        assert_eq!(
            presentation_preference("1\u{20E3}"),
            PresentationPreference::Emoji
        );

        let mono = ColorTableFlags::NONE;
        let vector_color = ColorTableFlags::COLR | ColorTableFlags::CPAL;
        let bitmap_color = ColorTableFlags::SBIX;
        assert!(
            presentation_rank(PresentationPreference::Text, mono)
                < presentation_rank(PresentationPreference::Text, vector_color)
        );
        assert!(
            presentation_rank(PresentationPreference::Text, vector_color)
                < presentation_rank(PresentationPreference::Text, bitmap_color)
        );
        assert!(
            presentation_rank(PresentationPreference::Emoji, bitmap_color)
                < presentation_rank(PresentationPreference::Emoji, mono)
        );
        assert!(
            presentation_rank(PresentationPreference::Emoji, vector_color)
                < presentation_rank(PresentationPreference::Emoji, mono)
        );
    }
}
