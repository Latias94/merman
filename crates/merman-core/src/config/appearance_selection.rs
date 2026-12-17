use super::{config_values_equal, site_security::canonical_theme_name};
use crate::{CompatibilityPolicy, MermaidConfig, OperationControl, OperationControlResult, family};
use serde_json::Value;
use std::borrow::Cow;

pub(super) const APPEARANCE_KEYS: [&str; 3] = ["theme", "look", "layout"];

#[derive(Clone, Copy)]
pub(super) enum AppearanceOrigin {
    Source,
    Initialize,
    Default,
}

pub(super) fn select_appearance_value<'a>(
    section: &str,
    key: &str,
    source: &'a MermaidConfig,
    initialize: &'a MermaidConfig,
    site_defaults: Option<&'a MermaidConfig>,
    defaults: &'a MermaidConfig,
    policy: CompatibilityPolicy,
) -> Option<(Cow<'a, Value>, AppearanceOrigin)> {
    let selected = [
        Some((source, AppearanceOrigin::Source)),
        Some((initialize, AppearanceOrigin::Initialize)),
        site_defaults.map(|layer| (layer, AppearanceOrigin::Default)),
    ]
    .into_iter()
    .flatten()
    .find_map(|(layer, origin)| {
        read_appearance(layer, section, key, policy).map(|value| (value, origin))
    });
    if selected.is_some() {
        return selected;
    }
    if section == "mindmap" && key == "layout" {
        let layout = if policy.is_mermaid_13() {
            "tidy-tree"
        } else {
            "cose-bilkent"
        };
        return Some((
            Cow::Owned(Value::String(layout.to_owned())),
            AppearanceOrigin::Default,
        ));
    }
    read_appearance(defaults, section, key, policy).map(|value| (value, AppearanceOrigin::Default))
}

/// Selects the identifiers used by semantic consumers without evaluating a theme.
pub(crate) fn resolve_semantic_appearance(
    diagram_type: &str,
    source: &MermaidConfig,
    initialize: &MermaidConfig,
    defaults: &MermaidConfig,
    policy: CompatibilityPolicy,
    effective: &mut MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<()> {
    let section = family::config_namespace_for_diagram_type(diagram_type).unwrap_or(diagram_type);
    for key in APPEARANCE_KEYS {
        control.checkpoint()?;
        let Some((value, _)) =
            select_appearance_value(section, key, source, initialize, None, defaults, policy)
        else {
            continue;
        };
        let value = value.as_ref();
        let section_has_key = effective.get_path(&[section, key]).is_some();
        if !appearance_value_matches(effective.get(key), value, control)? {
            effective.set_value(
                key,
                crate::json_value::clone_value_nonrecursive_with_control(value, control)?,
            );
        }
        if section_has_key
            && !appearance_value_matches(effective.get_path(&[section, key]), value, control)?
        {
            effective.set_value(
                &format!("{section}.{key}"),
                crate::json_value::clone_value_nonrecursive_with_control(value, control)?,
            );
        }
    }
    control.checkpoint()
}

pub(super) fn appearance_value_matches(
    current: Option<&Value>,
    selected: &Value,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    match current {
        Some(current) => config_values_equal(current, selected, Some(control)),
        None => Ok(false),
    }
}

fn read_appearance<'a>(
    layer: &'a MermaidConfig,
    section: &str,
    key: &str,
    policy: CompatibilityPolicy,
) -> Option<Cow<'a, Value>> {
    [layer.get_path(&[section, key]), layer.get(key)]
        .into_iter()
        .flatten()
        .find_map(|value| match key {
            "theme" => {
                let name = value.as_str()?;
                let canonical = canonical_theme_name(name, policy)?;
                Some(if name == canonical {
                    Cow::Borrowed(value)
                } else {
                    Cow::Owned(canonical.into())
                })
            }
            "look" => match value.as_str()? {
                "classic" | "neo" | "handDrawn" => Some(Cow::Borrowed(value)),
                look if matches!(look.trim(), "handDrawn" | "sketch") => {
                    Some(Cow::Owned("handDrawn".into()))
                }
                _ => None,
            },
            // Unknown names and non-string values remain the layout registry's responsibility.
            "layout" => Some(Cow::Borrowed(value)),
            _ => None,
        })
}

/// Reports whether a source-authored config selects a Mermaid theme for this diagram type.
/// Pass the parse result's authored `config` rather than its effective config.
pub fn source_declares_theme(config: &MermaidConfig, diagram_type: &str) -> bool {
    let section = family::config_namespace_for_diagram_type(diagram_type).unwrap_or(diagram_type);
    read_appearance(config, section, "theme", CompatibilityPolicy::default()).is_some()
}
