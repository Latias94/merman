use super::compile::load_base;
use super::document::{
    AppearanceLayer, Appearances, FormPatch, RoleOverrides, SeedPatch, ThemeDocumentFields,
    TypographyPatch, merge_patch,
};
use super::{Appearance, ThemeDocumentV2, ThemeError, validate};
#[cfg(feature = "presets")]
use super::{BuiltinPreset, SCHEMA_VERSION};

#[cfg(feature = "presets")]
impl BuiltinPreset {
    /// Creates an editable template with empty seed, typography, and form patches.
    ///
    /// The template inherits its colors and visual settings from this preset.
    pub fn minimal_document(self) -> ThemeDocumentV2 {
        ThemeDocumentV2 {
            fields: ThemeDocumentFields {
                schema: Some("https://merman.dev/schemas/theme-v2.schema.json".to_owned()),
                schema_version: SCHEMA_VERSION,
                extends: Some(self.as_str().to_owned()),
                seed: Some(SeedPatch::default()),
                typography: Some(Default::default()),
                form: Some(Default::default()),
                ..ThemeDocumentFields::default()
            },
        }
    }
}

impl ThemeDocumentV2 {
    /// Inlines this document's built-in preset into a standalone authoring document.
    ///
    /// The expanded document keeps authored values and family override order. Both the
    /// input and the expanded document must satisfy the theme document constraints.
    pub fn expand(mut self) -> Result<Self, ThemeError> {
        validate::document(&self.fields)?;
        if let Some(base) = self.fields.extends.as_deref().map(load_base).transpose()? {
            inline_preset(&mut self.fields, base);
            validate::document(&self.fields)?;
        }
        Ok(self)
    }
}

fn inline_preset(document: &mut ThemeDocumentFields, base: &ThemeDocumentFields) {
    let mut form = base.form.clone();
    merge_patch(&mut form, document.form.as_ref(), FormPatch::merge);
    let mut typography = base.typography.clone();
    merge_patch(
        &mut typography,
        document.typography.as_ref(),
        TypographyPatch::merge,
    );
    document.appearances = Some(Appearances {
        light: expand_layer(base, document, Appearance::Light),
        dark: expand_layer(base, document, Appearance::Dark),
    });
    if document.schema.is_none() {
        document.schema.clone_from(&base.schema);
    }
    document.default_appearance = document.default_appearance.or(base.default_appearance);
    document.extends = None;
    document.seed = None;
    document.roles = None;
    document.form = form;
    document.typography = typography;
    document.overrides = base
        .overrides
        .iter()
        .cloned()
        .chain(std::mem::take(&mut document.overrides))
        .collect();
}

fn expand_layer(
    base: &ThemeDocumentFields,
    document: &ThemeDocumentFields,
    appearance: Appearance,
) -> Option<AppearanceLayer> {
    let base_layer = base.layer(appearance);
    let own_layer = document.layer(appearance);
    if base_layer.is_none() && own_layer.is_none() {
        return None;
    }

    let mut layer = AppearanceLayer::default();
    for (source, source_layer) in [(base, base_layer), (document, own_layer)] {
        merge_patch(&mut layer.seed, source.seed.as_ref(), SeedPatch::merge);
        merge_patch(
            &mut layer.roles,
            source.roles.as_ref(),
            RoleOverrides::merge,
        );
        if source
            .form
            .as_ref()
            .is_some_and(|form| form.elevation.is_some())
        {
            layer.elevation = None;
        }
        if let Some(source_layer) = source_layer {
            layer.merge(source_layer);
        }
    }
    Some(layer)
}
