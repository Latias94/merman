//! Dynamic Android API 29+ (`ASystemFontIterator` / `AFont`) native font service backend.
//!
//! Loads `libandroid.so` at runtime via `libloading` so Android API < 29 binaries still link
//! cleanly and degrade to `Error::PlatformDiscoveryUnavailable`, while API 29+ devices use the
//! OS-curated font list (including Android 12+ updatable `/data/fonts/files` and OEM partitions).

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::{CStr, c_char};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ttf_parser::{fvar, name_id};

use crate::budget::FontLimits;
use crate::control::{Checkpoint, Stage};
use crate::error::Error;
use crate::face::{
    FaceMetadata, FamilyNameKind, FontStretch as Stretch, FontStyle as Style, FontWeight as Weight,
    LocalizedFamilyName, Variation,
};
use crate::names::Records;
use crate::platform::{
    AcceptFallback, FamilyFace, FamilyQuery, MAX_FVAR_TABLE_BYTES, PlatformFace, PlatformFaceInfo,
    css_width,
};
use crate::query::{FontMatch, GlyphFallback, missing_preferred_axes, style_rank};
use crate::registry::platform_file::{OpenPlatformFont, Probe};

struct ASystemFontIterator {}
struct AFont {}

struct Api {
    open_iterator: unsafe extern "C" fn() -> *mut ASystemFontIterator,
    close_iterator: unsafe extern "C" fn(*mut ASystemFontIterator),
    next_font: unsafe extern "C" fn(*mut ASystemFontIterator) -> *mut AFont,
    close_font: unsafe extern "C" fn(*mut AFont),
    font_file_path: unsafe extern "C" fn(*const AFont) -> *const c_char,
    font_weight: unsafe extern "C" fn(*const AFont) -> u16,
    font_is_italic: unsafe extern "C" fn(*const AFont) -> bool,
    font_locale: unsafe extern "C" fn(*const AFont) -> *const c_char,
    font_collection_index: unsafe extern "C" fn(*const AFont) -> usize,
    font_axis_count: unsafe extern "C" fn(*const AFont) -> usize,
    font_axis_tag: unsafe extern "C" fn(*const AFont, u32) -> u32,
    font_axis_value: unsafe extern "C" fn(*const AFont, u32) -> f32,
    _library: libloading::Library,
}

// SAFETY: Android's NDK font iterator functions operate on per-call opaque iterator handles
// and read-only system font records; the loaded library stays alive for `'static`.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn get() -> Option<&'static Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: Signatures follow Android NDK `<android/system_fonts.h>` / `<android/font.h>`
            // introduced in Android 10 (API 29). Missing library or symbols on older API levels
            // safely return `None`.
            unsafe {
                let library = libloading::Library::new("libandroid.so").ok()?;
                Some(Self {
                    open_iterator: *library.get(b"ASystemFontIterator_open\0").ok()?,
                    close_iterator: *library.get(b"ASystemFontIterator_close\0").ok()?,
                    next_font: *library.get(b"ASystemFontIterator_next\0").ok()?,
                    close_font: *library.get(b"AFont_close\0").ok()?,
                    font_file_path: *library.get(b"AFont_getFontFilePath\0").ok()?,
                    font_weight: *library.get(b"AFont_getWeight\0").ok()?,
                    font_is_italic: *library.get(b"AFont_isItalic\0").ok()?,
                    font_locale: *library.get(b"AFont_getLocale\0").ok()?,
                    font_collection_index: *library.get(b"AFont_getCollectionIndex\0").ok()?,
                    font_axis_count: *library.get(b"AFont_getAxisCount\0").ok()?,
                    font_axis_tag: *library.get(b"AFont_getAxisTag\0").ok()?,
                    font_axis_value: *library.get(b"AFont_getAxisValue\0").ok()?,
                    _library: library,
                })
            }
        })
        .as_ref()
    }
}

#[derive(Clone)]
struct RawAndroidFont {
    path: PathBuf,
    index: u32,
    weight: Weight,
    style: Style,
    locale: Option<String>,
    variations: Vec<Variation>,
}

impl RawAndroidFont {
    fn key(
        &self,
    ) -> (
        &PathBuf,
        u32,
        Weight,
        Style,
        Option<&str>,
        Vec<([u8; 4], u32)>,
    ) {
        (
            &self.path,
            self.index,
            self.weight,
            self.style,
            self.locale.as_deref(),
            self.variations
                .iter()
                .map(|axis| (axis.tag, axis.value.to_bits()))
                .collect(),
        )
    }
}

impl PartialEq for RawAndroidFont {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for RawAndroidFont {}

#[derive(Clone)]
struct IndexedAndroidFace {
    path: PathBuf,
    index: u32,
    family: String,
    families: Vec<LocalizedFamilyName>,
    other_families: Vec<String>,
    post_script_name: Option<String>,
    weight: Weight,
    stretch: Stretch,
    style: Style,
    locale: Option<String>,
    variations: Vec<Variation>,
    variation_axes: Vec<crate::face::VariationAxis>,
}

impl IndexedAndroidFace {
    fn matches_family(&self, requested: &str) -> bool {
        unicase::eq(self.family.as_str(), requested)
            || self
                .other_families
                .iter()
                .any(|name| unicase::eq(name.as_str(), requested))
    }

    fn matches_post_script_name(&self, requested: &str) -> bool {
        self.post_script_name
            .as_deref()
            .is_some_and(|name| name == requested)
    }

    fn to_platform_face(&self) -> PlatformFace {
        PlatformFace {
            index: self.index,
            family: self.family.clone(),
            post_script_name: self.post_script_name.clone(),
            other_families: self.other_families.clone(),
            variations: self.variations.clone(),
            fallback_scale: 1.0,
        }
    }

    fn to_face_info(&self) -> PlatformFaceInfo {
        PlatformFaceInfo {
            family: self.family.clone(),
            families: self.families.clone(),
            post_script_name: self.post_script_name.clone(),
            path: Some(self.path.clone()),
            face_index: Some(self.index),
            weight: self.weight,
            stretch: self.stretch,
            style: self.style,
            variation_axes: self.variation_axes.clone(),
        }
    }
}

#[derive(Clone)]
struct AndroidSnapshot {
    raw_snapshot: Arc<[RawAndroidFont]>,
    faces: Option<Arc<[IndexedAndroidFace]>>,
}

pub(super) struct Catalog {
    api: &'static Api,
    state: Mutex<Option<AndroidSnapshot>>,
}

impl Catalog {
    pub(super) fn new() -> Result<Self, Error> {
        let Some(api) = Api::get() else {
            return Err(Error::PlatformDiscoveryUnavailable { service: "Android" });
        };
        Ok(Self {
            api,
            state: Mutex::new(None),
        })
    }

    pub(super) fn for_operation(&self) -> Self {
        Self {
            api: self.api,
            state: Mutex::new(None),
        }
    }

    pub(super) fn invalidate_cached_faces(&self) -> Self {
        let next_state = self.state.lock().ok().and_then(|guard| {
            guard.as_ref().map(|snap| AndroidSnapshot {
                raw_snapshot: Arc::clone(&snap.raw_snapshot),
                faces: None,
            })
        });
        Self {
            api: self.api,
            state: Mutex::new(next_state),
        }
    }

    pub(super) fn refresh(&self, control: &dyn Checkpoint) -> Result<(Self, bool), Error> {
        let fresh_raw: Arc<[RawAndroidFont]> =
            enumerate_system_fonts(self.api, control, Stage::Admission)?.into();
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Error::State("Android font catalog state is poisoned"))?;
        match guard.as_ref() {
            None => {
                // Establish baseline lazily on first refresh without treating uninitialized cache
                // as an OS font inventory change.
                let baseline = AndroidSnapshot {
                    raw_snapshot: fresh_raw,
                    faces: None,
                };
                *guard = Some(baseline.clone());
                Ok((
                    Self {
                        api: self.api,
                        state: Mutex::new(Some(baseline)),
                    },
                    false,
                ))
            }
            Some(prev) if prev.raw_snapshot == fresh_raw => Ok((
                Self {
                    api: self.api,
                    state: Mutex::new(Some(prev.clone())),
                },
                false,
            )),
            Some(_) => Ok((
                Self {
                    api: self.api,
                    state: Mutex::new(Some(AndroidSnapshot {
                        raw_snapshot: fresh_raw,
                        faces: None,
                    })),
                },
                true,
            )),
        }
    }

    fn faces(
        &self,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        stage: Stage,
    ) -> Result<Arc<[IndexedAndroidFace]>, Error> {
        control.check(stage)?;
        let baseline_raw = {
            let guard = self
                .state
                .lock()
                .map_err(|_| Error::State("Android font catalog state is poisoned"))?;
            if let Some(existing) = guard.as_ref().and_then(|snap| snap.faces.as_ref()) {
                return Ok(Arc::clone(existing));
            }
            guard.as_ref().map(|snap| Arc::clone(&snap.raw_snapshot))
        };
        let enumerated: Arc<[RawAndroidFont]> = match baseline_raw {
            Some(raw) => raw,
            None => enumerate_system_fonts(self.api, control, stage)?.into(),
        };
        let mut bytes = preflight_bytes.get();
        let indexed_result = index_raw_fonts(&enumerated, limits, &mut bytes, control, stage);
        preflight_bytes.set(bytes);
        let indexed: Arc<[IndexedAndroidFace]> = indexed_result?.into();
        control.check(stage)?;
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Error::State("Android font catalog state is poisoned"))?;
        if let Some(existing) = guard.as_ref().and_then(|snap| snap.faces.as_ref()) {
            return Ok(Arc::clone(existing));
        }
        *guard = Some(AndroidSnapshot {
            raw_snapshot: enumerated,
            faces: Some(Arc::clone(&indexed)),
        });
        Ok(indexed)
    }

    pub(super) fn family_candidates(
        &self,
        query: &FamilyQuery,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FamilyFace>, Error> {
        let faces = self.faces(limits, preflight_bytes, control, Stage::Query)?;
        let mut matched: Vec<&IndexedAndroidFace> = faces
            .iter()
            .filter(|face| face.matches_family(&query.name))
            .collect();
        sort_android_faces(
            &mut matched,
            query.weight,
            query.stretch,
            query.style,
            &query.preferred_axes,
        );
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        for face in matched {
            control.check(Stage::Query)?;
            let var_key: Vec<_> = face
                .variations
                .iter()
                .map(|axis| (axis.tag, axis.value.to_bits()))
                .collect();
            if seen.insert((face.path.clone(), face.index, var_key)) {
                candidates.push(FamilyFace {
                    candidate: face.to_platform_face().into_file(face.path.clone()),
                });
            }
        }
        Ok(candidates)
    }

    pub(super) fn post_script_candidates(
        &self,
        post_script_name: &str,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
    ) -> Result<Vec<FamilyFace>, Error> {
        if post_script_name.is_empty() {
            return Ok(Vec::new());
        }
        let faces = self.faces(limits, preflight_bytes, control, Stage::Query)?;
        let mut candidates = Vec::new();
        for face in faces.iter() {
            control.check(Stage::Query)?;
            if face.matches_post_script_name(post_script_name) {
                candidates.push(FamilyFace {
                    candidate: face.to_platform_face().into_file(face.path.clone()),
                });
            }
        }
        Ok(candidates)
    }

    pub(super) fn family_face_infos(
        &self,
        family: &str,
        limits: &FontLimits,
        preflight_bytes: &mut usize,
        control: &dyn Checkpoint,
    ) -> Result<Vec<PlatformFaceInfo>, Error> {
        let cell = Cell::new(*preflight_bytes);
        let faces = self.faces(limits, &cell, control, Stage::Query);
        *preflight_bytes = cell.get();
        let faces = faces?;
        let mut infos = Vec::new();
        for face in faces.iter() {
            control.check(Stage::Query)?;
            if face.matches_family(family) {
                infos.push(face.to_face_info());
            }
        }
        Ok(infos)
    }

    pub(super) fn fallback(
        &self,
        request: GlyphFallback<'_>,
        base: Option<&FaceMetadata>,
        limits: &FontLimits,
        preflight_bytes: &Cell<usize>,
        control: &dyn Checkpoint,
        accept: &mut AcceptFallback<'_>,
    ) -> Result<Option<FontMatch>, Error> {
        control.check(Stage::Fallback)?;
        let faces = self.faces(limits, preflight_bytes, control, Stage::Fallback)?;
        let (weight, stretch, style) = request.style(base);
        let requested_lang = request.language.map(|lang| lang.to_ascii_lowercase());
        let mut ordered: Vec<&IndexedAndroidFace> = faces.iter().collect();
        ordered.sort_by_key(|face| {
            let lang_rank = locale_match_rank(requested_lang.as_deref(), face.locale.as_deref());
            (
                lang_rank,
                style_rank(
                    f32::from(weight.0),
                    css_width(stretch),
                    style,
                    f32::from(face.weight.0),
                    css_width(face.stretch),
                    face.style,
                ),
            )
        });
        for face in ordered {
            control.check(Stage::Fallback)?;
            if let Some(selected) = accept(face.to_platform_face().into_file(face.path.clone()))? {
                return Ok(Some(selected));
            }
        }
        Ok(None)
    }
}

fn locale_match_rank(requested: Option<&str>, candidate: Option<&str>) -> u8 {
    let (Some(wanted), Some(candidate)) = (requested, candidate) else {
        return 4;
    };
    if candidate.eq_ignore_ascii_case(wanted) {
        return 0;
    }
    let (w_lang, w_script, w_region) = crate::platform::parse_locale_parts(wanted);
    let (c_lang, c_script, c_region) = crate::platform::parse_locale_parts(candidate);
    if !w_lang
        .zip(c_lang)
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return 4;
    }
    let script_match = match (w_script, c_script) {
        (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => Some(true),
        (Some(_), Some(_)) => Some(false),
        _ => None,
    };
    let region_match = w_region
        .zip(c_region)
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
    match (script_match, region_match) {
        (Some(true), true) => 0,
        (Some(true), false) => 1,
        (None, true) => 1,
        (None, false) => 2,
        (Some(false), _) => 3,
    }
}

fn sort_android_faces(
    faces: &mut [&IndexedAndroidFace],
    weight: Weight,
    stretch: Stretch,
    style: Style,
    preferred_axes: &[[u8; 4]],
) {
    let requested_weight = f32::from(weight.0);
    let requested_width = css_width(stretch);
    faces.sort_by_key(|face| {
        let base = style_rank(
            requested_weight,
            requested_width,
            style,
            f32::from(face.weight.0),
            css_width(face.stretch),
            face.style,
        );
        if preferred_axes.is_empty() {
            (false, 0usize, base)
        } else {
            let missing = missing_preferred_axes(preferred_axes, &face.variation_axes);
            (base.2 > 0, missing, base)
        }
    });
}

fn enumerate_system_fonts(
    api: &'static Api,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Vec<RawAndroidFont>, Error> {
    control.check(stage)?;
    // SAFETY: `ASystemFontIterator_open` returns an owned iterator or NULL.
    let iterator = unsafe { (api.open_iterator)() };
    if iterator.is_null() {
        return Err(Error::PlatformDiscoveryUnavailable { service: "Android" });
    }
    struct IteratorGuard<'a> {
        api: &'a Api,
        raw: *mut ASystemFontIterator,
    }
    impl Drop for IteratorGuard<'_> {
        fn drop(&mut self) {
            // SAFETY: The iterator handle was returned by `ASystemFontIterator_open`.
            unsafe { (self.api.close_iterator)(self.raw) };
        }
    }
    let _guard = IteratorGuard { api, raw: iterator };
    let mut fonts = Vec::new();
    const MAX_SYSTEM_FONTS: usize = 16_384;
    while fonts.len() < MAX_SYSTEM_FONTS {
        control.check(stage)?;
        // SAFETY: `iterator` is live; returns owned `AFont*` or NULL at end.
        let font = unsafe { (api.next_font)(iterator) };
        if font.is_null() {
            break;
        }
        struct FontGuard<'a> {
            api: &'a Api,
            raw: *mut AFont,
        }
        impl Drop for FontGuard<'_> {
            fn drop(&mut self) {
                // SAFETY: The font handle was returned by `ASystemFontIterator_next`.
                unsafe { (self.api.close_font)(self.raw) };
            }
        }
        let _font_guard = FontGuard { api, raw: font };
        // SAFETY: `font` is live; returned C strings stay valid until `AFont_close`.
        let path_ptr = unsafe { (api.font_file_path)(font) };
        if path_ptr.is_null() {
            continue;
        }
        // SAFETY: NDK guarantees NUL-terminated UTF-8 path while `font` is live.
        let Ok(path_str) = unsafe { CStr::from_ptr(path_ptr) }.to_str() else {
            continue;
        };
        if path_str.is_empty() {
            continue;
        }
        // SAFETY: `font` is live.
        let raw_weight = unsafe { (api.font_weight)(font) };
        let is_italic = unsafe { (api.font_is_italic)(font) };
        let index = u32::try_from(unsafe { (api.font_collection_index)(font) }).unwrap_or(0);
        let locale_ptr = unsafe { (api.font_locale)(font) };
        let locale = (!locale_ptr.is_null())
            .then(|| unsafe { CStr::from_ptr(locale_ptr) }.to_str().ok())
            .flatten()
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let axis_count = unsafe { (api.font_axis_count)(font) }.min(256);
        let mut variations = Vec::with_capacity(axis_count);
        for axis in 0..axis_count {
            let tag = unsafe { (api.font_axis_tag)(font, axis as u32) }.to_be_bytes();
            let value = unsafe { (api.font_axis_value)(font, axis as u32) };
            if value.is_finite() {
                variations.push(Variation::new(tag, value));
            }
        }
        fonts.push(RawAndroidFont {
            path: PathBuf::from(path_str),
            index,
            weight: Weight(raw_weight.clamp(1, 1000)),
            style: if is_italic {
                Style::Italic
            } else {
                Style::Normal
            },
            locale,
            variations,
        });
    }
    Ok(fonts)
}

fn index_raw_fonts(
    raw: &[RawAndroidFont],
    limits: &FontLimits,
    scan_bytes: &mut usize,
    control: &dyn Checkpoint,
    stage: Stage,
) -> Result<Vec<IndexedAndroidFace>, Error> {
    let mut indexed = Vec::new();
    let mut metadata_bytes = 0usize;
    for entry in raw {
        control.check(stage)?;
        if let Some(face) =
            probe_android_face(entry, limits, scan_bytes, &mut metadata_bytes, control)?
        {
            indexed.push(face);
        }
    }
    Ok(indexed)
}

fn probe_android_face(
    entry: &RawAndroidFont,
    limits: &FontLimits,
    scan_bytes: &mut usize,
    metadata_bytes: &mut usize,
    control: &dyn Checkpoint,
) -> Result<Option<IndexedAndroidFace>, Error> {
    let mut opened = match OpenPlatformFont::new(&entry.path, control) {
        Ok(opened) => opened,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => return Ok(None),
    };
    let mut probe = Probe::new(&mut opened, limits, scan_bytes);
    let Some(directory) = (match probe.directory(entry.index) {
        Ok(directory) => directory,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => return Ok(None),
    }) else {
        return Ok(None);
    };
    let Some(name_bytes) = (match probe.table(&directory, b"name", limits.max_metadata_bytes) {
        Ok(bytes) => bytes,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => return Ok(None),
    }) else {
        return Ok(None);
    };
    let Some(records) = Records::parse(&name_bytes) else {
        return Ok(None);
    };
    let family = records
        .find_name(name_id::TYPOGRAPHIC_FAMILY, true, |_| true)
        .or_else(|| records.find_name(name_id::FAMILY, true, |_| true));
    let Some(family) = family else {
        return Ok(None);
    };
    let mut families = crate::names::read(
        &name_bytes,
        *metadata_bytes,
        limits.max_metadata_bytes,
        control,
        Stage::Query,
    )?
    .0;
    if families.is_empty() {
        families.push(LocalizedFamilyName {
            name: family.clone(),
            language: None,
            kind: FamilyNameKind::Legacy,
        });
    }
    let families_cost: usize = families
        .iter()
        .map(|entry| {
            size_of::<LocalizedFamilyName>()
                .saturating_add(entry.name.len())
                .saturating_add(entry.language.as_deref().map_or(0, str::len))
        })
        .sum();
    *metadata_bytes = metadata_bytes.saturating_add(families_cost);
    crate::budget::check_limit(
        crate::budget::ResourceKind::MetadataBytes,
        *metadata_bytes,
        limits.max_metadata_bytes,
    )?;
    let mut all_families = records.all_family_names(metadata_bytes, limits.max_metadata_bytes)?;
    all_families.retain(|name| !unicase::eq(name, &family));
    let other_families = all_families;
    let post_script_name = records.find_name(name_id::POST_SCRIPT_NAME, false, |_| true);
    // Read up to 100 bytes so OS/2 versions 0 through 5 all parse cleanly (preserving usWidthClass).
    let os2_bytes = match probe.prefix(&directory, b"OS/2", 100) {
        Ok(bytes) => bytes,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => None,
    };
    let os2 = os2_bytes.and_then(|bytes| {
        ttf_parser::os2::Table::parse(&bytes)
            .map(|table| (table.weight(), table.width(), table.style()))
    });
    let (weight, stretch, style) = match os2 {
        Some((w, width, s)) => (
            if entry.weight.0 != 0 {
                entry.weight
            } else {
                Weight(w.to_number())
            },
            width.into(),
            if entry.style != Style::Normal {
                entry.style
            } else {
                s.into()
            },
        ),
        None => (entry.weight, Stretch::Normal, entry.style),
    };
    let fvar_bytes = match probe.table(&directory, b"fvar", MAX_FVAR_TABLE_BYTES) {
        Ok(bytes) => bytes,
        Err(error @ (Error::Aborted(_) | Error::Limit(_))) => return Err(error),
        Err(_) => None,
    };
    let variation_axes = fvar_bytes
        .as_deref()
        .and_then(fvar::Table::parse)
        .map(crate::face::parse_fvar_table_axes)
        .unwrap_or_default();
    Ok(Some(IndexedAndroidFace {
        path: entry.path.clone(),
        index: entry.index,
        family,
        families,
        other_families,
        post_script_name,
        weight,
        stretch,
        style,
        locale: entry.locale.clone(),
        variations: entry.variations.clone(),
        variation_axes,
    }))
}
