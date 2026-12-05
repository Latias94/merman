//! Installs an immutable fonttide face into a particular usvg database.

use fonttide::{Checkpoint, ResolvedFace};
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
use fonttide::{FontStretch, FontStyle};
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
use std::sync::Arc;
use usvg::fontdb::{Database, FaceInfo, Source};
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
use usvg::fontdb::{ID, Stretch, Style};

use super::NativeFontError;

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub(super) fn fontdb_style(style: FontStyle) -> Style {
    match style {
        FontStyle::Normal => Style::Normal,
        FontStyle::Italic => Style::Italic,
        FontStyle::Oblique => Style::Oblique,
    }
}

#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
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
pub(super) fn install(
    face: &ResolvedFace,
    database: &mut Arc<Database>,
    control: &dyn Checkpoint,
) -> Result<ID, NativeFontError> {
    let data: Arc<dyn AsRef<[u8]> + Send + Sync> = face.data().shared_bytes();
    if let Some(installed) = database.faces().find(|installed| {
        installed.index == face.face_index()
            && matches!(&installed.source, Source::Binary(source) if Arc::ptr_eq(source, &data))
    }) {
        return Ok(installed.id);
    }
    let mut collection = Database::new();
    collection.load_font_source(Source::Binary(data));
    let info = parse_installation(&collection, face, control)?;
    Ok(Arc::make_mut(database).push_face_info(info))
}

pub(super) fn install_initial(
    faces: &[ResolvedFace],
    database: &mut Database,
    selection: &mut super::FontSelectionPolicy,
    control: &dyn Checkpoint,
) -> Result<(), NativeFontError> {
    for group in faces.chunk_by(|left, right| left.content_digest() == right.content_digest()) {
        let mut collection = Database::new();
        collection.load_font_source(Source::Binary(group[0].data().shared_bytes()));
        for face in group {
            let id = database.push_face_info(parse_installation(&collection, face, control)?);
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
