//! Installs an immutable fonttide face into a particular usvg database.

use fonttide::{Checkpoint, FontStretch, FontStyle, ResolvedFace};
use usvg::fontdb::{Database, FaceInfo, ID, Source, Stretch, Style};
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
use {
    fonttide::{ContentDigest, FaceKey, FontMatch, MatchSource},
    std::collections::HashMap,
    std::sync::Arc,
};

use super::NativeFontError;

pub(super) fn fontdb_style(style: FontStyle) -> Style {
    match style {
        FontStyle::Normal => Style::Normal,
        FontStyle::Italic => Style::Italic,
        FontStyle::Oblique => Style::Oblique,
    }
}

pub(super) fn fontdb_stretch(stretch: FontStretch) -> Stretch {
    match stretch {
        FontStretch::UltraCondensed => Stretch::UltraCondensed,
        FontStretch::ExtraCondensed => Stretch::ExtraCondensed,
        FontStretch::Condensed => Stretch::Condensed,
        FontStretch::SemiCondensed => Stretch::SemiCondensed,
        FontStretch::Normal => Stretch::Normal,
        FontStretch::SemiExpanded => Stretch::SemiExpanded,
        FontStretch::Expanded => Stretch::Expanded,
        FontStretch::ExtraExpanded => Stretch::ExtraExpanded,
        FontStretch::UltraExpanded => Stretch::UltraExpanded,
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn style(style: Style) -> FontStyle {
    match style {
        Style::Normal => FontStyle::Normal,
        Style::Italic => FontStyle::Italic,
        Style::Oblique => FontStyle::Oblique,
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn stretch(stretch: Stretch) -> FontStretch {
    match stretch {
        Stretch::UltraCondensed => FontStretch::UltraCondensed,
        Stretch::ExtraCondensed => FontStretch::ExtraCondensed,
        Stretch::Condensed => FontStretch::Condensed,
        Stretch::SemiCondensed => FontStretch::SemiCondensed,
        Stretch::Normal => FontStretch::Normal,
        Stretch::SemiExpanded => FontStretch::SemiExpanded,
        Stretch::Expanded => FontStretch::Expanded,
        Stretch::ExtraExpanded => FontStretch::ExtraExpanded,
        Stretch::UltraExpanded => FontStretch::UltraExpanded,
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
type Binary = Arc<dyn AsRef<[u8]> + Send + Sync>;

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
#[derive(Clone, Default)]
pub(super) struct Installations {
    faces: HashMap<FaceKey, Arc<FaceInfo>>,
    system_sources: HashMap<ContentDigest, Binary>,
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
impl Installations {
    pub(super) fn info(
        &mut self,
        face: &ResolvedFace,
        initial: &Database,
        control: &dyn Checkpoint,
    ) -> Result<Arc<FaceInfo>, NativeFontError> {
        let key = face.face_key();
        if let Some(info) = self.faces.get(&key) {
            return Ok(info.clone());
        }
        let data: Binary = face.data().shared_bytes();
        let info = if let Some(installed) = find_installed(initial, &data, face.face_index()) {
            installed.clone()
        } else if let Some(info) = direct_face_info(face) {
            control
                .check(fonttide::Stage::Load)
                .map_err(fonttide::Error::from)?;
            info
        } else {
            let mut collection = Database::new();
            collection.load_font_source(Source::Binary(data));
            parse_installation(&collection, face, control)?
        };
        let info = Arc::new(info);
        self.faces.insert(key, info.clone());
        Ok(info)
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn poisoned() -> NativeFontError {
    NativeFontError::Measurement("font installation cache is poisoned".to_owned())
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
fn find_installed<'a>(database: &'a Database, data: &Binary, index: u32) -> Option<&'a FaceInfo> {
    database.faces().find(|installed| {
        installed.index == index
            && matches!(&installed.source, Source::Binary(source) if Arc::ptr_eq(source, data))
    })
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn install(
    context: &super::NativeFontContext,
    selected: &FontMatch,
    database: &mut Arc<Database>,
    control: &dyn Checkpoint,
) -> Result<ID, NativeFontError> {
    let face = &selected.face;
    let mut cache = context.0.installations.lock().map_err(|_| poisoned())?;
    let digest = face.content_digest();
    let data = if selected.source != MatchSource::Explicit
        && context.0.registry.catalog().initial_data(&digest).is_some()
    {
        // The same bytes can be installed under two IDs so the final tree retains the
        // source of each glyph. The second Source shares the original byte allocation.
        cache
            .system_sources
            .entry(digest)
            .or_insert_with(|| Arc::new(face.data().clone()))
            .clone()
    } else {
        face.data().shared_bytes()
    };
    if let Some(installed) = find_installed(database, &data, face.face_index()) {
        return Ok(installed.id);
    }
    let mut info = (*cache.info(face, &context.0.database, control)?).clone();
    info.source = Source::Binary(data);
    Ok(Arc::make_mut(database).push_face_info(info))
}

pub(super) fn install_initial(
    faces: &[ResolvedFace],
    database: &mut Database,
    selection: &mut super::FontSelectionPolicy,
    control: &dyn Checkpoint,
) -> Result<(), NativeFontError> {
    for group in faces.chunk_by(|left, right| left.content_digest() == right.content_digest()) {
        let mut fallback_collection: Option<Database> = None;
        for face in group {
            let info = if let Some(info) = direct_face_info(face) {
                control
                    .check(fonttide::Stage::Load)
                    .map_err(fonttide::Error::from)?;
                info
            } else {
                let collection = fallback_collection.get_or_insert_with(|| {
                    let mut db = Database::new();
                    db.load_font_source(Source::Binary(group[0].data().shared_bytes()));
                    db
                });
                parse_installation(collection, face, control)?
            };
            let id = database.push_face_info(info);
            selection.admit_resolved(id, face);
        }
    }
    Ok(())
}

fn parse_installation(
    collection: &Database,
    face: &ResolvedFace,
    control: &dyn Checkpoint,
) -> Result<FaceInfo, NativeFontError> {
    control
        .check(fonttide::Stage::Load)
        .map_err(fonttide::Error::from)?;
    collection
        .faces()
        .find(|info| info.index == face.face_index())
        .cloned()
        .ok_or_else(|| {
            crate::font_source::source_error(
                face.provenance()
                    .path()
                    .unwrap_or_else(|| std::path::Path::new("<memory-font>")),
                "selected face cannot be parsed from snapshot",
            )
        })
}

fn direct_face_info(face: &ResolvedFace) -> Option<FaceInfo> {
    use usvg::fontdb::{Language, Weight};

    // fonttide has already decoded OpenType family names (including name-table format 1),
    // PostScript name, weight, stretch, style, and monospace flags for this physical face.
    let metadata = face.metadata();
    if metadata.families.is_empty() {
        return None;
    }
    let post_script_name = metadata.post_script_name.clone()?;
    let families = metadata
        .families
        .iter()
        .map(|family| {
            let language = if family.language.as_deref() == Some("en-US") {
                Language::English_UnitedStates
            } else {
                Language::Unknown
            };
            (family.name.clone(), language)
        })
        .collect();
    Some(FaceInfo {
        id: ID::dummy(),
        source: Source::Binary(face.data().shared_bytes()),
        index: face.face_index(),
        families,
        post_script_name,
        style: fontdb_style(metadata.style),
        weight: Weight(metadata.weight.0),
        stretch: fontdb_stretch(metadata.stretch),
        monospaced: metadata.monospaced,
    })
}
