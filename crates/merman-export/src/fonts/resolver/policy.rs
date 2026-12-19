//! Keep fontdb's explicit matching and Merman's selection limits in the adapter.

use std::sync::Arc;

use fonttide::registry::{HostSelectionPolicy, SelectionCharge};
use fonttide::{Checkpoint, Error, FamilyName, FontQuery, GenericFamily};
use usvg::fontdb::{FaceInfo, Family, Language, Source, Weight};

use super::super::{NativeFontContext, NativeFontError, face};
use crate::font_selection::{query_font_family, query_named_font_family_case_insensitively};

pub(super) struct PlatformPolicy<'a>(pub(super) &'a NativeFontContext);

impl HostSelectionPolicy for PlatformPolicy<'_> {
    fn explicit_face(&self, family: &FamilyName, query: &FontQuery) -> Option<usize> {
        let database = &self.0.0.database;
        let weight = Weight(query.weight.0);
        let stretch = face::fontdb_stretch(query.stretch);
        let style = face::fontdb_style(query.style);
        let id = match family {
            FamilyName::Named(name) | FamilyName::SystemUiAlias(name) => {
                query_named_font_family_case_insensitively(database, name, weight, stretch, style)
            }
            FamilyName::Generic(GenericFamily::SystemUi) => None,
            FamilyName::Generic(generic) => {
                let family = match generic {
                    GenericFamily::Serif => Family::Serif,
                    GenericFamily::SansSerif => Family::SansSerif,
                    GenericFamily::Monospace => Family::Monospace,
                    GenericFamily::Cursive => Family::Cursive,
                    GenericFamily::Fantasy => Family::Fantasy,
                    GenericFamily::SystemUi => unreachable!(),
                };
                query_font_family(database, family, weight, stretch, style)
            }
        }?;
        let info = database.face(id)?;
        let Source::Binary(source) = &info.source else {
            return None;
        };
        self.0
            .0
            .registry
            .catalog()
            .initial_faces()
            .iter()
            .position(|face| {
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = face.data().shared_bytes();
                face.face_index() == info.index && Arc::ptr_eq(&data, source)
            })
    }

    fn selection_bytes(
        &self,
        charge: SelectionCharge<'_>,
        control: &dyn Checkpoint,
    ) -> Result<usize, Error> {
        let mut bytes = size_of::<(SelectionRequest, PinnedFont)>()
            .saturating_add(charge.native_origin_bytes)
            .saturating_add(charge.fallback_bytes)
            .saturating_add(charge.post_script_bytes)
            .saturating_add(
                charge
                    .excluded_instances
                    .saturating_mul(size_of::<AttemptKey>()),
            )
            .saturating_add(
                charge
                    .selected
                    .face
                    .variations()
                    .len()
                    .saturating_mul(size_of::<usvg::FontVariation>()),
            );
        if let Some(font) = charge.new_font {
            bytes = bytes
                .saturating_add(size_of::<SelectionStyle>())
                .saturating_add(font.language.as_ref().map_or(0, String::len))
                .saturating_add(
                    font.families
                        .len()
                        .saturating_mul(size_of::<usvg::FontFamily>()),
                );
            for family in &font.families {
                if let FamilyName::Named(name) | FamilyName::SystemUiAlias(name) = family {
                    bytes = bytes.saturating_add(name.len());
                }
            }
        }
        if charge.new_face {
            let info = self
                .0
                .0
                .installations
                .lock()
                .map_err(|_| host_error(face::poisoned()))?
                .info(&charge.selected.face, &self.0.0.database, control)
                .map_err(host_error)?;
            bytes = bytes
                .saturating_add(size_of::<(PhysicalFace, FaceInfo)>())
                .saturating_add(info.post_script_name.len());
            for (family, _) in &info.families {
                bytes = bytes
                    .saturating_add(size_of::<(String, Language)>())
                    .saturating_add(family.len());
            }
        }
        Ok(bytes)
    }
}

fn host_error(error: NativeFontError) -> Error {
    fonttide::Abort::Host(Box::new(error)).into()
}

// These layouts define the original Merman quota. Registry bookkeeping can change
// without changing the host-visible charge or first rejected total.
#[allow(dead_code)]
enum SelectionRequest {
    Primary(Arc<SelectionStyle>),
    Fallback {
        style: Option<Arc<SelectionStyle>>,
        text: String,
        language: Option<String>,
        rtl: bool,
        excluded: Vec<AttemptKey>,
    },
}

#[allow(dead_code)]
struct SelectionStyle {
    families: Box<[usvg::FontFamily]>,
    weight: u16,
    stretch: usvg::FontStretch,
    style: usvg::FontStyle,
    language: Option<String>,
}

#[allow(dead_code)]
struct PinnedFont {
    face: Arc<FaceInfo>,
    source: super::NativeExportFontSource,
    scale: f32,
    variations: Vec<usvg::FontVariation>,
    family_fallback_used: bool,
}

type PhysicalFace = (Arc<dyn AsRef<[u8]> + Send + Sync>, u32);

#[allow(dead_code)]
struct AttemptKey {
    face: PhysicalFace,
    scale: u32,
    variations: Box<[usvg::FontVariation]>,
}

#[cfg(test)]
mod tests {
    use fonttide::FontWeight;
    use merman_model::OperationControl;

    use super::{HostSelectionPolicy, PlatformPolicy};
    use crate::fonts::{NativeFontContext, NativeFontLimits};

    #[test]
    fn explicit_matching_uses_fontdb_weight_cutoff_and_configured_generic() {
        let regular = include_bytes!("../../../tests/fonts/Cousine-Regular.ttf");
        let mut medium = regular.to_vec();
        let raw = read_fonts::FontRef::from_index(regular, 0).unwrap();
        let os2 = raw
            .table_data(read_fonts::types::Tag::new(b"OS/2"))
            .unwrap()
            .as_bytes();
        let offset = os2.as_ptr() as usize - regular.as_ptr() as usize;
        medium[offset + 4..offset + 6].copy_from_slice(&500u16.to_be_bytes());
        let noto = include_bytes!("../../../tests/fonts/NotoSans-Latin-subset.ttf");
        let mut context = NativeFontContext::from_font_bytes(
            [noto.to_vec(), regular.to_vec(), medium],
            NativeFontLimits::default(),
            &OperationControl::new(),
        )
        .unwrap();
        let inner = std::sync::Arc::get_mut(&mut context.0).unwrap();
        std::sync::Arc::make_mut(&mut inner.database).set_sans_serif_family("Cousine");
        let policy = PlatformPolicy(&context);
        let faces = context.0.registry.catalog().initial_faces();
        for family in [
            fonttide::FamilyName::from("cOuSiNe"),
            fonttide::FamilyName::Generic(fonttide::GenericFamily::SansSerif),
        ] {
            for (weight, expected) in [(449, 500), (450, 400)] {
                let mut query = fonttide::FontQuery::new([family.clone()]);
                query.weight = FontWeight(weight);
                let position = policy.explicit_face(&family, &query).unwrap();
                let metadata = faces[position].metadata();
                assert_eq!(metadata.family(), Some("Cousine"));
                assert_eq!(metadata.weight, FontWeight(expected));
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires the macOS Arial system font"]
    fn terminal_selection_quotas_keep_the_materialized_face_and_exact_payload() {
        use crate::fonts::{NativeFontError, NativeFontOptions};
        use fonttide::NoopCheckpoint;

        let attempt = |limits| {
            let context = NativeFontOptions::default()
                .with_system_fonts(true)
                .with_limits(limits)
                .load_platform(&OperationControl::new())
                .unwrap();
            let result = context
                .0
                .registry
                .resolve_with_policy(
                    &fonttide::FontQuery::new(["Arial"]),
                    &NoopCheckpoint,
                    &PlatformPolicy(&context),
                )
                .map_err(NativeFontError::from);
            (context.0.registry.stats(), result)
        };
        let (occupied, baseline) = attempt(NativeFontLimits::default());
        assert!(baseline.unwrap().is_some());
        assert_eq!(occupied.admitted_faces, 1);
        assert!(occupied.resident_font_bytes > 0);
        let bytes = occupied.pinned_selection_bytes;
        assert!(bytes > 1);
        for (limits, resource, actual, limit) in [
            (
                NativeFontLimits {
                    max_selection_entries: 0,
                    ..Default::default()
                },
                "font-selections",
                1,
                0,
            ),
            (
                NativeFontLimits {
                    max_selection_bytes: bytes - 1,
                    ..Default::default()
                },
                "font-selection-bytes",
                bytes,
                bytes - 1,
            ),
        ] {
            let (stats, result) = attempt(limits);
            assert!(matches!(
                result,
                Err(NativeFontError::Limit { resource: name, actual: observed, limit: maximum })
                    if name == resource && observed == actual && maximum == limit
            ));
            assert_eq!(stats.admitted_faces, occupied.admitted_faces);
            assert_eq!(stats.resident_font_bytes, occupied.resident_font_bytes);
            assert_eq!(stats.snapshot_files, occupied.snapshot_files);
            assert_eq!(stats.pinned_selections, 0);
            assert_eq!(stats.pinned_selection_bytes, 0);
        }
    }
}
