use std::fmt;
use std::str::FromStr;

use crate::config::MermaidConfig;
use crate::resources::ResourceProfile;

/// Default maximum edge count under the pinned Mermaid 12.4.1 contract.
pub const DEFAULT_MAX_EDGES_MERMAID_12: usize = 500;
/// Default maximum edge count under the Mermaid 13.0.0 contract (unconstrained profiles).
pub const DEFAULT_MAX_EDGES_MERMAID_13: usize = 5_000;
/// Default maximum edge count ceiling for [`ResourceProfile::Constrained`].
pub const DEFAULT_MAX_EDGES_CONSTRAINED: usize = 500;

/// Input semantic compatibility policy selected before preprocessing, detection,
/// parsing, and presentation config freeze (ADR-0107 Layer 0).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CompatibilityPolicy {
    /// Preserves the pinned Mermaid 12.4.1 syntax, detection, config, and limit contract.
    Mermaid12,
    /// Applies Merman v0.13's Mermaid 13.0.0-aligned syntax, detection, config, and limit contract.
    #[default]
    Mermaid13,
}

impl CompatibilityPolicy {
    /// Stable identifier used in bindings, CLI flags, and cache keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mermaid12 => "mermaid-12",
            Self::Mermaid13 => "mermaid-13",
        }
    }

    /// Parses a compatibility policy identifier (`mermaid-12` / `mermaid-13` and `v12` / `v13`).
    pub fn parse(value: &str) -> Result<Self, CompatibilityPolicyParseError> {
        value.parse()
    }

    pub const fn is_mermaid_12(self) -> bool {
        matches!(self, Self::Mermaid12)
    }

    pub const fn is_mermaid_13(self) -> bool {
        matches!(self, Self::Mermaid13)
    }
}

impl fmt::Display for CompatibilityPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for CompatibilityPolicy {
    type Err = CompatibilityPolicyParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mermaid-12" | "mermaid12" | "v12" | "12" => Ok(Self::Mermaid12),
            "mermaid-13" | "mermaid13" | "v13" | "13" => Ok(Self::Mermaid13),
            _ => Err(CompatibilityPolicyParseError {
                input: value.to_owned(),
            }),
        }
    }
}

/// Error returned when parsing an unknown [`CompatibilityPolicy`] identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityPolicyParseError {
    input: String,
}

impl CompatibilityPolicyParseError {
    pub fn input(&self) -> &str {
        &self.input
    }
}

impl fmt::Display for CompatibilityPolicyParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "unsupported compatibility policy `{}` (expected `mermaid-12` or `mermaid-13`)",
            self.input
        )
    }
}

impl std::error::Error for CompatibilityPolicyParseError {}

/// Returns the default `maxEdges` limit for a compatibility policy and resource profile.
pub const fn default_max_edges_for(policy: CompatibilityPolicy, profile: ResourceProfile) -> usize {
    match (policy, profile) {
        (CompatibilityPolicy::Mermaid12, _) => DEFAULT_MAX_EDGES_MERMAID_12,
        (_, ResourceProfile::Constrained) => DEFAULT_MAX_EDGES_CONSTRAINED,
        (CompatibilityPolicy::Mermaid13, _) => DEFAULT_MAX_EDGES_MERMAID_13,
    }
}

/// Resolves the effective `maxEdges` limit consistently across Flowchart and Agentflow parsers.
///
/// Accepts non-negative JSON integers (and finite whole/fractional numbers for legacy Agentflow
/// parity, truncated toward zero) and falls back to `default_limit` when absent or invalid.
pub fn resolve_max_edges(config: &MermaidConfig, default_limit: usize) -> usize {
    let Some(value) = config.get("maxEdges") else {
        return default_limit;
    };
    if let Some(integer) = value.as_u64() {
        return usize::try_from(integer).unwrap_or(usize::MAX);
    }
    if let Some(float) = value.as_f64() {
        if float.is_nan() || !float.is_finite() {
            return default_limit;
        }
        if float <= 0.0 {
            return 0;
        }
        if float >= usize::MAX as f64 {
            return usize::MAX;
        }
        return float as usize;
    }
    default_limit
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compatibility_policy_round_trips() {
        assert_eq!(
            CompatibilityPolicy::default(),
            CompatibilityPolicy::Mermaid13
        );
        for (raw, expected) in [
            ("mermaid-12", CompatibilityPolicy::Mermaid12),
            ("mermaid12", CompatibilityPolicy::Mermaid12),
            ("v12", CompatibilityPolicy::Mermaid12),
            ("mermaid-13", CompatibilityPolicy::Mermaid13),
            ("MERMAID13", CompatibilityPolicy::Mermaid13),
            ("v13", CompatibilityPolicy::Mermaid13),
        ] {
            assert_eq!(CompatibilityPolicy::parse(raw).unwrap(), expected);
        }
        assert!(CompatibilityPolicy::parse("mermaid-11").is_err());
    }

    #[test]
    fn default_max_edges_respects_policy_and_profile() {
        assert_eq!(
            default_max_edges_for(CompatibilityPolicy::Mermaid12, ResourceProfile::Interactive),
            500
        );
        assert_eq!(
            default_max_edges_for(CompatibilityPolicy::Mermaid13, ResourceProfile::Constrained),
            500
        );
        assert_eq!(
            default_max_edges_for(CompatibilityPolicy::Mermaid13, ResourceProfile::Interactive),
            5_000
        );
        assert_eq!(
            default_max_edges_for(
                CompatibilityPolicy::Mermaid13,
                ResourceProfile::TrustedNative
            ),
            5_000
        );
    }

    #[test]
    fn resolve_max_edges_handles_int_float_and_missing() {
        assert_eq!(resolve_max_edges(&MermaidConfig::empty_object(), 500), 500);
        assert_eq!(
            resolve_max_edges(&MermaidConfig::from_value(json!({"maxEdges": 0})), 500),
            0
        );
        assert_eq!(
            resolve_max_edges(&MermaidConfig::from_value(json!({"maxEdges": 1234})), 500),
            1234
        );
        assert_eq!(
            resolve_max_edges(&MermaidConfig::from_value(json!({"maxEdges": 12.9})), 500),
            12
        );
        assert_eq!(
            resolve_max_edges(&MermaidConfig::from_value(json!({"maxEdges": -5})), 500),
            0
        );
        assert_eq!(
            resolve_max_edges(&MermaidConfig::from_value(json!({"maxEdges": "bad"})), 500),
            500
        );
    }
}
