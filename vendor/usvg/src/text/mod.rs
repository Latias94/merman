// Copyright 2024 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::sync::Arc;

use crate::{Font, FontVariation, Text};

pub(crate) mod cache;
#[cfg(all(feature = "system-fonts", not(target_arch = "wasm32")))]
pub use cache::load_shared_font_file;
#[cfg(feature = "fontdb")]
pub use cache::load_shared_font_source;
pub(crate) mod flatten;

mod colr;
#[cfg(feature = "fontdb")]
mod fontdb;
/// Provides access to the layout of a text node.
pub mod layout;

#[cfg(feature = "fontdb")]
pub use self::fontdb::FontdbResolver;

/// The ID of a glyph within a font.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct GlyphId(pub u32);

impl From<GlyphId> for skrifa::raw::types::GlyphId {
    fn from(value: GlyphId) -> Self {
        Self::new(value.0)
    }
}

/// Checks the syntax of a BCP 47 tag (RFC 5646, sections 2.1 and 2.2).
/// Language selection does not require looking up subtags in the IANA registry.
pub(crate) fn is_language_tag(tag: &str) -> bool {
    // These grandfathered tags are the exceptions to the regular grammar.
    const IRREGULAR: &[&str] = &[
        "en-GB-oed",
        "i-ami",
        "i-bnn",
        "i-default",
        "i-enochian",
        "i-hak",
        "i-klingon",
        "i-lux",
        "i-mingo",
        "i-navajo",
        "i-pwn",
        "i-tao",
        "i-tay",
        "i-tsu",
        "sgn-BE-FR",
        "sgn-BE-NL",
        "sgn-CH-DE",
    ];
    let alpha = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let mut parts = tag.split('-').peekable();
    if !parts
        .clone()
        .all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return false;
    }
    let language = parts.next().unwrap();
    if language.eq_ignore_ascii_case("x") {
        return parts.peek().is_some();
    }
    if parts.peek().is_none() {
        return language.len() >= 2 && alpha(language);
    }
    if IRREGULAR.iter().any(|s| s.eq_ignore_ascii_case(tag)) {
        return true;
    }
    if language.len() < 2 || !alpha(language) {
        return false;
    }
    if language.len() <= 3 {
        for _ in 0..3 {
            if parts.next_if(|s| s.len() == 3 && alpha(s)).is_none() {
                break;
            }
        }
    }
    // The optional script must precede the optional region.
    parts.next_if(|s| s.len() == 4 && alpha(s));
    parts.next_if(|s| {
        (s.len() == 2 && alpha(s)) || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
    });

    // Variants and extension singletons must each be unique within the tag.
    let mut seen = std::collections::HashSet::new();
    while let Some(variant) =
        parts.next_if(|s| s.len() >= 5 || (s.len() == 4 && s.as_bytes()[0].is_ascii_digit()))
    {
        if !seen.insert(variant.to_ascii_lowercase()) {
            return false;
        }
    }
    while let Some(singleton) = parts.next() {
        if singleton.eq_ignore_ascii_case("x") {
            return parts.peek().is_some();
        }
        if singleton.len() != 1
            || !seen.insert(singleton.to_ascii_lowercase())
            || parts.next_if(|s| s.len() >= 2).is_none()
        {
            return false;
        }
        while parts.next_if(|s| s.len() >= 2).is_some() {}
    }
    true
}

/// Identifies a font face within a [`FontResolver`].
///
/// Keys are chosen by the resolver. A key must refer to the same face for as
/// long as the resolver is used.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontKey(pub u64);

/// A selected physical face, its relative size, and its native OpenType design coordinates.
///
/// The tuple contains the face key in the resolver, a positive finite scale
/// relative to the authored size, and the selected coordinates before SVG styling.
pub type FontInstance = (FontKey, f32, Vec<FontVariation>);

/// The data of a font face.
#[derive(Clone)]
pub struct FontData {
    /// The font file.
    pub data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    /// The index of the face within a font collection, or 0.
    pub index: u32,
}

impl FontData {
    /// Creates font data from a font file and the index of a face in it.
    pub fn new(data: impl AsRef<[u8]> + Send + Sync + 'static, index: u32) -> Self {
        Self {
            data: Arc::new(data),
            index,
        }
    }

    /// Returns the font file.
    pub fn as_bytes(&self) -> &[u8] {
        (*self.data).as_ref()
    }
}

impl std::fmt::Debug for FontData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontData")
            .field("len", &self.as_bytes().len())
            .field("index", &self.index)
            .finish()
    }
}

/// Selects and loads the fonts used by `<text>` elements.
///
/// Fonts are only requested once text needs them, so a resolver can defer
/// expensive work like loading system fonts until then.
pub trait FontResolver {
    /// Selects the face to use for a font specification.
    ///
    /// If this returns `None`, text using `font` is not rendered.
    fn select_font(&self, font: &Font) -> Option<FontKey>;

    /// Selects a face to fall back to for `c`, which none of the faces in
    /// `used` supports.
    ///
    /// `used` lists the faces already tried, starting with the face selected
    /// for `font`. The returned face should support `c` and match the style of
    /// that first face as closely as possible. Returning `None` or a face from
    /// `used` ends the fallback for the remaining characters.
    fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey>;

    /// Returns the data of a face returned by one of the selection methods.
    ///
    /// This is called at most once per face for each parsed tree. If this
    /// returns `None`, the face is not used.
    fn load(&self, key: FontKey) -> Option<FontData>;

    /// Default BCP 47 language for untagged `<text>` elements.
    fn default_language(&self) -> Option<&str> {
        None
    }

    /// Instance-aware primary face selector (supersedes [`Self::select_font`] when overridden).
    fn select_font_instance(&self, font: &Font) -> Option<FontInstance> {
        self.select_font(font).map(|key| (key, 1.0, Vec::new()))
    }

    /// Cluster- and instance-aware fallback selector.
    ///
    /// Receives the authored font, cluster text, effective language, RTL flag, and previous
    /// selections in order starting with the primary instance.
    /// The default implementation delegates to [`Self::select_fallback`] on the first scalar.
    fn select_cluster_fallback(
        &self,
        font: &Font,
        text: &str,
        _language: Option<&str>,
        _rtl: bool,
        used: &[FontInstance],
    ) -> Option<FontInstance> {
        let ch = text.chars().next()?;
        let keys: Vec<FontKey> = used.iter().map(|(key, _, _)| *key).collect();
        self.select_fallback(ch, font, &keys)
            .filter(|key| !keys.contains(key))
            .map(|key| (key, 1.0, Vec::new()))
    }

    /// Returns `true` when the resolver provides custom cluster/instance fallback logic
    /// and does not rely on cross-run deferred scalar fallback caching.
    fn uses_cluster_fallback(&self) -> bool {
        false
    }
}

impl std::fmt::Debug for dyn FontResolver + '_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FontResolver { .. }")
    }
}

/// Convert a text into its paths. This is done in two steps:
/// 1. We convert the text into glyphs and position them according to the rules specified
///    in the SVG specification. While doing so, we also calculate the text bbox (which
///    is not based on the outlines of a glyph, but instead the glyph metrics as well
///    as decoration spans).
/// 2. We convert all of the positioned glyphs into outlines.
#[allow(clippy::too_many_arguments)]
pub(crate) fn convert(
    text: &mut Text,
    resolver: &dyn FontResolver,
    resource_options: &crate::Options,
    _resource_resolvers: &crate::Resolvers,
    budget: &std::rc::Rc<crate::parser::ParseBudget>,
    limit_exceeded: &mut bool,
    fonts: &mut cache::FontCache,
    probe_end_anchor: bool,
    omissions: &mut crate::TextFontOmissions,
) -> Option<Option<f32>> {
    let (layout, end) = layout::layout_text(
        text,
        resolver,
        budget,
        limit_exceeded,
        fonts,
        probe_end_anchor,
        omissions,
    )?;
    for glyph in layout.spans.iter().flat_map(|span| &span.positioned_glyphs) {
        fonts.mark_used(glyph.font);
    }
    text.layouted = layout.spans;
    text.bounding_box = layout.bbox.to_rect();
    text.abs_bounding_box = layout.bbox.transform(text.abs_transform)?.to_rect();

    let (group, stroke_bbox) = flatten::flatten(
        text.id.clone(),
        text.rendering_mode,
        text.abs_transform,
        &text.layouted,
        resource_options,
        budget,
        limit_exceeded,
        fonts,
    )?;
    text.flattened = Box::new(group);
    text.stroke_bounding_box = stroke_bbox.to_rect();
    text.abs_stroke_bounding_box = stroke_bbox.transform(text.abs_transform)?.to_rect();

    let end_x = end.and_then(|end| {
        end.bbox.transform(text.abs_transform)?;
        // The legacy probe also required the second text to survive outline conversion.
        let (_, stroke_bbox) = flatten::flatten(
            text.id.clone(),
            text.rendering_mode,
            text.abs_transform,
            &end.spans,
            resource_options,
            budget,
            limit_exceeded,
            fonts,
        )?;
        stroke_bbox.transform(text.abs_transform)?;
        Some(end.bbox.x())
    });
    Some(end_x)
}
