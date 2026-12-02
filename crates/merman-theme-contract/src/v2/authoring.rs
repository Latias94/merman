use std::collections::BTreeMap;

use super::compile::load_base;
use super::document::{
    AppearanceLayer, Appearances, Auto, DataPatch, FamilyOverride, FillInk, FormPatch,
    RoleOverrides, SeedPatch, ThemeDocumentFields, TypographyPatch, merge_patch,
};
use super::{
    Appearance, Color, MAX_FAMILIES_PER_OVERRIDE, MAX_FAMILY_OVERRIDES, ResolvedThemeV2, Roles,
    ThemeDocumentV2, ThemeError, validate,
};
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

    /// Commits compiler-proposed contrast adjustments (`after` relative to `before`) into a
    /// cloned authoring document scoped to the resolved appearance, preserving any other
    /// appearance layer.
    ///
    /// Returns `Ok(None)` if writing the required family overrides would exceed
    /// [`MAX_FAMILY_OVERRIDES`].
    pub fn apply_contrast_fix(
        &self,
        before: &ResolvedThemeV2,
        after: &ResolvedThemeV2,
    ) -> Result<Option<Self>, ThemeError> {
        validate::document(&self.fields)?;
        let base = self.fields.extends.as_deref().map(load_base).transpose()?;
        let appearance = after.appearance();
        let appearances: Vec<Appearance> = [Appearance::Light, Appearance::Dark]
            .into_iter()
            .filter(|mode| {
                self.fields.layer(*mode).is_some()
                    || base.is_some_and(|inherited| inherited.layer(*mode).is_some())
            })
            .collect();
        let only_appearance = appearances.as_slice() == [appearance];
        let Some(overrides) = fix_family_overrides(
            &self.fields.overrides,
            base.map_or(&[], |inherited| inherited.overrides.as_slice()),
            before,
            after,
            only_appearance,
        ) else {
            return Ok(None);
        };

        let mut next = self.clone();
        let changed_roles = changed_text_roles(before.roles(), after.roles());

        // Move any shared top-level text role that is being changed in `appearance` down into
        // the sibling appearance layer(s) so they stay untouched.
        if let Some(mut shared_roles) = next.fields.roles.take() {
            for role in TextRole::ALL {
                if role.get_override(&changed_roles).is_none() {
                    continue;
                }
                if let Some(existing) = role.take_override(&mut shared_roles) {
                    for &other in &appearances {
                        if other == appearance {
                            continue;
                        }
                        let layer = ensure_layer_mut(&mut next.fields, other);
                        let target = layer.roles.get_or_insert_with(RoleOverrides::default);
                        if role.get_override(target).is_none() {
                            role.set_override(target, existing);
                        }
                    }
                }
            }
            if shared_roles != RoleOverrides::default() {
                next.fields.roles = Some(shared_roles);
            }
        }

        let ink_changed = before.data().ink != after.data().ink;
        let pie_fill_ink_changed = after
            .family_overrides
            .get("pie")
            .map(|family| family.data.fill_ink.as_ref())
            .is_some_and(|after_pie_ink| {
                let before_pie_ink = before
                    .family_overrides
                    .get("pie")
                    .map_or(before.data().fill_ink.as_ref(), |family| {
                        family.data.fill_ink.as_ref()
                    });
                before_pie_ink != after_pie_ink
            });
        let fill_ink_changed =
            before.data().fill_ink != after.data().fill_ink || pie_fill_ink_changed;
        let has_role_changes = changed_roles != RoleOverrides::default();
        if has_role_changes || ink_changed || fill_ink_changed {
            let layer = ensure_layer_mut(&mut next.fields, appearance);
            if has_role_changes {
                merge_patch(&mut layer.roles, Some(&changed_roles), RoleOverrides::merge);
            }
            if ink_changed || fill_ink_changed {
                let data = layer.data.get_or_insert_with(DataPatch::default);
                if ink_changed {
                    data.ink = Some(after.data().ink.to_vec());
                }
                if fill_ink_changed {
                    data.fill_ink = Some(FillInk::Auto(Auto::Auto));
                }
            }
        }
        next.fields.overrides = overrides;
        if next == *self {
            return Ok(None);
        }
        validate::document(&next.fields)?;
        Ok(Some(next))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextRole {
    Primary,
    Muted,
    Title,
    Callout,
    OnEmphasis,
}

impl TextRole {
    const ALL: [Self; 5] = [
        Self::Primary,
        Self::Muted,
        Self::Title,
        Self::Callout,
        Self::OnEmphasis,
    ];

    const fn get_resolved(self, roles: &Roles) -> Color {
        match self {
            Self::Primary => roles.text_primary,
            Self::Muted => roles.text_muted,
            Self::Title => roles.text_title,
            Self::Callout => roles.text_callout,
            Self::OnEmphasis => roles.text_on_emphasis,
        }
    }

    const fn get_override(self, roles: &RoleOverrides) -> Option<Color> {
        match self {
            Self::Primary => roles.text_primary,
            Self::Muted => roles.text_muted,
            Self::Title => roles.text_title,
            Self::Callout => roles.text_callout,
            Self::OnEmphasis => roles.text_on_emphasis,
        }
    }

    fn set_override(self, roles: &mut RoleOverrides, color: Color) {
        match self {
            Self::Primary => roles.text_primary = Some(color),
            Self::Muted => roles.text_muted = Some(color),
            Self::Title => roles.text_title = Some(color),
            Self::Callout => roles.text_callout = Some(color),
            Self::OnEmphasis => roles.text_on_emphasis = Some(color),
        }
    }

    fn take_override(self, roles: &mut RoleOverrides) -> Option<Color> {
        match self {
            Self::Primary => roles.text_primary.take(),
            Self::Muted => roles.text_muted.take(),
            Self::Title => roles.text_title.take(),
            Self::Callout => roles.text_callout.take(),
            Self::OnEmphasis => roles.text_on_emphasis.take(),
        }
    }
}

fn changed_text_roles(before: &Roles, after: &Roles) -> RoleOverrides {
    let mut patch = RoleOverrides::default();
    for role in TextRole::ALL {
        let updated = role.get_resolved(after);
        if role.get_resolved(before) != updated {
            role.set_override(&mut patch, updated);
        }
    }
    patch
}

fn ensure_layer_mut(
    fields: &mut ThemeDocumentFields,
    appearance: Appearance,
) -> &mut AppearanceLayer {
    let appearances = fields.appearances.get_or_insert_with(Appearances::default);
    match appearance {
        Appearance::Light => appearances
            .light
            .get_or_insert_with(AppearanceLayer::default),
        Appearance::Dark => appearances
            .dark
            .get_or_insert_with(AppearanceLayer::default),
    }
}

fn fix_family_overrides(
    authored: &[FamilyOverride],
    inherited: &[FamilyOverride],
    before: &ResolvedThemeV2,
    after: &ResolvedThemeV2,
    only_appearance: bool,
) -> Option<Vec<FamilyOverride>> {
    let appearance = after.appearance();
    let mut overrides = authored.to_vec();
    let applies =
        |rule: &FamilyOverride| rule.appearance.is_none() || rule.appearance == Some(appearance);
    let active: Vec<(usize, &FamilyOverride)> = authored
        .iter()
        .enumerate()
        .filter(|(_, rule)| applies(rule))
        .collect();
    let writable_indices: Vec<usize> = active
        .iter()
        .filter(|(_, rule)| only_appearance || rule.appearance == Some(appearance))
        .map(|&(index, _)| index)
        .rev()
        .collect();
    let inherited_rules: Vec<&FamilyOverride> =
        inherited.iter().filter(|rule| applies(rule)).collect();

    let mut pending: BTreeMap<String, [Option<Color>; 5]> = BTreeMap::new();

    for (role_slot, role) in TextRole::ALL.into_iter().enumerate() {
        let mut last_writer: BTreeMap<&str, isize> = BTreeMap::new();
        for rule in &inherited_rules {
            if rule
                .roles
                .as_ref()
                .and_then(|roles| role.get_override(roles))
                .is_some()
            {
                for id in &rule.families {
                    last_writer.insert(id.as_str(), -1);
                }
            }
        }
        for &(index, rule) in &active {
            if rule
                .roles
                .as_ref()
                .and_then(|roles| role.get_override(roles))
                .is_some()
            {
                for id in &rule.families {
                    last_writer.insert(id.as_str(), index as isize);
                }
            }
        }

        let mut corrections: BTreeMap<&str, Color> = BTreeMap::new();
        for (id, after_family) in &after.family_overrides {
            let Some(before_family) = before.family_overrides.get(id) else {
                continue;
            };
            let before_color = role.get_resolved(&before_family.roles);
            let target = role.get_resolved(&after_family.roles);
            if before_color == target {
                continue;
            }
            if !last_writer.contains_key(id.as_str()) && role.get_resolved(after.roles()) == target
            {
                continue;
            }
            corrections.insert(id.as_str(), target);
        }
        if corrections.is_empty() {
            continue;
        }

        // Prefer editing the winning declaration before adding a role to another rule.
        for has_role in [true, false] {
            for &index in &writable_indices {
                let rule_has_role = overrides[index]
                    .roles
                    .as_ref()
                    .and_then(|roles| role.get_override(roles))
                    .is_some();
                if rule_has_role != has_role {
                    continue;
                }
                let winners: Vec<String> = overrides[index]
                    .families
                    .iter()
                    .filter(|id| {
                        last_writer.get(id.as_str()).copied().unwrap_or(-1) <= index as isize
                    })
                    .cloned()
                    .collect();
                let Some(first) = winners.first() else {
                    continue;
                };
                let Some(&color) = corrections.get(first.as_str()) else {
                    continue;
                };
                if !winners
                    .iter()
                    .all(|id| corrections.get(id.as_str()) == Some(&color))
                {
                    continue;
                }
                let target_roles = overrides[index]
                    .roles
                    .get_or_insert_with(RoleOverrides::default);
                role.set_override(target_roles, color);
                for id in winners {
                    corrections.remove(id.as_str());
                    if let Some((stable_id, _)) = after.family_overrides.get_key_value(&id) {
                        last_writer.insert(stable_id.as_str(), index as isize);
                    }
                }
            }
        }

        for (id, color) in corrections {
            pending.entry(id.to_owned()).or_default()[role_slot] = Some(color);
        }
    }

    // Group identical pending role patches so families share one appearance-scoped override.
    let mut group_order: Vec<[Option<Color>; 5]> = Vec::new();
    let mut grouped_families: Vec<Vec<String>> = Vec::new();
    for (id, key) in pending {
        if let Some(pos) = group_order.iter().position(|existing| existing == &key) {
            grouped_families[pos].push(id);
        } else {
            group_order.push(key);
            grouped_families.push(vec![id]);
        }
    }

    for (key, families) in group_order.into_iter().zip(grouped_families) {
        let mut roles = RoleOverrides::default();
        for (role, color) in TextRole::ALL.into_iter().zip(key) {
            if let Some(color) = color {
                role.set_override(&mut roles, color);
            }
        }
        for chunk in families.chunks(MAX_FAMILIES_PER_OVERRIDE) {
            if overrides.len() == MAX_FAMILY_OVERRIDES {
                return None;
            }
            overrides.push(FamilyOverride {
                families: chunk.to_vec(),
                appearance: Some(appearance),
                roles: Some(roles.clone()),
                form: None,
                elevation: None,
                typography: None,
                node_ordinal_palette: None,
            });
        }
    }
    Some(overrides)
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
