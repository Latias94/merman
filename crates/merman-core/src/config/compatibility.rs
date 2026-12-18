#[cfg(feature = "editor-facts")]
use crate::DiagramWarningFact;
use crate::{CompatibilityPolicy, MermaidConfig, OperationControl};
use merman_model::config::{default_max_edges_for, resolve_max_edges};
use merman_model::resources::ResourceProfile;
use serde_json::Value;

pub(crate) fn resource_profile(control: &OperationControl) -> ResourceProfile {
    control
        .input_resource_policy()
        .map_or(ResourceProfile::Interactive, |policy| policy.profile())
}

fn max_edges_default(policy: CompatibilityPolicy) -> Value {
    default_max_edges_for(policy, ResourceProfile::Interactive).into()
}

pub(crate) fn semantic_site_defaults(policy: CompatibilityPolicy) -> MermaidConfig {
    if policy.is_mermaid_13() {
        static DEFAULTS: std::sync::OnceLock<MermaidConfig> = std::sync::OnceLock::new();
        return DEFAULTS
            .get_or_init(|| {
                let mut config = crate::generated::default_site_config();
                config.set_value("maxEdges", max_edges_default(policy));
                config.set_value(
                    "json",
                    serde_json::json!({ "maxValueWidth": 300, "useMaxWidth": true }),
                );
                config
            })
            .clone();
    }
    crate::generated::default_site_config()
}

#[cfg(feature = "lean-presentation")]
pub(crate) fn presentation_site_defaults(
    policy: CompatibilityPolicy,
) -> super::presentation::SourcePresentationConfig {
    let mut config =
        crate::generated::default_presentation_config().with_compatibility_policy(policy);
    if policy.is_mermaid_13() {
        config.set_computed_value("maxEdges", max_edges_default(policy));
        config.set_computed_value(
            "json",
            serde_json::json!({ "maxValueWidth": 300, "useMaxWidth": true }),
        );
    }
    config
}

pub(crate) fn max_edges_ceiling(
    config: &MermaidConfig,
    policy: CompatibilityPolicy,
    control: &OperationControl,
) -> Option<usize> {
    let profile = resource_profile(control);
    let limit = default_max_edges_for(policy, profile);
    (policy.is_mermaid_13()
        && profile == ResourceProfile::Constrained
        && resolve_max_edges(config, limit) > limit)
        .then_some(limit)
}

pub(crate) fn reject_yaml_anchors(
    policy: CompatibilityPolicy,
    config: &MermaidConfig,
    control: &OperationControl,
) -> bool {
    policy.is_mermaid_13()
        || resource_profile(control) == ResourceProfile::Constrained
        || config.get_str("securityLevel") == Some("stricter")
}

pub(crate) fn legacy_security_level(
    policy: CompatibilityPolicy,
    config: &MermaidConfig,
) -> Option<&str> {
    let level = config.get_str("securityLevel")?;
    (policy.is_mermaid_13() && matches!(level, "antiscript" | "sandbox")).then_some(level)
}

#[cfg(feature = "editor-facts")]
pub(crate) fn security_warning(level: &str) -> DiagramWarningFact {
    DiagramWarningFact::new(
        "merman.config.security_level_normalized",
        format!("Mermaid 13 treats securityLevel '{level}' as 'strict'"),
    )
}

pub(crate) fn admits_root_overlay(key: &str, value: &Value) -> Option<bool> {
    Some(match key {
        "curve" => value.is_string(),
        "lineHops" => value.is_boolean() || value.is_string(),
        "markdownAlwaysOn" => value.is_boolean(),
        "json" => value.is_object(),
        _ => return None,
    })
}

pub(crate) fn admits_section_overlay(section: &str, key: &str, value: &Value) -> Option<bool> {
    match section {
        "json" => Some(match key {
            "maxValueWidth" | "useWidth" => value.is_number(),
            "collapseDepth" => value.is_u64() || value.is_i64(),
            "useMaxWidth" => value.is_boolean(),
            _ => false,
        }),
        "mindmap" => match key {
            "direction" => Some(value.is_string()),
            "nodeSpacing" | "rankSpacing" => Some(value.is_number() || value.is_string()),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) const ROOT_FALLBACKS: [(&str, &str); 3] = [
    ("curve", "flowchart.curve"),
    ("lineHops", "elk.lineHops"),
    ("lineHops", "layered.lineHops"),
];
