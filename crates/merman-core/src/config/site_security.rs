use crate::config::{
    mirror_legacy_font_family_into_theme_variables_value, replace_value_nonrecursive,
};
use crate::json_value::{clone_value_nonrecursive, drop_value_nonrecursive};
use merman_model::config::MermaidConfig;
use serde_json::Value;
use std::collections::HashSet;

pub(super) const HARDENED_SECURE_KEYS: &[&str] = &[
    "secure",
    "securityLevel",
    "startOnLoad",
    "maxTextSize",
    "suppressErrorRendering",
    "maxEdges",
    "themeCSS",
    "dompurifyConfig",
];

const HOST_THEME_LOCK_KEYS: &[&str] =
    &["theme", "themeVariables", "darkMode", "fontFamily", "look"];

pub(super) fn canonical_theme_name(
    name: &str,
    policy: crate::CompatibilityPolicy,
) -> Option<&'static str> {
    if name == "null" {
        Some("null")
    } else if policy.is_mermaid_13() {
        crate::MermaidThemeId::canonical_name(name)
    } else {
        crate::MermaidThemeId::parse(name)
            .ok()
            .map(crate::MermaidThemeId::as_str)
    }
}

pub(super) fn normalized_site_theme(
    config: &MermaidConfig,
    policy: crate::CompatibilityPolicy,
) -> Option<&'static str> {
    let name = config.get_str("theme")?;
    let canonical = canonical_theme_name(name, policy).unwrap_or("default");
    (name != canonical).then_some(canonical)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum SiteSecurityPolicy {
    #[default]
    Hardened,
    #[cfg(all(feature = "lean-presentation", feature = "compat-json"))]
    UpstreamCompat,
}

impl SiteSecurityPolicy {
    pub(crate) fn normalize_overrides(
        self,
        overrides: &mut Value,
        previous: Option<&Value>,
    ) -> Option<Value> {
        mirror_legacy_font_family_into_theme_variables_value(overrides);
        let root = overrides.as_object_mut()?;
        if root.get("theme").is_some_and(|value| {
            !value.is_null()
                && !value.as_str().is_some_and(|name| {
                    canonical_theme_name(name, crate::CompatibilityPolicy::Mermaid13).is_some()
                })
        }) && let Some(theme) = crate::generated::upstream_default_config().get("theme")
            && let Some(old) = root.insert("theme".to_owned(), clone_value_nonrecursive(theme))
        {
            drop_value_nonrecursive(old);
        }

        let secure = root.get_mut("secure")?;
        let Some(additional) = secure.as_array() else {
            if let Some(malformed) = root.remove("secure") {
                drop_value_nonrecursive(malformed);
            }
            return None;
        };
        let merged = match self {
            Self::Hardened => hardened_locks(previous, additional.iter().filter_map(Value::as_str)),
            #[cfg(all(feature = "lean-presentation", feature = "compat-json"))]
            Self::UpstreamCompat => clone_value_nonrecursive(secure),
        };
        replace_value_nonrecursive(secure, clone_value_nonrecursive(&merged));
        Some(merged)
    }
}

fn hardened_locks<'a>(
    previous: Option<&'a Value>,
    additional: impl Iterator<Item = &'a str>,
) -> Value {
    let mut seen = HashSet::new();
    let locks = HARDENED_SECURE_KEYS
        .iter()
        .copied()
        .chain(
            previous
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .chain(additional)
        .filter(|key| seen.insert(*key))
        .map(|key| Value::String(key.to_owned()))
        .collect();
    Value::Array(locks)
}

pub(super) fn hardened_secure_value() -> Value {
    Value::Array(
        HARDENED_SECURE_KEYS
            .iter()
            .map(|key| Value::String((*key).to_owned()))
            .collect(),
    )
}

pub(crate) fn authored_site_authority<'a>(
    overrides: &'a MermaidConfig,
    upstream: &'a MermaidConfig,
) -> &'a MermaidConfig {
    if overrides.get("secure").is_some_and(Value::is_array) {
        overrides
    } else {
        upstream
    }
}

/// Protects a host-selected theme and its appearance settings against source overrides.
pub fn lock_site_theme(config: &mut MermaidConfig) {
    let locked = hardened_locks(config.get("secure"), HOST_THEME_LOCK_KEYS.iter().copied());
    config.set_value("secure", locked);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn theme_lock_keeps_the_host_and_default_keys() {
        let mut config = MermaidConfig::from_value(json!({"secure": ["theme", "fontSize"]}));
        lock_site_theme(&mut config);
        lock_site_theme(&mut config);
        assert_eq!(
            config.get("secure"),
            Some(&json!([
                "secure",
                "securityLevel",
                "startOnLoad",
                "maxTextSize",
                "suppressErrorRendering",
                "maxEdges",
                "themeCSS",
                "dompurifyConfig",
                "theme",
                "fontSize",
                "themeVariables",
                "darkMode",
                "fontFamily",
                "look"
            ]))
        );
    }
}
