#[cfg(feature = "lean-presentation")]
pub(crate) mod presentation;

use crate::json_value::drop_value_nonrecursive;
use crate::{OperationControl, OperationControlResult};
use merman_model::config::MermaidConfig;
pub(crate) use merman_model::config::replace_value_nonrecursive;
use merman_model::config::values_equal_controlled as config_values_equal;
use serde_json::{Map, Value};
use std::collections::HashSet;

#[cfg(feature = "lean-presentation")]
mod appearance;
mod appearance_selection;
pub(crate) mod compatibility;
mod resolution;
mod site_security;
mod site_state;
mod source_presentation;
#[cfg(feature = "lean-presentation")]
pub(crate) use appearance::{AppearanceDecision, MaterializationPlan};
pub(crate) use appearance_selection::resolve_semantic_appearance;
pub use appearance_selection::source_declares_theme;
pub(crate) use resolution::{ConfigResolutionMode, ConfigResolutionPipeline};
#[cfg(test)]
use site_security::HARDENED_SECURE_KEYS;
pub use site_security::lock_site_theme;
pub(crate) use site_state::SiteConfigState;
pub use site_state::merge_site_config_layers;
pub(crate) use source_presentation::is_presentation_field;
#[cfg(all(
    feature = "source-config",
    not(all(feature = "css-styles", feature = "rich-html"))
))]
pub(crate) use source_presentation::validate_source_capabilities_controlled;
pub use source_presentation::{
    UntrustedSiteConfigError, validate_untrusted_site_config,
    validate_untrusted_site_config_ordered,
};

/// Test-only observations of actual JSON copy-on-write and operation appearance work.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConfigWork {
    pub(crate) json_cow_copies: usize,
    pub(crate) appearance_selections: usize,
    pub(crate) selected_theme_materializations: usize,
    pub(crate) authored_path_validations: usize,
}

#[cfg(test)]
thread_local! {
    static CONFIG_WORK: std::cell::RefCell<Vec<ConfigWork>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn record_config_work(mut record: impl FnMut(&mut ConfigWork)) {
    CONFIG_WORK.with(|scopes| {
        for scope in scopes.borrow_mut().iter_mut() {
            record(scope);
        }
    });
}

#[cfg(test)]
pub(crate) fn measure_config_work<T>(operation: impl FnOnce() -> T) -> (T, ConfigWork) {
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            CONFIG_WORK.with(|scopes| {
                scopes.borrow_mut().pop();
            });
        }
    }
    CONFIG_WORK.with(|scopes| scopes.borrow_mut().push(ConfigWork::default()));
    let scope = Scope;
    let (result, json_cow_copies) =
        merman_model::config::test_support::measure_cow_copies(operation);
    let mut work =
        CONFIG_WORK.with(|scopes| *scopes.borrow().last().expect("active config work scope"));
    work.json_cow_copies = json_cow_copies;
    drop(scope);
    (result, work)
}

pub(crate) fn apply_hardened_site_policy(config: &mut MermaidConfig) {
    config.set_value("secure", site_security::hardened_secure_value());
}

pub(crate) fn authored_source_overrides(
    authority: &MermaidConfig,
    mut overrides: MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<MermaidConfig> {
    control.checkpoint()?;
    if overrides.is_empty_object() {
        return Ok(overrides);
    }
    remove_secure_keys_recursive(authority.get("secure"), overrides.as_value_mut(), control)?;
    control.checkpoint()?;
    Ok(overrides)
}

pub(crate) fn source_filtered_overrides(
    authority: &MermaidConfig,
    overrides: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<MermaidConfig> {
    let mut filtered = overrides.clone();
    if filtered.is_empty_object() {
        return Ok(filtered);
    }
    control.checkpoint()?;
    // Normalize legacy typography before authority checks so a locked themeVariables or
    // fontFamily key cannot be reintroduced through the other spelling after filtering.
    mirror_legacy_font_family_into_theme_variables(&mut filtered);
    remove_secure_keys_recursive(authority.get("secure"), filtered.as_value_mut(), control)?;
    source_presentation::filter(filtered.as_value_mut(), control)?;
    Ok(filtered)
}

fn remove_secure_keys_recursive(
    secure: Option<&Value>,
    overrides: &mut Value,
    control: &OperationControl,
) -> OperationControlResult<()> {
    // These keys are reserved even when a host supplies a different secure list.
    const RESERVED_SOURCE_KEYS: &[&str] = &[
        "secure",
        "__proto__",
        "constructor",
        "prototype",
        "dompurifyConfig",
    ];
    enum ConfigPosition {
        Root,
        Grid,
        GridPlacements,
        Other,
    }
    let mut blocked: HashSet<&str> = RESERVED_SOURCE_KEYS.iter().copied().collect();
    let mut blocked_in_order = RESERVED_SOURCE_KEYS.to_vec();
    if let Some(items) = secure.and_then(Value::as_array) {
        for (index, key) in items.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if let Some(key) = key.as_str()
                && blocked.insert(key)
            {
                blocked_in_order.push(key);
            }
        }
    }

    let mut stack = vec![(overrides, ConfigPosition::Root)];
    let mut visited = 0usize;
    while let Some((current, position)) = stack.pop() {
        if visited.is_multiple_of(64) {
            control.checkpoint()?;
        }
        visited += 1;
        match current {
            Value::Object(map) => {
                // Grid validates this dictionary separately, where keys are node IDs.
                let is_grid_node_id = |key: &str| {
                    matches!(position, ConfigPosition::GridPlacements) && key == "dompurifyConfig"
                };
                if map.len() < blocked.len() {
                    let mut cancelled = Ok(());
                    let mut index = 0usize;
                    map.retain(|key, value| {
                        if index != 0 && index.is_multiple_of(64) && cancelled.is_ok() {
                            cancelled = control.checkpoint();
                        }
                        index += 1;
                        if cancelled.is_ok()
                            && !is_grid_node_id(key)
                            && blocked.contains(key.as_str())
                        {
                            drop_value_nonrecursive(std::mem::take(value));
                            false
                        } else {
                            true
                        }
                    });
                    cancelled?;
                } else {
                    for (index, &key) in blocked_in_order.iter().enumerate() {
                        if index != 0 && index.is_multiple_of(64) {
                            control.checkpoint()?;
                        }
                        if !is_grid_node_id(key)
                            && let Some(old) = map.remove(key)
                        {
                            drop_value_nonrecursive(old);
                        }
                    }
                }
                for (key, child) in map.iter_mut().rev() {
                    let child_position = match (&position, key.as_str()) {
                        (ConfigPosition::Root, "grid") => ConfigPosition::Grid,
                        (ConfigPosition::Grid, "placements") => ConfigPosition::GridPlacements,
                        _ => ConfigPosition::Other,
                    };
                    stack.push((child, child_position));
                }
            }
            Value::Array(items) => {
                for child in items.iter_mut().rev() {
                    stack.push((child, ConfigPosition::Other));
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }
    Ok(())
}

pub(crate) fn mirror_legacy_font_family_into_theme_variables(config: &mut MermaidConfig) {
    let value = config.as_value_mut();
    mirror_legacy_font_family_into_theme_variables_value(value);
}

pub(crate) fn mirror_legacy_font_family_into_theme_variables_value(value: &mut Value) {
    let Some(font_family) = legacy_font_family_for_mirroring(value).map(str::to_owned) else {
        return;
    };
    let Some(root) = value.as_object_mut() else {
        return;
    };

    let theme_variables = root
        .entry("themeVariables")
        .or_insert_with(|| Value::Object(Map::new()));
    if !theme_variables.is_object() {
        replace_value_nonrecursive(theme_variables, Value::Object(Map::new()));
    }
    if let Some(theme_variables) = theme_variables.as_object_mut()
        && let Some(old) =
            theme_variables.insert("fontFamily".to_string(), Value::String(font_family))
    {
        drop_value_nonrecursive(old);
    }
}

pub(crate) fn legacy_font_family_for_mirroring(value: &Value) -> Option<&str> {
    let root = value.as_object()?;
    let font_family = root
        .get("fontFamily")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    let has_theme_font_family = root
        .get("themeVariables")
        .and_then(Value::as_object)
        .and_then(|theme_variables| theme_variables.get("fontFamily"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_theme_font_family {
        None
    } else {
        Some(font_family)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secure_key_filter_handles_wide_authority_and_deep_removed_values() {
        let mut secure = (0..1_024)
            .map(|index| json!(format!("blocked{index}")))
            .collect::<Vec<_>>();
        secure.extend([json!("blocked0"), Value::Null, json!("dompurifyConfig")]);
        let secure = Value::Array(secure);
        let mut value = Value::Null;
        for _ in 0..5_000 {
            value = Value::Array(vec![value]);
        }
        let mut overrides = crate::json_value::ManagedJson::from(json!({
            "items": [{ "keep": true, "blocked0": null, "constructor": false }],
            "grid": { "placements": { "dompurifyConfig": { "blocked1023": true, "row": 1 } } },
        }));
        overrides.as_value_mut()["items"][0]["blocked0"] = value;
        remove_secure_keys_recursive(
            Some(&secure),
            overrides.as_value_mut(),
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(
            overrides.as_value(),
            &json!({
                "items": [{ "keep": true }],
                "grid": { "placements": { "dompurifyConfig": { "row": 1 } } },
            })
        );
    }

    #[test]
    fn mirror_legacy_font_family_populates_missing_theme_variable() {
        let mut cfg = MermaidConfig::from_value(json!({
            "fontFamily": "Courier"
        }));

        mirror_legacy_font_family_into_theme_variables(&mut cfg);

        assert_eq!(cfg.get_str("themeVariables.fontFamily"), Some("Courier"));
    }

    #[test]
    fn mirror_legacy_font_family_preserves_explicit_theme_variable() {
        let mut cfg = MermaidConfig::from_value(json!({
            "fontFamily": "Courier",
            "themeVariables": {
                "fontFamily": "Inter"
            }
        }));

        mirror_legacy_font_family_into_theme_variables(&mut cfg);

        assert_eq!(cfg.get_str("themeVariables.fontFamily"), Some("Inter"));
    }

    #[test]
    fn upstream_secure_key_list_matches_mermaid_runtime() {
        let upstream = crate::generated::upstream_default_config();
        let secure = upstream
            .as_value()
            .get("secure")
            .and_then(Value::as_array)
            .expect("upstream secure array")
            .iter()
            .map(|value| value.as_str().expect("secure key string"))
            .collect::<Vec<_>>();

        assert_eq!(
            secure,
            [
                "secure",
                "securityLevel",
                "startOnLoad",
                "maxTextSize",
                "suppressErrorRendering",
                "maxEdges"
            ]
        );
    }

    #[test]
    fn default_site_config_applies_hardened_secure_policy() {
        let default = crate::generated::default_site_config();
        let secure = default
            .as_value()
            .get("secure")
            .and_then(Value::as_array)
            .expect("hardened secure array")
            .iter()
            .map(|value| value.as_str().expect("secure key string"))
            .collect::<Vec<_>>();

        assert_eq!(secure, HARDENED_SECURE_KEYS);
    }

    #[test]
    #[cfg(feature = "css-styles")]
    fn secure_filtered_overrides_removes_default_secure_keys_recursively() {
        let site_config = crate::generated::default_site_config();
        let overrides = MermaidConfig::from_value(json!({
            "securityLevel": "loose",
            "fontFamily": "diagram-font",
            "flowchart": {
                "securityLevel": "sandbox",
                "htmlLabels": false,
                "nested": [
                    {
                        "securityLevel": "loose",
                        "shape": "rect"
                    }
                ]
            }
        }));

        let filtered =
            source_filtered_overrides(&site_config, &overrides, &OperationControl::new()).unwrap();

        assert_eq!(filtered.get_str("fontFamily"), Some("diagram-font"));
        assert_eq!(filtered.get_bool("flowchart.htmlLabels"), Some(false));
        assert_eq!(
            filtered.as_value()["flowchart"]["nested"][0]["shape"],
            json!("rect")
        );
        assert!(filtered.get_str("securityLevel").is_none());
        assert!(filtered.get_str("flowchart.securityLevel").is_none());
        assert!(
            filtered.as_value()["flowchart"]["nested"][0]
                .get("securityLevel")
                .is_none()
        );
    }

    #[test]
    fn secure_filtered_overrides_keeps_the_merged_secure_policy() {
        let mut site_config = crate::generated::default_site_config();
        site_config.deep_merge(&json!({
            "secure": ["fontSize"]
        }));
        let overrides = MermaidConfig::from_value(json!({
            "secure": ["theme"],
            "fontSize": 99,
            "securityLevel": "loose",
            "theme": "dark"
        }));

        let filtered =
            source_filtered_overrides(&site_config, &overrides, &OperationControl::new()).unwrap();

        assert!(filtered.as_value().get("secure").is_none());
        assert!(filtered.as_value().get("fontSize").is_none());
        assert!(filtered.get_str("securityLevel").is_none());
        assert_eq!(filtered.get_str("theme"), Some("dark"));
    }
}
