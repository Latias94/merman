//! Bridges usvg callbacks to fonttide and records the faces installed in each parse.

use std::sync::Arc;

use fonttide::{FontMatch, MatchSource};
use merman_model::{OperationControl, OperationPhase};
use usvg::fontdb::{Database, ID};

use super::{
    NativeExportFontObserver, NativeExportFontSource, NativeFontContext, NativeFontError, face,
    system,
};
use crate::font_source::checkpoint;

#[cfg(feature = "experimental-system-font-query")]
use {
    fonttide::{
        ClusterQuery, FamilyName, FontQuery, FontWeight, GenericFamily, ResolvedFace,
        TextDirection, Variation,
    },
    std::{collections::HashMap, sync::Mutex},
    usvg::fontdb::{FaceInfo, Source},
};

#[cfg(feature = "experimental-system-font-query")]
mod policy;
#[cfg(feature = "experimental-system-font-query")]
use policy::PlatformPolicy;

pub(super) fn install_resolver(
    options: &mut usvg::Options<'_>,
    context: NativeFontContext,
    control: OperationControl,
    observer: Option<NativeExportFontObserver>,
) {
    options.set_text_fallback(context.0.language.clone(), None);
    let select_context = context.clone();
    let select_control = control.clone();
    let select_observer = observer.clone();

    #[cfg(feature = "experimental-system-font-query")]
    if context.uses_platform_discovery() {
        let faces = Arc::new(InstalledFaces::default());
        let selected_faces = faces.clone();
        options.set_font_instances(
            Some(Box::new(move |font, database| {
                let query = font_query(font);
                resolve(
                    &select_context,
                    &select_control,
                    select_observer.as_ref(),
                    |check| {
                        let selected = select_context.0.registry.resolve_with_policy(
                            &query,
                            check,
                            &PlatformPolicy(&select_context),
                        )?;
                        install_instance(
                            &select_context,
                            selected,
                            database,
                            &selected_faces,
                            select_observer.as_ref(),
                            false,
                            check,
                        )
                    },
                )
            })),
            Some(Box::new(
                move |font, text, language, rtl, excluded, database| {
                    let query = font_query(font);
                    resolve(&context, &control, observer.as_ref(), |check| {
                        let tried = faces.tried(database, excluded)?;
                        let Some(base) = tried.first() else {
                            return Ok(None);
                        };
                        let excluded: Vec<_> = tried
                            .iter()
                            .map(|face| face.instance_key().clone())
                            .collect();
                        let selected = context.0.registry.resolve_fallback_with_policy(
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
                            &PlatformPolicy(&context),
                        )?;
                        install_instance(
                            &context,
                            selected,
                            database,
                            &faces,
                            observer.as_ref(),
                            true,
                            check,
                        )
                    })
                },
            )),
        );
        return;
    }

    options.set_font_instances(None, None);
    options.font_resolver = usvg::FontResolver {
        select_font: Box::new(move |font, database| {
            resolve(
                &select_context,
                &select_control,
                select_observer.as_ref(),
                |check| {
                    let registry = &select_context.0.registry;
                    let Some((candidate, family_fallback)) = select_context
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
                    install(
                        &select_context,
                        &selected,
                        database,
                        select_observer.as_ref(),
                        false,
                        check,
                    )
                    .map(Some)
                },
            )
        }),
        select_fallback: Box::new(move |character, excluded, database| {
            resolve(&context, &control, observer.as_ref(), |check| {
                let tried: Vec<_> = excluded
                    .iter()
                    .filter_map(|id| database.face(*id).cloned())
                    .collect();
                let Some(base) = tried.first() else {
                    return Ok(None);
                };
                let registry = &context.0.registry;
                for candidate in registry.catalog().faces() {
                    check
                        .check(fonttide::Stage::Fallback)
                        .map_err(fonttide::Error::from)?;
                    if !system::accepts_fallback(candidate, base, &tried) {
                        continue;
                    }
                    #[cfg(feature = "experimental-system-font-query")]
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
                    #[cfg(not(feature = "experimental-system-font-query"))]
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
                    return install(
                        &context,
                        &selected,
                        database,
                        observer.as_ref(),
                        true,
                        check,
                    )
                    .map(Some);
                }
                Ok(None)
            })
        }),
    };
}

fn install(
    context: &NativeFontContext,
    selected: &FontMatch,
    database: &mut Arc<Database>,
    observer: Option<&NativeExportFontObserver>,
    glyph_fallback: bool,
    check: &dyn fonttide::Checkpoint,
) -> Result<ID, NativeFontError> {
    let id = face::install(context, selected, database, check)?;
    if let Some(observer) = observer {
        let source = if selected.source == MatchSource::Explicit {
            NativeExportFontSource::Caller
        } else {
            NativeExportFontSource::System
        };
        observer.admit(id, source);
        if glyph_fallback {
            observer.mark_glyph_fallback();
        } else if selected.family_fallback_used {
            observer.mark_family_fallback();
        }
    }
    Ok(id)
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

#[cfg(feature = "experimental-system-font-query")]
fn font_query(font: &usvg::Font) -> FontQuery {
    use GenericFamily as Generic;
    let families = font.families().iter().map(|family| match family {
        usvg::FontFamily::Named(name) if name.is_empty() => Generic::SansSerif.into(),
        usvg::FontFamily::Named(name)
            if ["system-ui", "-apple-system", "BlinkMacSystemFont"]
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
    });
    FontQuery {
        families: families.collect(),
        weight: FontWeight(font.weight()),
        stretch: super::stretch(font.stretch().into()),
        style: super::style(font.style().into()),
        language: font.selection_language().map(str::to_owned),
        family_fallback: Some(Generic::Serif),
        preferred_axes: Vec::new(),
    }
}

#[cfg(feature = "experimental-system-font-query")]
type UsvgInstance = (ID, f32, Vec<usvg::FontVariation>);

#[cfg(feature = "experimental-system-font-query")]
type InstalledFaceMap = HashMap<(usize, u32), ResolvedFace>;

// usvg can clone a database and assign the same ID to different later insertions. The shared
// allocation and collection index identify an installed face across those copies.
#[cfg(feature = "experimental-system-font-query")]
#[derive(Default)]
struct InstalledFaces(Mutex<InstalledFaceMap>);

#[cfg(feature = "experimental-system-font-query")]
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
        database: &Database,
        excluded: &[UsvgInstance],
    ) -> Result<Vec<ResolvedFace>, NativeFontError> {
        let installed = self.lock()?;
        excluded
            .iter()
            .filter_map(|(id, scale, variations)| {
                let face = installed.get(&Self::key(database.face(*id)?)?)?;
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

#[cfg(feature = "experimental-system-font-query")]
fn install_instance(
    context: &NativeFontContext,
    selected: Option<FontMatch>,
    database: &mut Arc<Database>,
    installed: &InstalledFaces,
    observer: Option<&NativeExportFontObserver>,
    glyph_fallback: bool,
    check: &dyn fonttide::Checkpoint,
) -> Result<Option<UsvgInstance>, NativeFontError> {
    let Some(selected) = selected else {
        return Ok(None);
    };
    let id = install(
        context,
        &selected,
        database,
        observer,
        glyph_fallback,
        check,
    )?;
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
    if let Some(key) = database.face(id).and_then(InstalledFaces::key) {
        installed.lock()?.entry(key).or_insert(selected.face);
    }
    Ok(Some((id, scale, variations)))
}
