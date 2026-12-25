//! Bridges usvg FontResolver calls to fonttide and records the faces installed in each parse.

use std::sync::Mutex;

use fonttide::{FontMatch, MatchSource};
use merman_model::{OperationControl, OperationPhase};
use usvg::FontKey;

use super::{
    NativeExportFontObserver, NativeExportFontSource, NativeFontContext, NativeFontError, face,
    system,
};
use crate::font_selection::FontKeyStore;
use crate::font_source::checkpoint;

#[cfg(feature = "platform-font-query")]
use {
    fonttide::{
        ClusterQuery, FamilyName, FontQuery, FontWeight, GenericFamily, ResolvedFace,
        TextDirection, Variation,
    },
    std::collections::HashMap,
    std::sync::Arc,
    usvg::fontdb::{FaceInfo, Source},
};

#[cfg(feature = "platform-font-query")]
mod policy;
#[cfg(feature = "platform-font-query")]
use policy::PlatformPolicy;

pub(super) struct DiscoveryFontResolver {
    context: NativeFontContext,
    control: OperationControl,
    observer: Option<NativeExportFontObserver>,
    store: Mutex<FontKeyStore>,
    #[cfg(feature = "platform-font-query")]
    faces: InstalledFaces,
    #[cfg(feature = "platform-font-query")]
    use_platform: bool,
}

impl DiscoveryFontResolver {
    pub(super) fn new(
        context: NativeFontContext,
        control: OperationControl,
        observer: Option<NativeExportFontObserver>,
    ) -> Self {
        let store = Mutex::new(FontKeyStore::new(std::sync::Arc::clone(
            &context.0.database,
        )));
        #[cfg(feature = "platform-font-query")]
        let use_platform = context.uses_platform_discovery();
        Self {
            context,
            control,
            observer,
            store,
            #[cfg(feature = "platform-font-query")]
            faces: InstalledFaces::default(),
            #[cfg(feature = "platform-font-query")]
            use_platform,
        }
    }

    pub(super) fn face_label(&self, key: FontKey) -> Option<String> {
        self.store.lock().ok()?.face_label(key)
    }

    fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, FontKeyStore>, NativeFontError> {
        self.store
            .lock()
            .map_err(|_| NativeFontError::Measurement("font key store is poisoned".to_owned()))
    }
}

impl usvg::FontResolver for DiscoveryFontResolver {
    fn select_font(&self, font: &usvg::Font) -> Option<FontKey> {
        #[cfg(feature = "platform-font-query")]
        if self.use_platform {
            return self.select_font_instance(font).map(|(key, _, _)| key);
        }

        resolve(
            &self.context,
            &self.control,
            self.observer.as_ref(),
            |check| {
                let registry = &self.context.0.registry;
                let Some((candidate, family_fallback)) = self
                    .context
                    .0
                    .system_selection
                    .as_ref()
                    .and_then(|selection| selection.select(registry.catalog(), font))
                else {
                    return Ok(None);
                };
                let source = if candidate.initial_face().is_some() {
                    MatchSource::Explicit
                } else {
                    MatchSource::SystemScan
                };
                let selected = FontMatch {
                    face: registry.admit(candidate, check)?,
                    source,
                    family_fallback_used: family_fallback,
                    variation_match: None,
                };
                let mut store = self.lock_store()?;
                install(
                    &self.context,
                    &selected,
                    &mut store,
                    self.observer.as_ref(),
                    false,
                    check,
                )
                .map(Some)
            },
        )
    }

    fn select_fallback(
        &self,
        character: char,
        _font: &usvg::Font,
        used: &[FontKey],
    ) -> Option<FontKey> {
        #[cfg(feature = "platform-font-query")]
        if self.use_platform {
            return None;
        }

        resolve(
            &self.context,
            &self.control,
            self.observer.as_ref(),
            |check| {
                let tried: Vec<_> = {
                    let store = self.lock_store()?;
                    used.iter()
                        .filter_map(|&key| {
                            let id = store.id(key)?;
                            store.database().face(id).cloned()
                        })
                        .collect()
                };
                let Some(base) = tried.first() else {
                    return Ok(None);
                };
                let registry = &self.context.0.registry;
                for candidate in registry.catalog().faces() {
                    check
                        .check(fonttide::Stage::Fallback)
                        .map_err(fonttide::Error::from)?;
                    if !system::accepts_fallback(candidate, base, &tried) {
                        continue;
                    }
                    #[cfg(feature = "platform-font-query")]
                    let selected = {
                        let mut text = [0; 4];
                        let query = ClusterQuery::new(character.encode_utf8(&mut text));
                        let Some(selected) =
                            registry.admit_for_cluster(candidate, &query, check)?
                        else {
                            continue;
                        };
                        selected
                    };
                    #[cfg(not(feature = "platform-font-query"))]
                    let selected = {
                        if !candidate.covers_scalar(character) {
                            continue;
                        }
                        FontMatch {
                            face: registry.admit(candidate, check)?,
                            source: if candidate.initial_face().is_some() {
                                MatchSource::Explicit
                            } else {
                                MatchSource::SystemScan
                            },
                            family_fallback_used: false,
                            variation_match: None,
                        }
                    };
                    let mut store = self.lock_store()?;
                    return install(
                        &self.context,
                        &selected,
                        &mut store,
                        self.observer.as_ref(),
                        true,
                        check,
                    )
                    .map(Some);
                }
                Ok(None)
            },
        )
    }

    fn load(&self, key: FontKey) -> Option<usvg::FontData> {
        self.store.lock().ok()?.load(key)
    }

    fn default_language(&self) -> Option<&str> {
        self.context.0.language.as_deref()
    }

    fn select_font_instance(&self, font: &usvg::Font) -> Option<usvg::FontInstance> {
        #[cfg(feature = "platform-font-query")]
        if self.use_platform {
            let query = font_query(font);
            return resolve(
                &self.context,
                &self.control,
                self.observer.as_ref(),
                |check| {
                    let selected = self.context.0.registry.resolve_with_policy(
                        &query,
                        check,
                        &PlatformPolicy(&self.context),
                    )?;
                    let mut store = self.lock_store()?;
                    install_instance(
                        &self.context,
                        selected,
                        &mut store,
                        &self.faces,
                        self.observer.as_ref(),
                        false,
                        check,
                    )
                },
            );
        }

        self.select_font(font).map(|key| (key, 1.0, Vec::new()))
    }

    fn select_cluster_fallback(
        &self,
        font: &usvg::Font,
        text: &str,
        language: Option<&str>,
        rtl: bool,
        used: &[usvg::FontInstance],
    ) -> Option<usvg::FontInstance> {
        #[cfg(feature = "platform-font-query")]
        if self.use_platform {
            let query = font_query(font);
            return resolve(
                &self.context,
                &self.control,
                self.observer.as_ref(),
                |check| {
                    let tried = {
                        let store = self.lock_store()?;
                        self.faces.tried(&store, used)?
                    };
                    let Some(base) = tried.first() else {
                        return Ok(None);
                    };
                    let excluded: Vec<_> = tried
                        .iter()
                        .map(|face| face.instance_key().clone())
                        .collect();
                    let selected = self.context.0.registry.resolve_fallback_with_policy(
                        &ClusterQuery {
                            text,
                            font: Some(&query),
                            base: Some(base),
                            excluded: &excluded,
                            language,
                            direction: if rtl {
                                TextDirection::RightToLeft
                            } else {
                                TextDirection::LeftToRight
                            },
                        },
                        check,
                        &PlatformPolicy(&self.context),
                    )?;
                    let mut store = self.lock_store()?;
                    install_instance(
                        &self.context,
                        selected,
                        &mut store,
                        &self.faces,
                        self.observer.as_ref(),
                        true,
                        check,
                    )
                },
            );
        }

        let ch = text.chars().next()?;
        let keys: Vec<FontKey> = used.iter().map(|(key, _, _)| *key).collect();
        self.select_fallback(ch, font, &keys)
            .filter(|key| !keys.contains(key))
            .map(|key| (key, 1.0, Vec::new()))
    }

    fn uses_cluster_fallback(&self) -> bool {
        #[cfg(feature = "platform-font-query")]
        {
            self.use_platform
        }
        #[cfg(not(feature = "platform-font-query"))]
        {
            false
        }
    }
}

fn install(
    context: &NativeFontContext,
    selected: &FontMatch,
    store: &mut FontKeyStore,
    observer: Option<&NativeExportFontObserver>,
    glyph_fallback: bool,
    check: &dyn fonttide::Checkpoint,
) -> Result<FontKey, NativeFontError> {
    let id = face::install(context, selected, store.database_arc_mut(), check)?;
    let key = store.key_for(id);
    if let Some(observer) = observer {
        let source = if selected.source == MatchSource::Explicit {
            NativeExportFontSource::Caller
        } else {
            NativeExportFontSource::System
        };
        observer.admit(key, source)?;
        if glyph_fallback {
            observer.mark_glyph_fallback();
        } else if selected.family_fallback_used {
            observer.mark_family_fallback();
        }
    }
    Ok(key)
}

pub(super) fn resolve<T>(
    context: &NativeFontContext,
    control: &OperationControl,
    observer: Option<&NativeExportFontObserver>,
    query: impl FnOnce(&dyn fonttide::Checkpoint) -> Result<Option<T>, NativeFontError>,
) -> Option<T> {
    let _selection = match context.lock_selection() {
        Ok(gate) => gate,
        Err(error) => {
            context.record_failure(control, observer.is_some(), error);
            return None;
        }
    };
    let result = context
        .checkpoint(control)
        .and_then(|()| query(&checkpoint(control, OperationPhase::Layout)));
    result.unwrap_or_else(|error| {
        context.record_failure(control, observer.is_some(), error);
        None
    })
}

#[cfg(feature = "platform-font-query")]
pub(super) fn map_usvg_family(family: &usvg::FontFamily) -> FamilyName {
    use GenericFamily as Generic;
    match family {
        usvg::FontFamily::Named(name) if name.is_empty() => Generic::SansSerif.into(),
        usvg::FontFamily::Named(name)
            if [
                "system-ui",
                "-apple-system",
                "BlinkMacSystemFont",
                "ui-sans-serif",
                "ui-serif",
                "ui-rounded",
                "ui-monospace",
            ]
            .iter()
            .any(|alias| name.eq_ignore_ascii_case(alias)) =>
        {
            FamilyName::SystemUiAlias(name.clone())
        }
        usvg::FontFamily::Named(name) => FamilyName::Named(name.clone()),
        usvg::FontFamily::Serif => Generic::Serif.into(),
        usvg::FontFamily::SansSerif => Generic::SansSerif.into(),
        usvg::FontFamily::Monospace => Generic::Monospace.into(),
        usvg::FontFamily::Cursive => Generic::Cursive.into(),
        usvg::FontFamily::Fantasy => Generic::Fantasy.into(),
    }
}

#[cfg(feature = "platform-font-query")]
fn font_query(font: &usvg::Font) -> FontQuery {
    let families = font.families().iter().map(map_usvg_family);
    FontQuery {
        families: families.collect(),
        weight: FontWeight(font.weight()),
        stretch: super::stretch(font.stretch().into()),
        style: super::style(font.style().into()),
        language: font.selection_language().map(str::to_owned),
        family_fallback: Some(GenericFamily::Serif),
        preferred_axes: Vec::new(),
    }
}

#[cfg(feature = "platform-font-query")]
type InstalledFaceMap = HashMap<(usize, u32), ResolvedFace>;

// The shared allocation and collection index identify an installed face across copies.
#[cfg(feature = "platform-font-query")]
#[derive(Default)]
struct InstalledFaces(Mutex<InstalledFaceMap>);

#[cfg(feature = "platform-font-query")]
impl InstalledFaces {
    fn key(face: &FaceInfo) -> Option<(usize, u32)> {
        match &face.source {
            Source::Binary(bytes) => Some((Arc::as_ptr(bytes).cast::<()>() as usize, face.index)),
            _ => None,
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, InstalledFaceMap>, NativeFontError> {
        self.0
            .lock()
            .map_err(|_| NativeFontError::Measurement("installed font map is poisoned".to_owned()))
    }

    fn tried(
        &self,
        store: &FontKeyStore,
        excluded: &[usvg::FontInstance],
    ) -> Result<Vec<ResolvedFace>, NativeFontError> {
        let installed = self.lock()?;
        excluded
            .iter()
            .filter_map(|(key, scale, variations)| {
                let id = store.id(*key)?;
                let face = installed.get(&Self::key(store.database().face(id)?)?)?;
                let variations: Vec<_> = variations
                    .iter()
                    .map(|axis| Variation::new(axis.tag, axis.value))
                    .collect();
                Some(
                    face.with_instance(&variations, *scale)
                        .map_err(NativeFontError::from),
                )
            })
            .collect()
    }
}

#[cfg(feature = "platform-font-query")]
fn install_instance(
    context: &NativeFontContext,
    selected: Option<FontMatch>,
    store: &mut FontKeyStore,
    installed: &InstalledFaces,
    observer: Option<&NativeExportFontObserver>,
    glyph_fallback: bool,
    check: &dyn fonttide::Checkpoint,
) -> Result<Option<usvg::FontInstance>, NativeFontError> {
    let Some(selected) = selected else {
        return Ok(None);
    };
    let key = install(context, &selected, store, observer, glyph_fallback, check)?;
    let variations = selected
        .face
        .variations()
        .iter()
        .map(|axis| usvg::FontVariation {
            tag: axis.tag,
            value: axis.value,
        })
        .collect();
    let scale = selected.face.scale();
    if let Some(id) = store.id(key)
        && let Some(face_key) = store.database().face(id).and_then(InstalledFaces::key)
    {
        installed.lock()?.entry(face_key).or_insert(selected.face);
    }
    Ok(Some((key, scale, variations)))
}
