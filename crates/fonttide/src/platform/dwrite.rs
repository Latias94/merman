//! DirectWrite family matching and cluster fallback over local physical font faces.

use crate::control::{Checkpoint, Stage};
use crate::coverage::{allows_font_tables, cluster};
use crate::error::Error as FontError;
use crate::face::{
    FaceMetadata, FamilyNameKind, FontStretch as Stretch, FontStyle as Style, FontWeight as Weight,
    LocalizedFamilyName, Variation as FontVariation,
};
use crate::names::Records;
use crate::platform::{
    AcceptFallback, DwriteFileIdentity, FamilyFace, FamilyQuery, MAX_FVAR_TABLE_BYTES,
    PlatformFace, PlatformFaceInfo, css_width, family_names, ranked_axis_faces, requested_generic,
};
use crate::query::{FamilyName, FontMatch, GlyphFallback, missing_preferred_axes, style_rank};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsString, c_void},
    ops::Range,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr,
    sync::OnceLock,
};
use ttf_parser::{cmap, fvar, maxp, name_id};
use unicase::UniCase;
use windows::Win32::Foundation::{
    DWRITE_E_FILEFORMAT, DWRITE_E_NOFONT, DWRITE_E_UNSUPPORTEDOPERATION, E_NOINTERFACE, E_NOTIMPL,
    E_POINTER,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_E_REMOTEFONT, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_ITALIC,
    DWRITE_FONT_AXIS_TAG_SLANT, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_TAG_WIDTH,
    DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_FACE_TYPE_CFF, DWRITE_FONT_FACE_TYPE_OPENTYPE_COLLECTION,
    DWRITE_FONT_FACE_TYPE_TRUETYPE, DWRITE_FONT_PROPERTY, DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
    DWRITE_FONT_STRETCH, DWRITE_FONT_STYLE, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_STYLE_OBLIQUE, DWRITE_FONT_WEIGHT, DWRITE_LOCALITY_LOCAL, DWRITE_READING_DIRECTION,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWRITE_READING_DIRECTION_RIGHT_TO_LEFT,
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory2, IDWriteFactory3, IDWriteFactory6,
    IDWriteFont, IDWriteFont3, IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace2,
    IDWriteFontFace5, IDWriteFontFaceReference1, IDWriteFontFallback, IDWriteFontFallback1,
    IDWriteFontFamily1, IDWriteFontFamily2, IDWriteFontSet, IDWriteLocalFontFileLoader,
    IDWriteNumberSubstitution, IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
};
use windows_core::{Error as WinError, Interface, OutRef, PCWSTR, Result as WinResult, implement};

#[derive(Clone)]
struct FallbackHandles {
    fallback: IDWriteFontFallback,
    modern: Option<IDWriteFontFallback1>,
}

pub(super) struct Catalog {
    factory: Option<IDWriteFactory>,
    collection: OnceLock<IDWriteFontCollection>,
    fallback: OnceLock<FallbackHandles>,
    localized_aliases: OnceLock<HashMap<UniCase<String>, Vec<u32>>>,
}

struct MappedRun {
    len: u32,
    face: Option<MatchedFace>,
    scale: f32,
}

enum MatchedFace {
    Classic(IDWriteFontFace),
    AxisMatched(IDWriteFontFace5),
}

impl MatchedFace {
    fn native(&self) -> &IDWriteFontFace {
        match self {
            Self::Classic(face) => face,
            Self::AxisMatched(face) => face,
        }
    }
}

impl Catalog {
    pub(super) fn new() -> Result<Self, FontError> {
        // SAFETY: The shared factory returns owned interfaces and receives writable out slots.
        let factory = unsafe {
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|error| failed("opening the shared factory", error))?
        };
        let collection = system_collection(&factory, false)?;
        let fallback = system_fallback(&factory)?;
        Ok(Self {
            factory: Some(factory),
            collection: OnceLock::from(collection),
            fallback: OnceLock::from(fallback),
            localized_aliases: OnceLock::new(),
        })
    }

    #[cfg(test)]
    fn from_interfaces(
        factory: Option<IDWriteFactory>,
        collection: IDWriteFontCollection,
        fallback: IDWriteFontFallback,
    ) -> Self {
        let modern = fallback.cast().ok();
        Self {
            factory,
            collection: OnceLock::from(collection),
            fallback: OnceLock::from(FallbackHandles { fallback, modern }),
            localized_aliases: OnceLock::new(),
        }
    }

    pub(super) fn for_operation(&self) -> Self {
        Self {
            factory: self.factory.clone(),
            collection: if self.factory.is_some() {
                OnceLock::new()
            } else {
                self.collection.clone()
            },
            fallback: if self.factory.is_some() {
                OnceLock::new()
            } else {
                self.fallback.clone()
            },
            localized_aliases: OnceLock::new(),
        }
    }

    pub(super) fn without_localized_aliases(&self) -> Self {
        Self {
            factory: self.factory.clone(),
            collection: self.collection.clone(),
            fallback: self.fallback.clone(),
            localized_aliases: OnceLock::new(),
        }
    }

    pub(super) fn refresh(&self) -> Result<(Self, bool), FontError> {
        let Some(factory) = &self.factory else {
            return Ok((
                Self {
                    factory: None,
                    collection: self.collection.clone(),
                    fallback: self.fallback.clone(),
                    localized_aliases: OnceLock::new(),
                },
                false,
            ));
        };
        let fresh_collection = system_collection(factory, true)?;
        let fresh_fallback = system_fallback(factory)?;
        let collection_changed = match self.collection.get() {
            Some(old) => {
                *old != fresh_collection
                    || unsafe { old.GetFontFamilyCount() != fresh_collection.GetFontFamilyCount() }
            }
            None => {
                let _ = self.collection.set(fresh_collection.clone());
                false
            }
        };
        let fallback_changed = match self.fallback.get() {
            Some(old) => old.fallback != fresh_fallback.fallback,
            None => {
                let _ = self.fallback.set(fresh_fallback.clone());
                false
            }
        };
        let changed = collection_changed || fallback_changed;
        Ok((
            Self {
                factory: Some(factory.clone()),
                collection: OnceLock::from(fresh_collection),
                fallback: OnceLock::from(fresh_fallback),
                localized_aliases: OnceLock::new(),
            },
            changed,
        ))
    }

    fn collection(&self) -> Result<&IDWriteFontCollection, FontError> {
        if let Some(collection) = self.collection.get() {
            return Ok(collection);
        }
        // Pin a successful refresh and allow a failed refresh to be retried.
        let collection = system_collection(self.factory.as_ref().ok_or_else(no_collection)?, true)?;
        Ok(self.collection.get_or_init(|| collection))
    }

    fn fallback_handles(&self) -> Result<&FallbackHandles, FontError> {
        if let Some(handles) = self.fallback.get() {
            return Ok(handles);
        }
        let handles = system_fallback(self.factory.as_ref().ok_or_else(no_collection)?)?;
        Ok(self.fallback.get_or_init(|| handles))
    }

    fn localized_family_indices(
        &self,
        collection: &IDWriteFontCollection,
        name: &str,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Vec<u32>, FontError> {
        let key = UniCase::new(name.to_owned());
        if let Some(aliases) = self.localized_aliases.get() {
            return Ok(aliases.get(&key).cloned().unwrap_or_default());
        }
        let limit = crate::budget::FontLimits::default().max_metadata_bytes;
        let mut metadata_used = 0usize;
        let mut map: HashMap<UniCase<String>, Vec<u32>> = HashMap::new();
        // SAFETY: The collection is immutable and every family/font handle stays scoped to its loop.
        let family_count = unsafe { collection.GetFontFamilyCount() };
        for family_index in 0..family_count {
            if family_index % 16 == 0 {
                control.check(stage)?;
            }
            // SAFETY: `family_index < family_count`.
            let Ok(family) = (unsafe { collection.GetFontFamily(family_index) }) else {
                continue;
            };
            let locality = family.cast::<IDWriteFontFamily1>().ok();
            // SAFETY: `family` is live.
            let font_count = unsafe { family.GetFontCount() };
            // Inspect every local member so aliases present only on secondary weights/styles are indexed.
            for member in 0..font_count {
                if member % 16 == 0 {
                    control.check(stage)?;
                }
                if locality.as_ref().is_some_and(
                    |fam| unsafe { fam.GetFontLocality(member) } != DWRITE_LOCALITY_LOCAL,
                ) {
                    continue;
                }
                // SAFETY: `member < font_count`.
                let Ok(font) = (unsafe { family.GetFont(member) }) else {
                    continue;
                };
                let Some(face) = local_font_face(&font)? else {
                    continue;
                };
                if let Some(table) = FontTable::read(&face, b"name")
                    && let Some(records) = Records::parse(table.bytes())
                {
                    let (localized_names, _) =
                        records.localized_families_bounded(0, limit, Some(control), stage)?;
                    for localized in localized_names {
                        if localized.name.is_empty() {
                            continue;
                        }
                        let alias_key = UniCase::new(localized.name);
                        let is_new_key = !map.contains_key(&alias_key);
                        let already_present = map
                            .get(&alias_key)
                            .is_some_and(|indices| indices.last().copied() == Some(family_index));
                        if already_present {
                            continue;
                        }
                        let added = if is_new_key {
                            size_of::<UniCase<String>>()
                                .saturating_add(size_of::<Vec<u32>>())
                                .saturating_add(alias_key.as_ref().len())
                                .saturating_add(size_of::<u32>())
                        } else {
                            size_of::<u32>()
                        };
                        metadata_used = metadata_used.saturating_add(added);
                        crate::budget::check_limit(
                            crate::budget::ResourceKind::MetadataBytes,
                            metadata_used,
                            limit,
                        )?;
                        map.entry(alias_key).or_default().push(family_index);
                    }
                }
            }
        }
        let aliases = self.localized_aliases.get_or_init(|| map);
        Ok(aliases.get(&key).cloned().unwrap_or_default())
    }

    #[cfg(test)]
    fn has_modern_fallback(&self) -> bool {
        self.fallback
            .get()
            .is_some_and(|handles| handles.modern.is_some())
    }

    #[cfg(test)]
    fn disable_modern_fallback(&mut self) {
        if let Some(handles) = self.fallback.get_mut() {
            handles.modern = None;
        }
    }

    pub(super) fn family_candidates(
        &self,
        query: &FamilyQuery,
        control: &dyn Checkpoint,
        remaining_coverage: &mut usize,
    ) -> Result<Vec<FamilyFace>, FontError> {
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        self.family_faces(
            &query.name,
            FaceStyle {
                weight: query.weight,
                stretch: query.stretch,
                style: query.style,
            },
            &query.preferred_axes,
            None,
            control,
            |native, path, face| {
                if seen.insert((path.clone(), face.index, variation_key(&face.variations))) {
                    candidates.push(FamilyFace {
                        candidate: face.into_file(path),
                        coverage: FamilyCoverage::read(native, remaining_coverage),
                    });
                }
                Ok(None)
            },
        )?;
        Ok(candidates)
    }

    pub(super) fn post_script_candidates(
        &self,
        post_script_name: &str,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FamilyFace>, FontError> {
        control.check(Stage::Query)?;
        if post_script_name.is_empty() || post_script_name.contains('\0') {
            return Ok(Vec::new());
        }
        let Some(factory) = &self.factory else {
            return Ok(Vec::new());
        };
        // SAFETY: `GetSystemFontSet` / `GetMatchingFonts2` borrow live COM interfaces and
        // NUL-terminated UTF-16 property strings for the duration of each call.
        let font_set: Option<IDWriteFontSet> = unsafe {
            if let Ok(factory6) = factory.cast::<IDWriteFactory6>() {
                match factory6.GetSystemFontSet(false) {
                    Ok(set) => Some(set.into()),
                    Err(error) if optional_api_unavailable(&error) => None,
                    Err(error) => return Err(failed("opening the system font set", error)),
                }
            } else if let Ok(factory3) = factory.cast::<IDWriteFactory3>() {
                match factory3.GetSystemFontSet() {
                    Ok(set) => Some(set),
                    Err(error) if optional_api_unavailable(&error) => None,
                    Err(error) => return Err(failed("opening the system font set", error)),
                }
            } else {
                None
            }
        };
        let Some(font_set) = font_set else {
            return Ok(Vec::new());
        };
        let wide: Vec<u16> = post_script_name.encode_utf16().chain([0]).collect();
        let property = DWRITE_FONT_PROPERTY {
            propertyId: DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
            propertyValue: PCWSTR::from_raw(wide.as_ptr()),
            localeName: PCWSTR::null(),
        };
        let matched = unsafe { font_set.GetMatchingFonts2(&[property]) }
            .map_err(|error| failed("matching PostScript font name", error))?;
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        let count = unsafe { matched.GetFontCount() };
        for index in 0..count {
            control.check(Stage::Query)?;
            let Some(reference) = candidate_result(
                unsafe { matched.GetFontFaceReference(index) },
                "reading a matched PostScript font reference",
            )?
            else {
                continue;
            };
            if unsafe { reference.GetLocality() } != DWRITE_LOCALITY_LOCAL {
                continue;
            }
            let face = if let Ok(reference1) = reference.cast::<IDWriteFontFaceReference1>() {
                unsafe { reference1.CreateFontFace() }.map(MatchedFace::AxisMatched)
            } else {
                unsafe { reference.CreateFontFace() }.map(|face| MatchedFace::Classic(face.into()))
            };
            let Some(face) = candidate_result(face, "opening a matched PostScript font face")?
            else {
                continue;
            };
            let Some((path, platform_face)) = file_face(&face, 1.0, None) else {
                continue;
            };
            let exact = platform_face.post_script_name.as_deref() == Some(post_script_name)
                || FontTable::read(face.native(), b"name").is_some_and(|table| {
                    crate::names::has_post_script_name(table.bytes(), post_script_name)
                });
            if !exact {
                continue;
            }
            if seen.insert((
                path.clone(),
                platform_face.index,
                variation_key(&platform_face.variations),
            )) {
                candidates.push(FamilyFace {
                    candidate: platform_face.into_file(path),
                    coverage: None,
                });
            }
        }
        Ok(candidates)
    }

    pub(super) fn family_face_infos(
        &self,
        family: &str,
        limits: &crate::budget::FontLimits,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, FontError> {
        let mut seen = HashSet::new();
        let mut infos = Vec::new();
        let mut metadata_used = 0usize;
        self.family_faces(
            family,
            FaceStyle {
                weight: Weight::NORMAL,
                stretch: Stretch::Normal,
                style: Style::Normal,
            },
            &[],
            None,
            control,
            |native, path, face| {
                if seen.insert((path.clone(), face.index)) {
                    let (weight, width, style) = rendered_style(native, &face.variations);
                    let mut families = match FontTable::read(native, b"name").and_then(|table| {
                        Records::parse(table.bytes()).map(|records| {
                            records.localized_families_bounded(
                                metadata_used,
                                limits.max_metadata_bytes,
                                Some(control),
                                Stage::Query,
                            )
                        })
                    }) {
                        Some(result) => {
                            let (parsed, next_used) = result?;
                            metadata_used = next_used;
                            parsed
                        }
                        None => Vec::new(),
                    };
                    if families.is_empty() {
                        families.push(LocalizedFamilyName {
                            name: face.family.clone(),
                            language: None,
                            kind: FamilyNameKind::Legacy,
                        });
                    }
                    infos.push(PlatformFaceInfo {
                        family: face.family,
                        families,
                        post_script_name: face.post_script_name,
                        path: Some(path),
                        face_index: Some(face.index),
                        weight: Weight(weight.round().clamp(1.0, 1000.0) as u16),
                        stretch: stretch_from_percentage(width),
                        style,
                        variation_axes: fvar_axis_tags(native),
                    });
                }
                Ok(None)
            },
        )?;
        Ok(infos)
    }

    fn family_faces(
        &self,
        name: &str,
        style: FaceStyle,
        preferred_axes: &[[u8; 4]],
        request: Option<GlyphFallback<'_>>,
        control: &dyn Checkpoint,
        mut visit: impl FnMut(
            &IDWriteFontFace,
            PathBuf,
            PlatformFace,
        ) -> Result<Option<FontMatch>, FontError>,
    ) -> Result<Option<FontMatch>, FontError> {
        let stage = if request.is_some() {
            Stage::Fallback
        } else {
            Stage::Query
        };
        control.check(stage)?;
        if name.is_empty() || name.contains('\0') {
            return Ok(None);
        }
        let name_utf16: Vec<_> = name.encode_utf16().chain([0]).collect();
        let collection = self.collection()?;
        let mut index = 0;
        let mut exists = Default::default();
        let mut candidates = Vec::new();
        let mut add = |matched: MatchedFace| {
            control.check(stage)?;
            if let Some((path, face)) = file_face(&matched, 1.0, request) {
                let (weight, width, slant) = rendered_style(matched.native(), &face.variations);
                let axis_tags = if preferred_axes.is_empty() {
                    Vec::new()
                } else {
                    fvar_axis_tags(matched.native())
                };
                candidates.push(((matched, path, face, axis_tags), weight, width, slant));
            }
            Ok::<_, FontError>(())
        };
        // SAFETY: The name is NUL terminated, output slots are writable, and the family/list
        // interfaces stay live while iterating indices within their reported counts.
        let (family_indices, via_alias) = unsafe {
            collection
                .FindFamilyName(
                    PCWSTR::from_raw(name_utf16.as_ptr()),
                    &mut index,
                    &mut exists,
                )
                .map_err(|error| failed("finding a font family", error))?;
            control.check(stage)?;
            if exists.as_bool() {
                (vec![index], false)
            } else {
                (
                    self.localized_family_indices(collection, name, control, stage)?,
                    true,
                )
            }
        };
        if family_indices.is_empty() {
            return Ok(None);
        }
        let mut add_checked = |matched: MatchedFace| {
            if via_alias {
                let has_name = FontTable::read(matched.native(), b"name").is_some_and(|table| {
                    Records::parse(table.bytes())
                        .is_some_and(|records| records.has_family_name(name))
                });
                if !has_name {
                    return Ok(());
                }
            }
            add(matched)
        };
        // SAFETY: Each index came from `FindFamilyName` or `0..GetFontFamilyCount()` on this
        // live immutable `IDWriteFontCollection`.
        unsafe {
            for index in family_indices {
                control.check(stage)?;
                let family = collection
                    .GetFontFamily(index)
                    .map_err(|error| failed("opening a font family", error))?;
                let modern = match family.cast::<IDWriteFontFamily2>() {
                    Ok(family) => match family.GetMatchingFonts(&style.axes()) {
                        Ok(list) => Some(list),
                        Err(error) if optional_api_unavailable(&error) => None,
                        Err(error) => return Err(failed("matching family axes", error)),
                    },
                    Err(_) => None,
                };
                if let Some(list) = modern {
                    // Keep the precise instances and use their native order to break CSS ties.
                    for index in 0..list.GetFontCount() {
                        control.check(stage)?;
                        if list.GetFontLocality(index) != DWRITE_LOCALITY_LOCAL {
                            continue;
                        }
                        let Some(reference) = candidate_result(
                            list.GetFontFaceReference(index),
                            "reading a matched font reference",
                        )?
                        else {
                            continue;
                        };
                        let face =
                            if let Ok(reference) = reference.cast::<IDWriteFontFaceReference1>() {
                                reference.CreateFontFace().map(MatchedFace::AxisMatched)
                            } else {
                                reference
                                    .CreateFontFace()
                                    .map(|face| MatchedFace::Classic(face.into()))
                            };
                        if let Some(face) =
                            candidate_result(face, "opening a matched font instance")?
                        {
                            add_checked(face)?;
                        }
                    }
                } else {
                    let locality = family.cast::<IDWriteFontFamily1>().ok();
                    for index in 0..family.GetFontCount() {
                        control.check(stage)?;
                        if locality.as_ref().is_some_and(|family| {
                            family.GetFontLocality(index) != DWRITE_LOCALITY_LOCAL
                        }) {
                            continue;
                        }
                        let Some(font) =
                            candidate_result(family.GetFont(index), "reading a family member")?
                        else {
                            continue;
                        };
                        if let Some(face) = local_font_face(&font)? {
                            add_checked(MatchedFace::Classic(face))?;
                        }
                    }
                }
            }
        }
        let ordered: Vec<_> = if preferred_axes.is_empty() {
            ranked_axis_faces(
                candidates,
                f32::from(style.weight.0),
                css_width(style.stretch),
                style.style,
            )
        } else {
            let requested_weight = f32::from(style.weight.0);
            let requested_width = css_width(style.stretch);
            candidates.sort_by_key(|((_, _, _, axis_tags), weight, width, slant)| {
                let rank = style_rank(
                    requested_weight,
                    requested_width,
                    style.style,
                    *weight,
                    *width,
                    *slant,
                );
                let missing = missing_preferred_axes(preferred_axes, axis_tags);
                (rank.2 > 0, missing, rank)
            });
            candidates.into_iter().map(|(item, ..)| item).collect()
        };
        for (matched, path, face, _) in ordered {
            control.check(stage)?;
            if let Some(selection) = visit(matched.native(), path, face)? {
                return Ok(Some(selection));
            }
        }
        control.check(stage)?;
        Ok(None)
    }

    pub(super) fn fallback(
        &self,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        hant_region: Option<&str>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_>,
    ) -> Result<Option<FontMatch>, FontError> {
        control.check(Stage::Fallback)?;
        let text: Vec<_> = request.text.encode_utf16().collect();
        let Ok(len @ 1..) = u32::try_from(text.len()) else {
            return Ok(None);
        };
        let locale: Vec<_> = request
            .language
            .unwrap_or_default()
            .encode_utf16()
            .chain([0])
            .collect();
        let source: IDWriteTextAnalysisSource = TextSource {
            text,
            locale,
            rtl: request.rtl,
        }
        .into();
        let inferred_family = if base.and_then(FaceMetadata::family).is_none() {
            requested_generic(request.font).and_then(|generic| {
                let collection = self.collection().ok()?;
                family_names(&FamilyName::Generic(generic), request.language, hant_region)
                    .into_iter()
                    .find(|candidate| {
                        let wide: Vec<_> = candidate.encode_utf16().chain([0]).collect();
                        let mut index = 0;
                        let mut exists = Default::default();
                        // SAFETY: `wide` is NUL-terminated and output slots are writable.
                        unsafe {
                            collection
                                .FindFamilyName(
                                    PCWSTR::from_raw(wide.as_ptr()),
                                    &mut index,
                                    &mut exists,
                                )
                                .is_ok()
                                && exists.as_bool()
                        }
                    })
                    .map(str::to_owned)
            })
        } else {
            None
        };
        let family = base
            .and_then(FaceMetadata::family)
            .or(inferred_family.as_deref())
            .filter(|name| !name.is_empty() && !name.contains('\0'))
            .map(|name| name.encode_utf16().chain([0]).collect::<Vec<_>>());
        let base_family = family.as_ref().map(|name| PCWSTR::from_raw(name.as_ptr()));
        let (weight, stretch, style) = request.style(base);
        let style = FaceStyle {
            weight,
            stretch,
            style,
        };
        let emoji = emoji_presentation(request.text);
        let mut seen = HashSet::new();
        let mut prepare = |native_face: &IDWriteFontFace, path: PathBuf, face: PlatformFace| {
            let emoji_family = face.family.to_ascii_lowercase().contains("emoji");
            let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            control.check(Stage::Fallback)?;
            if !seen.insert((
                key,
                face.index,
                variation_key(&face.variations),
                face.fallback_scale.to_bits(),
            )) {
                return Ok(None);
            }
            let presents_emoji = emoji_family
                || (emoji
                    && native_face.cast::<IDWriteFontFace2>().is_ok_and(|face| {
                        // SAFETY: The color-font query only borrows the live face.
                        unsafe { face.IsColorFont().as_bool() }
                    }));
            Ok::<_, FontError>(Some((face.into_file(path), presents_emoji)))
        };
        let mut deferred = Vec::new();
        let mut probe = |family, text: Range<u32>| {
            control.check(Stage::Fallback)?;
            let mapped = self.map(&source, text, family, style)?;
            control.check(Stage::Fallback)?;
            // A partial mapping still proposes a face. Preflight and acceptance use the
            // entire original request, not just the range passed to DirectWrite.
            if let Some(native) = mapped.face
                && let Some((path, face)) = file_face(&native, mapped.scale, Some(request))
                && let Some((candidate, presents_emoji)) = prepare(native.native(), path, face)?
            {
                if emoji != presents_emoji {
                    // Keep the native map eligible after the preferred presentation has been tried.
                    deferred.push(candidate);
                } else {
                    control.check(Stage::Admission)?;
                    return Ok((mapped.len, accept(candidate)?));
                }
            }
            Ok::<_, FontError>((mapped.len, None))
        };

        let no_family = PCWSTR::null();
        let mut probes = Vec::with_capacity(4);
        for family in base_family.into_iter().chain([no_family]) {
            let (mapped, selection) = probe(family, 0..len)?;
            if selection.is_some() {
                return Ok(selection);
            }
            if let Some(suffix) = unmapped_suffix(request.text, mapped, len)
                && !probes.contains(&suffix)
            {
                probes.push(suffix);
            }
        }
        let mut scalars = request
            .text
            .chars()
            .scan(0, |position, ch| {
                let start = *position;
                *position += ch.len_utf16() as u32;
                Some((ch, start..*position))
            })
            .filter(|(ch, range)| {
                !cluster::is_default_ignorable(*ch) && range.end - range.start < len
            });
        if let Some((_, first)) = scalars.next()
            && !probes.contains(&first)
        {
            probes.push(first);
        }
        if let Some((_, last)) = scalars.last()
            && !probes.contains(&last)
        {
            probes.push(last);
        }
        for range in probes {
            if let (_, Some(selection)) = probe(no_family, range)? {
                return Ok(Some(selection));
            }
        }

        let mut supplemental = |family, accept: &mut AcceptFallback<'_>| {
            self.family_faces(
                family,
                style,
                &[],
                Some(request),
                control,
                |native, path, face| match prepare(native, path, face)? {
                    Some((candidate, _)) => {
                        control.check(Stage::Admission)?;
                        accept(candidate)
                    }
                    None => Ok(None),
                },
            )
        };
        if emoji && let Some(selection) = supplemental("Segoe UI Emoji", accept)? {
            return Ok(Some(selection));
        }
        let mut supplemental_text = |accept: &mut AcceptFallback<'_>| {
            for family in ["Segoe UI Symbol", "Segoe UI", "Arial", "Cambria Math"] {
                if let Some(selection) = supplemental(family, accept)? {
                    return Ok(Some(selection));
                }
            }
            Ok(None)
        };
        if !emoji && let Some(selection) = supplemental_text(accept)? {
            return Ok(Some(selection));
        }
        for candidate in deferred {
            control.check(Stage::Admission)?;
            if let Some(selection) = accept(candidate)? {
                return Ok(Some(selection));
            }
        }
        if emoji {
            return supplemental_text(accept);
        }
        control.check(Stage::Fallback)?;
        Ok(None)
    }

    fn map(
        &self,
        source: &IDWriteTextAnalysisSource,
        range: Range<u32>,
        family: PCWSTR,
        style: FaceStyle,
    ) -> Result<MappedRun, FontError> {
        let collection = self.collection()?;
        let fallback_handles = self.fallback_handles()?;
        let len = range.end - range.start;
        let mut mapped_len = 0;
        let mut scale = 1.0;
        // SAFETY: The range is on scalar boundaries in the live analysis source. The optional
        // family is NUL terminated and all output slots are writable through the call.
        unsafe {
            if let Some(fallback) = &fallback_handles.modern {
                let mut face = None;
                match fallback.MapCharacters(
                    source,
                    range.start,
                    len,
                    collection,
                    family,
                    &style.axes(),
                    &mut mapped_len,
                    &mut scale,
                    &mut face,
                ) {
                    Ok(()) => {
                        let face = face.filter(|face| {
                            face.GetFontFaceReference().is_ok_and(|reference| {
                                reference.GetLocality() == DWRITE_LOCALITY_LOCAL
                            })
                        });
                        return Ok(MappedRun {
                            len: mapped_len,
                            face: face.map(MatchedFace::AxisMatched),
                            scale,
                        });
                    }
                    Err(error) if optional_api_unavailable(&error) => {}
                    Err(error) => {
                        candidate_result::<()>(Err(error), "mapping cluster axes")?;
                        return Ok(MappedRun {
                            len: mapped_len,
                            face: None,
                            scale,
                        });
                    }
                }
            }
            let mut font = None;
            mapped_len = 0;
            scale = 1.0;
            if candidate_result(
                fallback_handles.fallback.MapCharacters(
                    source,
                    range.start,
                    len,
                    collection,
                    family,
                    style.classic_weight(),
                    style.classic_style(),
                    DWRITE_FONT_STRETCH(i32::from(style.stretch.to_number())),
                    &mut mapped_len,
                    &mut font,
                    &mut scale,
                ),
                "mapping a cluster",
            )?
            .is_none()
            {
                return Ok(MappedRun {
                    len: mapped_len,
                    face: None,
                    scale,
                });
            }
            let face = match font {
                Some(font) => local_font_face(&font)?.map(MatchedFace::Classic),
                None => None,
            };
            Ok(MappedRun {
                len: mapped_len,
                face,
                scale,
            })
        }
    }
}

#[derive(Clone, Copy)]
struct FaceStyle {
    weight: Weight,
    stretch: Stretch,
    style: Style,
}

fn variation_key(variations: &[FontVariation]) -> Vec<([u8; 4], u32)> {
    variations
        .iter()
        .map(|axis| (axis.tag, axis.value.to_bits()))
        .collect()
}

fn fvar_axis_tags(face: &IDWriteFontFace) -> Vec<crate::face::VariationAxis> {
    let Some(table) = FontTable::read(face, b"fvar") else {
        return Vec::new();
    };
    let Some(parsed) = fvar::Table::parse(table.bytes()) else {
        return Vec::new();
    };
    crate::face::parse_fvar_table_axes(parsed)
}

fn stretch_from_percentage(width: f32) -> Stretch {
    const TABLE: [(f32, Stretch); 9] = [
        (50.0, Stretch::UltraCondensed),
        (62.5, Stretch::ExtraCondensed),
        (75.0, Stretch::Condensed),
        (87.5, Stretch::SemiCondensed),
        (100.0, Stretch::Normal),
        (112.5, Stretch::SemiExpanded),
        (125.0, Stretch::Expanded),
        (150.0, Stretch::ExtraExpanded),
        (200.0, Stretch::UltraExpanded),
    ];
    TABLE
        .into_iter()
        .min_by(|(a, _), (b, _)| (a - width).abs().total_cmp(&(b - width).abs()))
        .map_or(Stretch::Normal, |(_, stretch)| stretch)
}

fn rendered_style(face: &IDWriteFontFace, variations: &[FontVariation]) -> (f32, f32, Style) {
    // Rank the physical outlines using OS/2, post, and explicit variation axes.
    // DirectWrite can report simulated attributes that differ from those outlines.
    let os2 = FontTable::read(face, b"OS/2");
    let os2 = os2
        .as_ref()
        .and_then(|table| ttf_parser::os2::Table::parse(table.bytes()));
    let mut style = match os2.map(|table| table.style()) {
        Some(ttf_parser::Style::Italic) => Style::Italic,
        Some(ttf_parser::Style::Oblique) => Style::Oblique,
        _ if FontTable::read(face, b"post")
            .is_some_and(|table| table.bytes().get(4..8).is_some_and(|angle| angle != [0; 4])) =>
        {
            Style::Italic
        }
        _ => Style::Normal,
    };
    let coordinate = |tag| {
        variations
            .iter()
            .find(|axis| axis.tag == tag)
            .map(|axis| axis.value)
    };
    if let Some(italic) = coordinate(*b"ital") {
        style = if italic >= 0.5 {
            Style::Italic
        } else {
            Style::Normal
        };
    }
    if style != Style::Italic
        && let Some(slant) = coordinate(*b"slnt")
    {
        style = if slant == 0.0 {
            Style::Normal
        } else {
            Style::Oblique
        };
    }
    let weight = coordinate(*b"wght")
        .unwrap_or_else(|| os2.map_or(400.0, |table| f32::from(table.weight().to_number())));
    let width = coordinate(*b"wdth")
        .unwrap_or_else(|| css_width(os2.map_or(Stretch::Normal, |table| table.width().into())));
    (weight, width, style)
}

impl FaceStyle {
    fn classic_weight(self) -> DWRITE_FONT_WEIGHT {
        DWRITE_FONT_WEIGHT(i32::from(self.weight.0.clamp(1, 999)))
    }

    fn classic_style(self) -> DWRITE_FONT_STYLE {
        match self.style {
            Style::Normal => DWRITE_FONT_STYLE_NORMAL,
            Style::Italic => DWRITE_FONT_STYLE_ITALIC,
            Style::Oblique => DWRITE_FONT_STYLE_OBLIQUE,
        }
    }

    fn axes(self) -> [DWRITE_FONT_AXIS_VALUE; 4] {
        // OpenType wdth uses percentages and slnt uses counterclockwise degrees.
        [
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                value: self.weight.0.clamp(1, 1000).into(),
            },
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_WIDTH,
                value: css_width(self.stretch),
            },
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_ITALIC,
                value: if self.style == Style::Italic {
                    1.0
                } else {
                    0.0
                },
            },
            DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_SLANT,
                value: if self.style == Style::Oblique {
                    -12.0
                } else {
                    0.0
                },
            },
        ]
    }
}

fn system_fallback(factory: &IDWriteFactory) -> Result<FallbackHandles, FontError> {
    let unavailable = || FontError::PlatformDiscoveryUnavailable {
        service: "DirectWrite",
    };
    // SAFETY: The shared factory is live and returns an owned fallback interface.
    unsafe {
        let fallback_factory = factory.cast::<IDWriteFactory2>().map_err(|error| {
            if error.code() == E_NOINTERFACE {
                unavailable()
            } else {
                failed("querying the fallback interface", error)
            }
        })?;
        let fallback = fallback_factory.GetSystemFontFallback().map_err(|error| {
            if optional_api_unavailable(&error) {
                unavailable()
            } else {
                failed("opening system fallback", error)
            }
        })?;
        let modern = fallback.cast().ok();
        Ok(FallbackHandles { fallback, modern })
    }
}

fn system_collection(
    factory: &IDWriteFactory,
    check_for_updates: bool,
) -> Result<IDWriteFontCollection, FontError> {
    // SAFETY: The factory is live and the out slot is writable. Prefer IDWriteFactory3 so
    // `check_for_updates` is always honored and COM object identity stays consistent across
    // refresh checks (IDWriteFactory6::GetSystemFontCollection omits `checkForUpdates`).
    unsafe {
        if let Ok(factory) = factory.cast::<IDWriteFactory3>() {
            let mut collection = None;
            factory
                .GetSystemFontCollection(false, &mut collection, check_for_updates)
                .map_err(|error| failed("opening the local system collection", error))?;
            collection.map(Into::into).ok_or_else(no_collection)
        } else {
            let mut collection = None;
            factory
                .GetSystemFontCollection(&mut collection, check_for_updates)
                .map_err(|error| failed("opening the system collection", error))?;
            collection.ok_or_else(no_collection)
        }
    }
}

fn no_collection() -> FontError {
    FontError::Platform("DirectWrite returned no system font collection".to_owned())
}

fn failed(action: &str, error: WinError) -> FontError {
    FontError::Platform(format!("DirectWrite failed while {action}: {error}"))
}

fn optional_api_unavailable(error: &WinError) -> bool {
    matches!(error.code(), E_NOTIMPL | DWRITE_E_UNSUPPORTEDOPERATION)
}

fn candidate_result<T>(result: WinResult<T>, action: &str) -> Result<Option<T>, FontError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.code(),
                DWRITE_E_NOFONT | DWRITE_E_REMOTEFONT | DWRITE_E_FILEFORMAT
            ) || optional_api_unavailable(&error) =>
        {
            Ok(None)
        }
        Err(error) => Err(failed(action, error)),
    }
}

fn local_font_face(font: &IDWriteFont) -> Result<Option<IDWriteFontFace>, FontError> {
    // SAFETY: The font is live and the newer locality getter has no additional inputs.
    unsafe {
        if let Ok(font3) = font.cast::<IDWriteFont3>()
            && font3.GetLocality() != DWRITE_LOCALITY_LOCAL
        {
            return Ok(None);
        }
        candidate_result(font.CreateFontFace(), "opening a local font face")
    }
}

fn unmapped_suffix(text: &str, position: u32, len: u32) -> Option<Range<u32>> {
    if !(1..len).contains(&position) {
        return None;
    }
    let mut offset = 0;
    for ch in text.chars() {
        offset += ch.len_utf16() as u32;
        if offset >= position {
            return (offset == position).then_some(position..len);
        }
    }
    None
}

fn file_face(
    matched: &MatchedFace,
    fallback_scale: f32,
    request: Option<GlyphFallback<'_>>,
) -> Option<(PathBuf, PlatformFace)> {
    if !fallback_scale.is_finite() || fallback_scale <= 0.0 {
        return None;
    }
    let face = matched.native();
    let (path, last_write_time) = local_file_reference(face)?;
    if request.is_some_and(|request| !covers_cluster(face, request)) {
        return None;
    }
    // A simulated match still references a real file member. Names and variation axes
    // come from that physical face. The renderer never receives synthetic style flags.
    let names = FontTable::read(face, b"name")?;
    let names = Records::parse(names.bytes())?;
    let physical_name = |id| names.find_name(id, true, |_| true);
    let family =
        physical_name(name_id::TYPOGRAPHIC_FAMILY).or_else(|| physical_name(name_id::FAMILY))?;
    // SAFETY: The face is live and GetIndex identifies its member of the local file.
    let index = unsafe { face.GetIndex() };
    let hmtx = FontTable::read(face, b"hmtx")?;
    let hmtx = hmtx.bytes();
    // There are at most u16::MAX glyphs, each with at most four bytes of hmtx data.
    if hmtx.is_empty() || hmtx.len() > 4 * usize::from(u16::MAX) {
        return None;
    }
    let hvar = FontTable::try_read(face, b"HVAR").ok()?;
    let hvar = hvar.as_ref().map(FontTable::bytes);
    let avar = FontTable::try_read(face, b"avar").ok()?;
    let avar = avar.as_ref().map(FontTable::bytes);
    let dwrite_identity = Some(DwriteFileIdentity {
        last_write_time,
        hmtx_len: hmtx.len(),
        hvar_len: hvar.map(<[u8]>::len),
        avar_len: avar.map(<[u8]>::len),
        metrics_digest: Sha256::new()
            .chain_update(hmtx)
            .chain_update(hvar.unwrap_or_default())
            .chain_update(avar.unwrap_or_default())
            .finalize()
            .into(),
    });
    let (variations, fvar_digest) = variations(matched)?;
    Some((
        path,
        PlatformFace {
            index,
            family,
            post_script_name: physical_name(name_id::POST_SCRIPT_NAME),
            other_families: Vec::new(),
            variations,
            fallback_scale,
            dwrite_identity,
            fvar_digest,
        },
    ))
}

fn local_file_reference(face: &IDWriteFontFace) -> Option<(PathBuf, u64)> {
    // SAFETY: The face owns the output file, the file owns the reference key, and the
    // path buffer includes a NUL slot.
    unsafe {
        if !matches!(
            face.GetType(),
            DWRITE_FONT_FACE_TYPE_TRUETYPE
                | DWRITE_FONT_FACE_TYPE_CFF
                | DWRITE_FONT_FACE_TYPE_OPENTYPE_COLLECTION
        ) {
            return None;
        }
        let mut count = 0;
        face.GetFiles(&mut count, None).ok()?;
        if count != 1 {
            return None;
        }
        let mut file = None;
        face.GetFiles(&mut count, Some(&mut file)).ok()?;
        let file = file?;
        let loader = file
            .GetLoader()
            .ok()?
            .cast::<IDWriteLocalFontFileLoader>()
            .ok()?;
        let mut key = ptr::null_mut();
        let mut key_len = 0;
        file.GetReferenceKey(&mut key, &mut key_len).ok()?;
        if key.is_null() || key_len == 0 {
            return None;
        }
        let len = loader.GetFilePathLengthFromKey(key, key_len).ok()? as usize;
        let mut path = vec![0; len.checked_add(1)?];
        loader.GetFilePathFromKey(key, key_len, &mut path).ok()?;
        let path = PathBuf::from(OsString::from_wide(&path[..len]));
        if !path.is_absolute() {
            return None;
        }
        // This timestamp belongs to the selected reference, even if the path is replaced.
        let time = loader.GetLastWriteTimeFromKey(key, key_len).ok()?;
        let last_write_time =
            (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Some((path, last_write_time))
    }
}

fn variations(matched: &MatchedFace) -> Option<(Vec<FontVariation>, Option<[u8; 32]>)> {
    let classic;
    let (instance, axis_matched) = match matched {
        MatchedFace::AxisMatched(face) => (Some(face), true),
        MatchedFace::Classic(face) => {
            classic = face.cast::<IDWriteFontFace5>().ok();
            (classic.as_ref(), false)
        }
    };
    let table = FontTable::read(matched.native(), b"fvar");
    let Some((data, table)) = table
        .as_ref()
        .map(FontTable::bytes)
        .and_then(|data| Some((data, fvar::Table::parse(data)?)))
    else {
        return instance
            // SAFETY: The query only borrows the live face.
            .is_none_or(|instance| !unsafe { instance.HasVariations().as_bool() })
            .then(|| (Vec::new(), None));
    };
    if data.len() > MAX_FVAR_TABLE_BYTES {
        return None;
    }
    let mut values = if let Some(instance) = instance {
        // SAFETY: The face reports the required size before receiving the writable slice.
        let count = unsafe { instance.GetFontAxisValueCount() } as usize;
        let mut values = Vec::new();
        values.try_reserve_exact(count).ok()?;
        values.resize(count, DWRITE_FONT_AXIS_VALUE::default());
        unsafe { instance.GetFontAxisValues(&mut values) }.ok()?;
        Some(values)
    } else {
        None
    };
    let coordinates = physical_variations(table, values.as_deref_mut(), axis_matched)?;
    // A classic selection can leave coordinates to CSS while still binding the
    // admitted file to the variable resource selected by DirectWrite.
    Some((coordinates, Some(Sha256::digest(data).into())))
}

fn physical_variations(
    table: fvar::Table<'_>,
    values: Option<&mut [DWRITE_FONT_AXIS_VALUE]>,
    axis_matched: bool,
) -> Option<Vec<FontVariation>> {
    let mut axes: Vec<_> = table.axes.into_iter().collect();
    axes.sort_unstable_by_key(|axis| axis.tag);
    if axes.windows(2).any(|pair| pair[0].tag == pair[1].tag) {
        return None;
    }
    let Some(values) = values else {
        // Older DirectWrite can open a variable font's default without exposing its coordinates.
        return Some(Vec::new());
    };
    let mut instantiated = axis_matched;
    let mut variations = Vec::with_capacity(axes.len());
    values.sort_unstable_by_key(|value| value.axisTag.0);
    // DirectWrite also reports synthetic CSS axes. Only the physical fvar axes can
    // be instantiated by the renderer.
    for axis in axes {
        let tag = axis.tag.to_bytes();
        let value =
            match values.binary_search_by_key(&u32::from_le_bytes(tag), |value| value.axisTag.0) {
                Ok(index) => values[index].value,
                Err(_) if axis.min_value == axis.max_value => axis.def_value,
                Err(_) => return None,
            };
        if !value.is_finite() {
            return None;
        }
        let value = value.clamp(axis.min_value, axis.max_value);
        instantiated |= value != axis.def_value;
        variations.push(FontVariation {
            tag,
            value: value + 0.0,
        });
    }
    // The classic default lets the renderer derive weight from CSS. A matched instance
    // may deliberately choose the same design value, so keep its explicit coordinate.
    if !instantiated {
        variations.clear();
    }
    Some(variations)
}

fn emoji_presentation(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match chars.peek() {
            Some('\u{fe0e}') => {
                chars.next();
            }
            Some('\u{fe0f}') => return true,
            _ if ch == '\u{20e3}' || default_emoji_presentation(ch) => return true,
            _ => {}
        }
    }
    false
}

fn default_emoji_presentation(ch: char) -> bool {
    // Emoji_Presentation from Unicode emoji-data.txt, excluding text-default symbols.
    // https://www.unicode.org/Public/18.0.0/ucd/emoji/emoji-data.txt
    matches!(ch,
        '\u{231a}'..='\u{231b}'
        | '\u{23e9}'..='\u{23ec}'
        | '\u{23f0}'
        | '\u{23f3}'
        | '\u{25fd}'..='\u{25fe}'
        | '\u{2614}'..='\u{2615}'
        | '\u{2648}'..='\u{2653}'
        | '\u{267f}'
        | '\u{2693}'
        | '\u{26a1}'
        | '\u{26aa}'..='\u{26ab}'
        | '\u{26bd}'..='\u{26be}'
        | '\u{26c4}'..='\u{26c5}'
        | '\u{26ce}'
        | '\u{26d4}'
        | '\u{26ea}'
        | '\u{26f2}'..='\u{26f3}'
        | '\u{26f5}'
        | '\u{26fa}'
        | '\u{26fd}'
        | '\u{2705}'
        | '\u{270a}'..='\u{270b}'
        | '\u{2728}'
        | '\u{274c}'
        | '\u{274e}'
        | '\u{2753}'..='\u{2755}'
        | '\u{2757}'
        | '\u{2795}'..='\u{2797}'
        | '\u{27b0}'
        | '\u{27bf}'
        | '\u{2b1b}'..='\u{2b1c}'
        | '\u{2b50}'
        | '\u{2b55}'
        | '\u{1f004}'
        | '\u{1f0cf}'
        | '\u{1f18e}'
        | '\u{1f191}'..='\u{1f19a}'
        | '\u{1f1e6}'..='\u{1f1ff}'
        | '\u{1f201}'
        | '\u{1f21a}'
        | '\u{1f22f}'
        | '\u{1f232}'..='\u{1f236}'
        | '\u{1f238}'..='\u{1f23a}'
        | '\u{1f250}'..='\u{1f251}'
        | '\u{1f300}'..='\u{1f320}'
        | '\u{1f32d}'..='\u{1f335}'
        | '\u{1f337}'..='\u{1f37c}'
        | '\u{1f37e}'..='\u{1f393}'
        | '\u{1f3a0}'..='\u{1f3ca}'
        | '\u{1f3cf}'..='\u{1f3d3}'
        | '\u{1f3e0}'..='\u{1f3f0}'
        | '\u{1f3f4}'
        | '\u{1f3f8}'..='\u{1f43e}'
        | '\u{1f440}'
        | '\u{1f442}'..='\u{1f4fc}'
        | '\u{1f4ff}'..='\u{1f53d}'
        | '\u{1f54b}'..='\u{1f54e}'
        | '\u{1f550}'..='\u{1f567}'
        | '\u{1f57a}'
        | '\u{1f595}'..='\u{1f596}'
        | '\u{1f5a4}'
        | '\u{1f5fb}'..='\u{1f64f}'
        | '\u{1f680}'..='\u{1f6c5}'
        | '\u{1f6cc}'
        | '\u{1f6d0}'..='\u{1f6d2}'
        | '\u{1f6d5}'..='\u{1f6d9}'
        | '\u{1f6dc}'..='\u{1f6df}'
        | '\u{1f6eb}'..='\u{1f6ec}'
        | '\u{1f6f4}'..='\u{1f6fc}'
        | '\u{1f7e0}'..='\u{1f7eb}'
        | '\u{1f7f0}'
        | '\u{1f90c}'..='\u{1f93a}'
        | '\u{1f93c}'..='\u{1f945}'
        | '\u{1f947}'..='\u{1f9ff}'
        | '\u{1fa70}'..='\u{1fa7c}'
        | '\u{1fa80}'..='\u{1fac6}'
        | '\u{1fac8}'
        | '\u{1facc}'..='\u{1fadd}'
        | '\u{1fadf}'..='\u{1faeb}'
        | '\u{1faef}'..='\u{1fafa}')
}

pub(super) struct FamilyCoverage {
    cmap: Box<[u8]>,
    glyph_count: u16,
}

impl FamilyCoverage {
    fn read(face: &IDWriteFontFace, remaining: &mut usize) -> Option<Self> {
        if *remaining == 0 {
            return None;
        }
        let cmap = FontTable::read(face, b"cmap")?;
        let bytes = cmap.bytes();
        let left = remaining.checked_sub(bytes.len())?;
        cmap::Table::parse(bytes)?;
        let maxp = FontTable::read(face, b"maxp")?;
        let glyph_count = maxp::Table::parse(maxp.bytes())?.number_of_glyphs.get();
        *remaining = left;
        // A small owned table avoids retaining DirectWrite face handles or re-reading the file.
        Some(Self {
            cmap: bytes.into(),
            glyph_count,
        })
    }

    pub(super) fn may_cover(&self, text: &str, rtl: bool, require_exact_variation: bool) -> bool {
        cluster::cmap_may_cover(
            &self.cmap,
            self.glyph_count,
            text,
            rtl,
            require_exact_variation,
        )
    }
}

fn covers_cluster(face: &IDWriteFontFace, request: GlyphFallback<'_>) -> bool {
    let [Some(head), Some(cmap), Some(maxp), os2] =
        [b"head", b"cmap", b"maxp", b"OS/2"].map(|tag| FontTable::read(face, tag))
    else {
        return false;
    };
    let os2 = os2.as_ref().map(FontTable::bytes);
    if !allows_font_tables(
        head.bytes(),
        os2,
        cmap.bytes(),
        maxp.bytes(),
        Some((request.text, request.rtl)),
    ) {
        return false;
    }
    maxp::Table::parse(maxp.bytes()).is_some_and(|maxp| {
        cluster::cmap_may_cover_with_os2(
            cmap.bytes(),
            os2,
            maxp.number_of_glyphs.get(),
            request.text,
            request.rtl,
            request.require_exact_variation,
        )
    })
}

struct FontTable<'a> {
    face: &'a IDWriteFontFace,
    context: *mut c_void,
    data: *const u8,
    size: usize,
}

impl Drop for FontTable<'_> {
    fn drop(&mut self) {
        // SAFETY: This face returned the context for an existing table, possibly NULL.
        unsafe { self.face.ReleaseFontTable(self.context) };
    }
}

impl<'a> FontTable<'a> {
    fn read(face: &'a IDWriteFontFace, tag: &[u8; 4]) -> Option<Self> {
        Self::try_read(face, tag).ok().flatten()
    }

    fn try_read(face: &'a IDWriteFontFace, tag: &[u8; 4]) -> WinResult<Option<Self>> {
        let mut data = ptr::null_mut();
        let mut size = 0;
        let mut context = ptr::null_mut();
        let mut exists = Default::default();
        // SAFETY: The output slots are writable and the resulting lease retains the face.
        unsafe {
            face.TryGetFontTable(
                u32::from_le_bytes(*tag),
                &mut data,
                &mut size,
                &mut context,
                &mut exists,
            )?;
        }
        if !exists.as_bool() {
            return Ok(None);
        }
        let table = Self {
            face,
            context,
            data: data.cast(),
            size: size as usize,
        };
        if table.data.is_null() || table.size > isize::MAX as usize {
            return Err(WinError::from_hresult(DWRITE_E_FILEFORMAT));
        }
        Ok(Some(table))
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: DirectWrite keeps the bounds-checked table live until the lease is dropped.
        unsafe { std::slice::from_raw_parts(self.data, self.size) }
    }
}

#[implement(IDWriteTextAnalysisSource)]
struct TextSource {
    text: Vec<u16>,
    locale: Vec<u16>,
    rtl: bool,
}

impl IDWriteTextAnalysisSource_Impl for TextSource_Impl {
    fn GetTextAtPosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        len: *mut u32,
    ) -> WinResult<()> {
        report_text(
            self.text.get(position as usize..).unwrap_or_default(),
            text,
            len,
        )
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        len: *mut u32,
    ) -> WinResult<()> {
        report_text(
            self.text.get(..position as usize).unwrap_or_default(),
            text,
            len,
        )
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        if self.rtl {
            DWRITE_READING_DIRECTION_RIGHT_TO_LEFT
        } else {
            DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
        }
    }

    fn GetLocaleName(&self, position: u32, len: *mut u32, locale: *mut *mut u16) -> WinResult<()> {
        if len.is_null() || locale.is_null() {
            return Err(WinError::from_hresult(E_POINTER));
        }
        // SAFETY: COM supplies writable output pointers. The source owns the NUL-terminated locale.
        unsafe {
            len.write((self.text.len() as u32).saturating_sub(position));
            locale.write(self.locale.as_ptr().cast_mut());
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        len: *mut u32,
        substitution: OutRef<'_, IDWriteNumberSubstitution>,
    ) -> WinResult<()> {
        if len.is_null() {
            return Err(WinError::from_hresult(E_POINTER));
        }
        substitution.write(None)?;
        // SAFETY: COM supplies a writable output pointer.
        unsafe { len.write((self.text.len() as u32).saturating_sub(position)) };
        Ok(())
    }
}

fn report_text(run: &[u16], text: *mut *mut u16, len: *mut u32) -> WinResult<()> {
    if text.is_null() || len.is_null() {
        return Err(WinError::from_hresult(E_POINTER));
    }
    let start = if run.is_empty() {
        ptr::null_mut()
    } else {
        run.as_ptr().cast_mut()
    };
    // SAFETY: COM supplies writable output pointers. DirectWrite reads the run while
    // the analysis source is live and never writes through the returned text pointer.
    unsafe {
        text.write(start);
        len.write(run.len() as u32);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
