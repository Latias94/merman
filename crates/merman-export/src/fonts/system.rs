//! Merman's font family preferences over an indexed fonttide catalog.

use super::FxBuildHasher;
use fonttide::{
    Catalog, CatalogFace, ContentDigest, FaceMetadata, FontClassification, FontStretch, FontStyle,
};
use std::collections::HashMap;
use unicase::UniCase;
use usvg::fontdb::{Database, FaceInfo, Family};

const GENERICS: [Family<'static>; 5] = [
    Family::Serif,
    Family::SansSerif,
    Family::Monospace,
    Family::Cursive,
    Family::Fantasy,
];

pub(super) struct SystemSelection {
    generics: [String; GENERICS.len()],
    catalog_fingerprint: ContentDigest,
    exact_families: HashMap<String, Vec<usize>, FxBuildHasher>,
    folded_canonical_family: HashMap<UniCase<String>, String, FxBuildHasher>,
    implicit_generic_fallback: [Option<usize>; GENERICS.len()],
}

#[derive(Clone, Copy)]
struct Style {
    weight: u16,
    stretch: FontStretch,
    style: FontStyle,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            weight: 400,
            stretch: FontStretch::Normal,
            style: FontStyle::Normal,
        }
    }
}

impl Style {
    fn rank(self, face: &FaceMetadata) -> (bool, u16, usize, u8, u16) {
        let stretch = self.stretch.to_number();
        let width = face.stretch.to_number();
        let other_side = if stretch <= 5 {
            width > stretch
        } else {
            width < stretch
        };
        let style_order = match self.style {
            FontStyle::Normal => [FontStyle::Normal, FontStyle::Oblique, FontStyle::Italic],
            FontStyle::Italic => [FontStyle::Italic, FontStyle::Oblique, FontStyle::Normal],
            FontStyle::Oblique => [FontStyle::Oblique, FontStyle::Italic, FontStyle::Normal],
        };
        let style = style_order
            .iter()
            .position(|style| *style == face.style)
            .unwrap();
        let weight = self.weight;
        let candidate = face.weight.0;
        // Preserve the 450 cutoff used by fontdb for requests between 400 and 500.
        let weight_rank = if weight == candidate {
            0
        } else if ((400..450).contains(&weight) && candidate == 500)
            || ((450..=500).contains(&weight) && candidate == 400)
        {
            1
        } else if (weight <= 500) == (candidate < weight) {
            2
        } else {
            3
        };
        (
            other_side,
            width.abs_diff(stretch),
            style,
            weight_rank,
            weight.abs_diff(candidate),
        )
    }
}

fn generic_fallback_rank(index: usize, metadata: &FaceMetadata) -> u8 {
    match index {
        0 if !metadata.monospaced && metadata.classification == FontClassification::Serif => 0,
        1 if !metadata.monospaced && metadata.classification == FontClassification::Sans => 0,
        0 | 1
            if !metadata.monospaced
                && metadata.classification == FontClassification::Unclassified =>
        {
            1
        }
        2 if metadata.monospaced || metadata.classification == FontClassification::Monospace => 0,
        3 | 4 => 0,
        _ => 2,
    }
}

impl SystemSelection {
    pub(super) fn new(catalog: &Catalog, explicit: &Database) -> Self {
        let mut exact_families: HashMap<String, Vec<usize>, FxBuildHasher> = HashMap::default();
        let mut folded_canonical_family: HashMap<UniCase<String>, String, FxBuildHasher> =
            HashMap::default();
        let mut best_generic: [Option<(u8, usize)>; GENERICS.len()] = [None; GENERICS.len()];

        for (position, face) in catalog.faces().enumerate() {
            let metadata = face.metadata();
            for family in &metadata.families {
                let positions = exact_families.entry(family.name.clone()).or_default();
                if positions.last().copied() != Some(position) {
                    positions.push(position);
                }
                folded_canonical_family
                    .entry(UniCase::new(family.name.clone()))
                    .or_insert_with(|| family.name.clone());
            }
            if metadata.classification.allows_implicit_text() {
                for (index, slot) in best_generic.iter_mut().enumerate() {
                    let rank = generic_fallback_rank(index, metadata);
                    if slot.is_none_or(|(best_rank, _)| rank < best_rank) {
                        *slot = Some((rank, position));
                    }
                }
            }
        }

        let mut selection = Self {
            generics: GENERICS.map(|family| explicit.family_name(&family).to_owned()),
            catalog_fingerprint: catalog.fingerprint(),
            exact_families,
            folded_canonical_family,
            implicit_generic_fallback: best_generic.map(|slot| slot.map(|(_, pos)| pos)),
        };
        selection.generics = std::array::from_fn(|index| {
            selection
                .generic(catalog, index, Style::default())
                .and_then(|face| face.metadata().family())
                .unwrap_or("__merman_no_implicit_text_font__")
                .to_owned()
        });
        selection
    }

    pub(super) fn default_family(&self, catalog: &Catalog) -> Option<String> {
        [1, 0]
            .into_iter()
            .find_map(|index| self.generic(catalog, index, Style::default()))
            .and_then(|face| face.metadata().family().map(str::to_owned))
    }

    pub(super) fn select<'a>(
        &self,
        catalog: &'a Catalog,
        font: &usvg::Font,
    ) -> Option<(CatalogFace<'a>, bool)> {
        let style = Style {
            weight: font.weight(),
            stretch: super::stretch(font.stretch().into()),
            style: super::style(font.style().into()),
        };
        font.families()
            .iter()
            .find_map(|family| match family {
                usvg::FontFamily::Named(name) => self.named(catalog, name, style),
                usvg::FontFamily::Serif => self.generic(catalog, 0, style),
                usvg::FontFamily::SansSerif => self.generic(catalog, 1, style),
                usvg::FontFamily::Monospace => self.generic(catalog, 2, style),
                usvg::FontFamily::Cursive => self.generic(catalog, 3, style),
                usvg::FontFamily::Fantasy => self.generic(catalog, 4, style),
            })
            .map(|face| (face, false))
            .or_else(|| self.generic(catalog, 0, style).map(|face| (face, true)))
    }

    fn named<'a>(&self, catalog: &'a Catalog, name: &str, style: Style) -> Option<CatalogFace<'a>> {
        if name.is_empty() {
            return None;
        }
        if let Some(face) = self.family(catalog, name, style) {
            return Some(face);
        }
        if catalog.fingerprint() == self.catalog_fingerprint {
            let canonical = self
                .folded_canonical_family
                .get(&UniCase::new(name.to_owned()))?;
            return self.family(catalog, canonical, style);
        }
        let canonical = catalog
            .faces()
            .flat_map(|face| &face.metadata().families)
            .find(|family| unicase::eq(family.name.as_str(), name))?;
        self.family(catalog, &canonical.name, style)
    }

    fn family<'a>(
        &self,
        catalog: &'a Catalog,
        name: &str,
        style: Style,
    ) -> Option<CatalogFace<'a>> {
        if catalog.fingerprint() == self.catalog_fingerprint {
            let positions = self.exact_families.get(name)?;
            return positions
                .iter()
                .filter_map(|&position| catalog.face(position))
                .min_by_key(|face| style.rank(face.metadata()));
        }
        catalog
            .faces()
            .filter(|face| {
                face.metadata()
                    .families
                    .iter()
                    .any(|family| family.name == name)
            })
            .min_by_key(|face| style.rank(face.metadata()))
    }

    fn generic<'a>(
        &self,
        catalog: &'a Catalog,
        index: usize,
        style: Style,
    ) -> Option<CatalogFace<'a>> {
        let implicit =
            |face: &CatalogFace<'_>| face.metadata().classification.allows_implicit_text();
        if let Some(face) = self
            .family(catalog, &self.generics[index], style)
            .filter(implicit)
        {
            return Some(face);
        }
        let face = if catalog.fingerprint() == self.catalog_fingerprint {
            let position = self.implicit_generic_fallback[index]?;
            catalog.face(position)?
        } else {
            catalog
                .faces()
                .filter(implicit)
                .min_by_key(|face| generic_fallback_rank(index, face.metadata()))?
        };
        face.metadata()
            .family()
            .and_then(|name| self.family(catalog, name, style).filter(implicit))
            .or(Some(face))
    }
}

pub(super) fn accepts_fallback(
    candidate: CatalogFace<'_>,
    base: &FaceInfo,
    excluded: &[FaceInfo],
) -> bool {
    let face = candidate.metadata();
    let style = super::fontdb_style(face.style);
    let stretch = super::fontdb_stretch(face.stretch);
    #[cfg(feature = "platform-font-query")]
    let eligible = face.classification != FontClassification::LastResort;
    #[cfg(not(feature = "platform-font-query"))]
    let eligible = face.classification.allows_implicit_text();
    eligible
        && (base.style == style || base.weight.0 == face.weight.0 || base.stretch == stretch)
        && !excluded.iter().any(|used| {
            used.index == candidate.face_index()
                && Some(used.post_script_name.as_str()) == face.post_script_name.as_deref()
                && used.style == style
                && used.stretch == stretch
                && used.weight.0 == face.weight.0
                && used
                    .families
                    .iter()
                    .map(|(name, _)| name)
                    .eq(face.families.iter().map(|family| &family.name))
        })
}

#[cfg(test)]
mod tests;
