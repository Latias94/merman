use std::collections::{BTreeMap, BTreeSet};

use super::compile::{concrete_appearances, load_base};
use super::contrast::ContrastRole;
use super::document::{
    AppearanceLayer, Appearances, Auto, DataPatch, FamilyOverride, FillInk, FormPatch,
    RoleOverrides, SeedPatch, ThemeDocumentFields, TypographyPatch, merge_patch,
};
use super::{
    Appearance, Color, DataPalette, MAX_FAMILIES_PER_OVERRIDE, MAX_FAMILY_OVERRIDES,
    ResolvedThemeV2, Roles, ThemeCompiler, ThemeDocumentV2, ThemeError, validate,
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
    /// Returns `Ok(None)` if the proposed adjustments cannot be faithfully represented within
    /// the Theme v2 document schema (for example, exceeding [`MAX_FAMILY_OVERRIDES`] or
    /// requiring a different explicit label color for each categorical fill).
    pub fn apply_contrast_fix(
        &self,
        before: &ResolvedThemeV2,
        after: &ResolvedThemeV2,
    ) -> Result<Option<Self>, ThemeError> {
        validate::document(&self.fields)?;
        let base = self.fields.extends.as_deref().map(load_base).transpose()?;
        let appearance = after.appearance();
        let appearances = concrete_appearances(base.into_iter().chain([&self.fields]));
        let only_appearance = appearances.as_slice() == [appearance];

        let mut shared_base = self.clone();
        let changed_roles = changed_contrast_roles(before.roles(), after.roles());

        // Move any shared top-level role that is being changed in `appearance` down into
        // the sibling appearance layer(s) so they stay untouched.
        if let Some(mut shared_roles) = shared_base.fields.roles.take() {
            for &role in ContrastRole::ALL {
                if role.get_override(&changed_roles).is_none() {
                    continue;
                }
                if let Some(existing) = role.override_mut(&mut shared_roles).take() {
                    for &other in &appearances {
                        if other == appearance {
                            continue;
                        }
                        let layer = ensure_layer_mut(&mut shared_base.fields, other);
                        let target = layer.roles.get_or_insert_with(RoleOverrides::default);
                        if role.get_override(target).is_none() {
                            *role.override_mut(target) = Some(existing);
                        }
                    }
                }
            }
            if shared_roles != RoleOverrides::default() {
                shared_base.fields.roles = Some(shared_roles);
            }
        }

        let ink_changed = before.data().ink != after.data().ink;
        let fill_ink_patch = if fill_ink_matches(before.data(), after.data()) {
            None
        } else if let Some(patch) = authored_fill_ink(after.data()) {
            Some(patch)
        } else {
            return Ok(None);
        };
        let has_role_changes = changed_roles != RoleOverrides::default();
        let shared_changed = has_role_changes || ink_changed || fill_ink_patch.is_some();
        let mut next = shared_base;
        if shared_changed {
            let layer = ensure_layer_mut(&mut next.fields, appearance);
            if has_role_changes {
                merge_patch(&mut layer.roles, Some(&changed_roles), RoleOverrides::merge);
            }
            if ink_changed || fill_ink_patch.is_some() {
                let data = layer.data.get_or_insert_with(DataPatch::default);
                if ink_changed {
                    data.ink = Some(after.data().ink.to_vec());
                }
                if let Some(fill_ink) = fill_ink_patch {
                    data.fill_ink = Some(fill_ink);
                }
            }
        }
        let with_shared_fixes = shared_changed
            .then(|| ThemeCompiler::new().compile(&next, Some(appearance)))
            .transpose()?;
        let Some(overrides) = fix_family_overrides(
            &next.fields.overrides,
            with_shared_fixes.as_deref().unwrap_or(before),
            after,
            only_appearance,
        ) else {
            return Ok(None);
        };
        next.fields.overrides = overrides;
        if next == *self {
            return Ok(None);
        }
        validate::document(&next.fields)?;
        let recompiled = ThemeCompiler::new().compile(&next, Some(appearance))?;
        Ok(fixed_document_matches_preview(&recompiled, after).then_some(next))
    }
}

fn fill_ink_matches(left: &DataPalette, right: &DataPalette) -> bool {
    left.fill_ink == right.fill_ink && left.automatic_fill_ink == right.automatic_fill_ink
}

fn authored_fill_ink(palette: &DataPalette) -> Option<FillInk> {
    if palette.automatic_fill_ink {
        return Some(FillInk::Auto(Auto::Auto));
    }
    let (&first, rest) = palette.fill_ink.split_first()?;
    rest.iter()
        .all(|&color| color == first)
        .then_some(FillInk::Color(first))
}

fn fixed_document_matches_preview(recompiled: &ResolvedThemeV2, preview: &ResolvedThemeV2) -> bool {
    if recompiled.data().ink != preview.data().ink
        || !fill_ink_matches(recompiled.data(), preview.data())
    {
        return false;
    }
    for &role in ContrastRole::ALL {
        if role.color(recompiled.roles()) != role.color(preview.roles()) {
            return false;
        }
    }
    for id in preview
        .family_overrides
        .keys()
        .chain(recompiled.family_overrides.keys())
    {
        let recompiled_family = recompiled.family(id);
        let preview_family = preview.family(id);
        if recompiled_family.data.ink != preview_family.data.ink
            || !fill_ink_matches(&recompiled_family.data, &preview_family.data)
        {
            return false;
        }
        for &role in ContrastRole::ALL {
            if role.color(&recompiled_family.roles) != role.color(&preview_family.roles) {
                return false;
            }
        }
    }
    let recompiled_has_new_low_contrast = recompiled.notices().iter().any(|notice| {
        matches!(notice, super::ThemeNotice::LowContrast { .. })
            && !preview.notices().contains(notice)
    });
    !recompiled_has_new_low_contrast
}

fn changed_contrast_roles(before: &Roles, after: &Roles) -> RoleOverrides {
    let mut patch = RoleOverrides::default();
    for &role in ContrastRole::ALL {
        let updated = role.color(after);
        if role.color(before) != updated {
            *role.override_mut(&mut patch) = Some(updated);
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
    with_shared_fixes: &ResolvedThemeV2,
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
    let writable: Vec<_> = active
        .iter()
        .filter(|(_, rule)| only_appearance || rule.appearance == Some(appearance))
        .copied()
        .rev()
        .collect();
    let families: BTreeSet<_> = after
        .family_overrides
        .keys()
        .chain(with_shared_fixes.family_overrides.keys())
        .map(String::as_str)
        .collect();
    type Corrections = (RoleOverrides, DataPatch);
    let mut pending: BTreeMap<String, Corrections> = BTreeMap::new();

    for &role in ContrastRole::ALL {
        let corrections = families.iter().filter_map(|&id| {
            let target = role.color(&after.family(id).roles);
            (role.color(&with_shared_fixes.family(id).roles) != target).then_some((id, target))
        });
        let read = |rule: &FamilyOverride| {
            rule.roles
                .as_ref()
                .and_then(|roles| role.get_override(roles))
                .is_some()
        };
        let write = |roles: &mut RoleOverrides, color: Color| {
            *role.override_mut(roles) = Some(color);
        };
        for (id, color) in place_family_corrections(
            &mut overrides,
            &active,
            &writable,
            corrections.collect(),
            read,
            |rule, &color| write(rule.roles.get_or_insert_with(RoleOverrides::default), color),
        ) {
            write(&mut pending.entry(id.to_owned()).or_default().0, color);
        }
    }
    let inks = families.iter().filter_map(|&id| {
        let target = &after.family(id).data.ink;
        (with_shared_fixes.family(id).data.ink != *target).then(|| (id, target.to_vec()))
    });
    for (id, ink) in place_family_corrections(
        &mut overrides,
        &active,
        &writable,
        inks.collect(),
        |rule| rule.data.as_ref().is_some_and(|data| data.ink.is_some()),
        |rule, ink| rule.data.get_or_insert_with(DataPatch::default).ink = Some(ink.clone()),
    ) {
        pending.entry(id.to_owned()).or_default().1.ink = Some(ink);
    }
    let mut fill_inks = BTreeMap::new();
    for id in families {
        let family = after.family(id);
        if !fill_ink_matches(&with_shared_fixes.family(id).data, &family.data) {
            fill_inks.insert(id, authored_fill_ink(&family.data)?);
        }
    }
    for (id, fill_ink) in place_family_corrections(
        &mut overrides,
        &active,
        &writable,
        fill_inks,
        |rule| {
            rule.data
                .as_ref()
                .is_some_and(|data| data.fill_ink.is_some())
        },
        |rule, &ink| rule.data.get_or_insert_with(DataPatch::default).fill_ink = Some(ink),
    ) {
        pending.entry(id.to_owned()).or_default().1.fill_ink = Some(fill_ink);
    }

    let mut group_order: Vec<Corrections> = Vec::new();
    let mut grouped_families: Vec<Vec<String>> = Vec::new();
    for (id, key) in pending {
        if let Some(pos) = group_order.iter().position(|existing| existing == &key) {
            grouped_families[pos].push(id);
        } else {
            group_order.push(key);
            grouped_families.push(vec![id]);
        }
    }

    for ((roles, data), families) in group_order.into_iter().zip(grouped_families) {
        for chunk in families.chunks(MAX_FAMILIES_PER_OVERRIDE) {
            if overrides.len() == MAX_FAMILY_OVERRIDES {
                return None;
            }
            overrides.push(FamilyOverride {
                families: chunk.to_vec(),
                appearance: Some(appearance),
                roles: (roles != RoleOverrides::default()).then(|| roles.clone()),
                data: (data != DataPatch::default()).then(|| data.clone()),
                form: None,
                elevation: None,
                typography: None,
                node_ordinal_palette: None,
            });
        }
    }
    Some(overrides)
}

fn place_family_corrections<'a, T: PartialEq>(
    overrides: &mut [FamilyOverride],
    active: &[(usize, &'a FamilyOverride)],
    writable: &[(usize, &'a FamilyOverride)],
    mut corrections: BTreeMap<&'a str, T>,
    has_value: impl Fn(&FamilyOverride) -> bool,
    set_value: impl Fn(&mut FamilyOverride, &T),
) -> BTreeMap<&'a str, T> {
    if corrections.is_empty() {
        return corrections;
    }
    let mut last_writer = BTreeMap::new();
    for &(index, rule) in active {
        if has_value(rule) {
            last_writer.extend(rule.families.iter().map(|id| (id.as_str(), index)));
        }
    }
    for prefer_existing in [true, false] {
        for &(index, authored) in writable {
            let rule = &mut overrides[index];
            if has_value(rule) != prefer_existing {
                continue;
            }
            let ids = authored
                .families
                .iter()
                .map(String::as_str)
                .filter(|id| last_writer.get(id).is_none_or(|&last| last <= index));
            let Some(value) = ids.clone().next().and_then(|id| corrections.get(id)) else {
                continue;
            };
            if ids.clone().all(|id| corrections.get(id) == Some(value)) {
                set_value(rule, value);
                let affected: Vec<_> = ids.collect();
                for id in affected {
                    corrections.remove(id);
                    last_writer.insert(id, index);
                }
            }
        }
    }
    corrections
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
