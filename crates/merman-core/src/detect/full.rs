use super::{
    detect_precleaned_controlled, matches_builtin, strip_detection_comments_controlled,
    strip_detection_frontmatter_and_directives_controlled,
};
use crate::family::DetectorFact;
use crate::presentation::SourcePresentationConfig;
use crate::{CompatibilityPolicy, OperationControl, OperationControlResult, Result};
use serde_json::Value;
use std::sync::Arc;

/// Predicate used by [`DetectorRegistry`] to recognize one Mermaid diagram family.
pub type DetectorFn = fn(text: &str, config: &mut SourcePresentationConfig) -> bool;

/// Configuration access for a detector that reads fields and records explicit assignments.
pub struct DetectorConfig<'a> {
    config: &'a mut SourcePresentationConfig,
}

impl DetectorConfig<'_> {
    /// Reads a key path in the effective configuration visible to this detector.
    pub fn get(&self, path: &[&str]) -> Option<&Value> {
        self.config.get_path(path)
    }

    /// Assigns a dotted path and records the assignment even when its value is unchanged.
    pub fn set(&mut self, dotted_path: &str, value: Value) {
        self.config.set_value(dotted_path, value);
    }
}

/// Predicate using field reads and explicit assignments instead of whole-config mutation.
pub type ConfigDetectorFn = fn(text: &str, config: &mut DetectorConfig<'_>) -> bool;

/// One diagram detector entry.
#[derive(Debug, Clone)]
pub struct Detector {
    /// Mermaid diagram type id returned when the detector matches.
    pub id: &'static str,
    /// Detection predicate. It may read and update Mermaid config, matching upstream behavior.
    pub detector: DetectorFn,
}

#[derive(Debug, Clone)]
enum DetectorEntry {
    Builtin(DetectorFact),
    Scoped {
        id: &'static str,
        detector: ConfigDetectorFn,
    },
    Custom(Detector),
}

impl DetectorEntry {
    fn id(&self) -> &'static str {
        match self {
            Self::Builtin(fact) => fact.id,
            Self::Scoped { id, .. } => id,
            Self::Custom(detector) => detector.id,
        }
    }

    fn matches<State>(
        &self,
        builtin_text: &str,
        custom_text: &str,
        policy: CompatibilityPolicy,
        state: &mut State,
        config: impl for<'a> FnOnce(
            &'a mut State,
            &OperationControl,
        ) -> OperationControlResult<&'a mut SourcePresentationConfig>,
        control: &OperationControl,
    ) -> OperationControlResult<bool> {
        match self {
            Self::Builtin(fact) => {
                if !matches_builtin(*fact, builtin_text, policy) {
                    return Ok(false);
                }
                if let Some((path, value)) = fact.config_effect.assignment() {
                    // Keep the explicit layout when the diagram selects a different palette.
                    config(state, control)?
                        .set_value(path, serde_json::Value::String(value.to_string()));
                }
                Ok(true)
            }
            Self::Custom(detector) => Ok((detector.detector)(custom_text, config(state, control)?)),
            Self::Scoped { detector, .. } => Ok(detector(
                custom_text,
                &mut DetectorConfig {
                    config: config(state, control)?,
                },
            )),
        }
    }
}

/// Ordered registry that detects Mermaid diagram types.
///
/// Detector order is semantically significant because Mermaid registers overlapping diagram
/// syntaxes in a fixed order.
#[derive(Debug, Clone)]
pub struct DetectorRegistry {
    detectors: Arc<Vec<DetectorEntry>>,
    compatibility_policy: CompatibilityPolicy,
}

impl DetectorRegistry {
    /// Creates an empty detector registry.
    pub fn new() -> Self {
        Self {
            detectors: Arc::new(Vec::new()),
            compatibility_policy: CompatibilityPolicy::default(),
        }
    }

    pub(crate) fn set_compatibility_policy(&mut self, policy: CompatibilityPolicy) {
        self.compatibility_policy = policy;
    }

    pub(crate) fn compatibility_policy(&self) -> CompatibilityPolicy {
        self.compatibility_policy
    }

    /// Adds a detector entry to the end of the ordered registry.
    pub fn add(&mut self, detector: Detector) {
        Arc::make_mut(&mut self.detectors).push(DetectorEntry::Custom(detector));
    }

    /// Adds a detector function to the end of the ordered registry.
    pub fn add_fn(&mut self, id: &'static str, detector: DetectorFn) {
        self.add(Detector { id, detector });
    }

    /// Registers a detector that can read fields and assign values without borrowing full JSON.
    pub fn add_config_fn(&mut self, id: &'static str, detector: ConfigDetectorFn) {
        Arc::make_mut(&mut self.detectors).push(DetectorEntry::Scoped { id, detector });
    }

    pub(crate) fn has_custom_id(&self, id: &str) -> bool {
        self.detectors
            .iter()
            .any(|entry| !matches!(entry, DetectorEntry::Builtin(_)) && entry.id() == id)
    }

    /// Detects a Mermaid diagram type after stripping front-matter, directives, and comments.
    pub fn detect_type(
        &self,
        text: &str,
        config: &mut SourcePresentationConfig,
    ) -> Result<&'static str> {
        let control = OperationControl::new();
        self.detect_type_controlled(text, config, &control)
            .expect("a private parse control cannot be cancelled")
    }

    pub(crate) fn detect_type_controlled(
        &self,
        text: &str,
        config: &mut SourcePresentationConfig,
        control: &OperationControl,
    ) -> OperationControlResult<Result<&'static str>> {
        let source = strip_detection_frontmatter_and_directives_controlled(
            text,
            self.compatibility_policy,
            control,
        )?;
        let custom = self
            .detectors
            .iter()
            .any(|entry| !matches!(entry, DetectorEntry::Builtin(_)))
            .then(|| crate::utils::cleanup_mermaid_comments(source.as_ref()));
        self.detect_type_cleaned_controlled(
            source.as_ref(),
            custom.as_deref(),
            config,
            |config, _| Ok(config),
            control,
        )
    }

    /// Detects a diagram type assuming the input is already pre-cleaned:
    /// no front-matter, no directives, and no Mermaid `%%` comments.
    pub fn detect_type_precleaned(
        &self,
        text: &str,
        config: &mut SourcePresentationConfig,
    ) -> Result<&'static str> {
        let control = OperationControl::new();
        self.detect_type_precleaned_controlled(text, config, &control)
            .expect("a private parse control cannot be cancelled")
    }

    pub(crate) fn detect_type_precleaned_controlled(
        &self,
        text: &str,
        config: &mut SourcePresentationConfig,
        control: &OperationControl,
    ) -> OperationControlResult<Result<&'static str>> {
        self.detect_type_precleaned_with_config_controlled(
            text,
            config,
            |config, _| Ok(config),
            control,
        )
    }

    pub(crate) fn detect_type_precleaned_with_config_controlled<State>(
        &self,
        text: &str,
        state: &mut State,
        config: impl for<'a> FnMut(
            &'a mut State,
            &OperationControl,
        ) -> OperationControlResult<&'a mut SourcePresentationConfig>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<&'static str>> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        self.detect_type_cleaned_controlled(text, Some(text), state, config, control)
    }

    fn detect_type_cleaned_controlled<State>(
        &self,
        text: &str,
        custom_text: Option<&str>,
        state: &mut State,
        mut config: impl for<'a> FnMut(
            &'a mut State,
            &OperationControl,
        )
            -> OperationControlResult<&'a mut SourcePresentationConfig>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<&'static str>> {
        let builtin = strip_detection_comments_controlled(text, control)?;
        let diagnostic_text = custom_text.unwrap_or(builtin.as_ref());
        Ok(detect_precleaned_controlled(
            diagnostic_text,
            self.detectors.as_slice(),
            |detector, _, control| {
                detector.matches(
                    builtin.as_ref(),
                    custom_text.unwrap_or(text),
                    self.compatibility_policy,
                    state,
                    &mut config,
                    control,
                )
            },
            control,
        )?
        .map(DetectorEntry::id))
    }

    /// Builds the detector registry for the pinned Mermaid baseline.
    pub fn pinned_mermaid_baseline() -> Self {
        static PINNED: std::sync::OnceLock<DetectorRegistry> = std::sync::OnceLock::new();
        PINNED
            .get_or_init(|| Self {
                compatibility_policy: CompatibilityPolicy::default(),
                detectors: Arc::new(
                    crate::family::detector_facts()
                        .iter()
                        .copied()
                        .map(DetectorEntry::Builtin)
                        .collect(),
                ),
            })
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn detector_ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.detectors.iter().map(DetectorEntry::id)
    }
}

impl Default for DetectorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::super::detect_builtin_controlled;
    use super::*;
    use crate::{MermaidConfig, OperationCancelled};
    use serde_json::json;

    #[test]
    fn builtin_and_full_detection_share_catalog_order_and_configuration_effects() {
        let registry = DetectorRegistry::pinned_mermaid_baseline();
        assert_eq!(
            registry.detector_ids().collect::<Vec<_>>(),
            crate::family::detector_facts()
                .iter()
                .map(|fact| fact.id)
                .collect::<Vec<_>>()
        );
        for (source, expected) in [
            (
                "\u{feff}---\ntitle: Diagram\n---\n%%{init: {}}%%\n%% comment\nflowchart-elk TD\nA-->B",
                "flowchart-elk",
            ),
            ("--- unparsed", "---"),
            ("flowchart TD\nA-->B", "flowchart-v2"),
            ("sequenceDiagram\nAlice->>Bob: Hi", "sequence"),
            ("railroad-ebnf-beta", "railroadEbnf"),
            ("C4Container", "c4"),
        ] {
            let fact = detect_builtin_controlled(
                source,
                registry.compatibility_policy(),
                &OperationControl::new(),
            )
            .expect("active operation")
            .expect("built-in detection");
            let mut semantic_config = MermaidConfig::empty_object();
            fact.config_effect.apply(&mut semantic_config);
            let mut full_config = SourcePresentationConfig::empty_object();
            let full = registry
                .detect_type(source, &mut full_config)
                .expect("full detection");
            assert_eq!(fact.id, expected, "{source}");
            assert_eq!(full, expected, "{source}");
            assert_eq!(semantic_config.as_value(), full_config.as_value());
        }
    }

    #[test]
    fn builtin_elk_effect_preserves_same_value_assignment_provenance() {
        let registry = DetectorRegistry::pinned_mermaid_baseline();
        let before = SourcePresentationConfig::from_value(json!({"layout": "elk"}));
        let mut after = before.clone();
        assert_eq!(
            registry
                .detect_type_precleaned("flowchart-elk TD", &mut after)
                .expect("ELK detection"),
            "flowchart-elk"
        );
        assert_eq!(before.as_value(), after.as_value());
        assert!(after.explicit_config_owns_path("layout"));
    }

    #[test]
    fn controlled_detection_stops_before_iterating_detectors() {
        let control = OperationControl::new();
        control.cancel();

        let result = DetectorRegistry::pinned_mermaid_baseline().detect_type_controlled(
            "flowchart TD",
            &mut SourcePresentationConfig::empty_object(),
            &control,
        );

        assert!(matches!(result, Err(OperationCancelled { .. })));
    }

    #[test]
    fn detection_uses_the_greedy_frontmatter_match_without_parsing_yaml() {
        let mut registry = DetectorRegistry::pinned_mermaid_baseline();
        registry.set_compatibility_policy(CompatibilityPolicy::Mermaid12);
        let mut config = SourcePresentationConfig::empty_object();
        let source = "---\n\n---\n\nMORE\n---\nerror";
        assert_eq!(registry.detect_type(source, &mut config).unwrap(), "error");
    }

    #[test]
    fn detection_observes_cancellation_inside_frontmatter_whitespace() {
        let source = format!("---\n{}", " \n".repeat(16_000));
        let control = OperationControl::new();
        control.cancel_after_checkpoints(3);
        let result = DetectorRegistry::pinned_mermaid_baseline().detect_type_controlled(
            &source,
            &mut SourcePresentationConfig::empty_object(),
            &control,
        );
        assert!(result.is_err());
    }

    fn always_detects(_text: &str, _config: &mut SourcePresentationConfig) -> bool {
        true
    }

    #[test]
    fn detector_registry_clone_uses_copy_on_write_storage() {
        let original = DetectorRegistry::pinned_mermaid_baseline();
        let mut cloned = original.clone();
        assert!(Arc::ptr_eq(&original.detectors, &cloned.detectors));
        cloned.add_fn("copy-on-write-test", always_detects);
        assert!(!Arc::ptr_eq(&original.detectors, &cloned.detectors));
        assert!(!original.detector_ids().any(|id| id == "copy-on-write-test"));
        assert!(cloned.detector_ids().any(|id| id == "copy-on-write-test"));
    }
}
