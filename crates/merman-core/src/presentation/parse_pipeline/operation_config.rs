use crate::config::presentation::{DetectionBaseline, SourcePresentationConfig};
use crate::config::{AppearanceDecision, MaterializationPlan, compatibility};
use crate::{
    CompatibilityPolicy, MermaidConfig, MermaidEngine, OperationControl, OperationControlResult,
    Result, family, theme,
};
use std::sync::Arc;

/// Owns the configuration through detection and classic Mermaid appearance selection.
pub(crate) struct OperationConfigBuilder {
    effective: SourcePresentationConfig,
    source: MermaidConfig,
    before_detection: Option<Arc<DetectionBaseline>>,
}

impl OperationConfigBuilder {
    pub(super) fn new(
        engine: &MermaidEngine,
        overrides: &MermaidConfig,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Self>> {
        let effective = match engine.default_effective_config() {
            Ok(config) => config,
            Err(error) => return Ok(Err(error)),
        };
        let source =
            crate::config::source_filtered_overrides(effective.as_config(), overrides, control)?;
        Ok(Ok(Self {
            effective,
            source,
            before_detection: None,
        }))
    }

    pub(super) fn effective_for_detection(
        &mut self,
        control: &OperationControl,
    ) -> OperationControlResult<&mut SourcePresentationConfig> {
        if self.before_detection.is_none() {
            self.effective
                .deep_merge_controlled(self.source.as_value(), control)?;
            self.before_detection = Some(self.effective.begin_detection());
        }
        Ok(&mut self.effective)
    }

    #[cfg(feature = "editor-facts")]
    pub(crate) const fn filtered_source(&self) -> &MermaidConfig {
        &self.source
    }

    pub(crate) fn finalize(
        self,
        engine: &MermaidEngine,
        diagram_type: &str,
        policy: CompatibilityPolicy,
        control: &OperationControl,
    ) -> OperationControlResult<Result<SourcePresentationConfig>> {
        let Self {
            mut effective,
            source,
            before_detection,
        } = self;
        let mut source_merged = before_detection.is_some();
        control.checkpoint()?;
        let defaults = crate::generated::upstream_default_config();
        let target_defaults = engine.site.defaults();
        let decision = AppearanceDecision::resolve(
            diagram_type,
            &source,
            engine.site.overrides(),
            target_defaults,
            &defaults,
            policy,
        );
        if !source_merged && decision.selected_theme().is_none() {
            effective.deep_merge_controlled(source.as_value(), control)?;
            source_merged = true;
        }
        match decision.materialization_plan(
            effective.get_str("theme"),
            engine.initialization.site_config.get_str("theme"),
        ) {
            MaterializationPlan::InheritInitialized => {
                if !source_merged {
                    effective.deep_merge_controlled(source.as_value(), control)?;
                }
                effective.finish_detection();
                decision.apply_to_presentation_controlled(&mut effective, control)?;
            }
            MaterializationPlan::Materialize { selected } => {
                // Detection must observe initialized config. Keep that result only when its
                // assignments actually need replay onto a newly materialized theme.
                let source_is_empty = source.is_empty_object();
                // Cache only site-owned appearance. A disjoint source merge can follow the
                // materialization with its explicit assignments and provenance still intact.
                let projected = if let Some(section) =
                    family::config_namespace_for_diagram_type(diagram_type)
                    && (source_is_empty
                        || decision.can_merge_after_site_appearance(
                            &source,
                            engine.initialization.site_config.as_config(),
                        )) {
                    let cached =
                        engine
                            .initialization
                            .materialize_appearance(section, selected, || {
                                Self::materialize_operation_theme(
                                    engine,
                                    &decision,
                                    &MermaidConfig::empty_object(),
                                    selected,
                                    control,
                                )
                            })?;
                    match cached {
                        Ok(mut config) => {
                            if !source_is_empty {
                                config.deep_merge_controlled(source.as_value(), control)?;
                            }
                            Ok(config)
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Self::materialize_operation_theme(
                        engine, &decision, &source, selected, control,
                    )?
                };
                let mut projected = match projected {
                    Ok(config) => config,
                    Err(error) => return Ok(Err(error.into())),
                };
                if let Some(before) = &before_detection {
                    projected.replay_detection(before, &effective, control)?;
                }
                // Detector writes cannot replace authored appearance. Scoped-key presence is
                // checked again because replay can create or remove a scoped setting.
                decision.apply_to_presentation_controlled(&mut projected, control)?;
                effective = projected;
            }
        }
        // Flowchart falls back from root to scoped HTML labels. A target-supplied root value
        // must yield to an explicit scoped value while preserving an explicit root setting.
        if target_defaults
            .and_then(|config| config.get_bool("htmlLabels"))
            .is_some()
            && family::config_namespace_for_diagram_type(diagram_type) == Some("flowchart")
            && !effective.explicit_config_owns_path("htmlLabels")
            && effective.explicit_config_owns_path("flowchart.htmlLabels")
            && let Some(scoped) = effective.get_bool("flowchart.htmlLabels")
        {
            effective.set_computed_value("htmlLabels", scoped.into());
        }
        // Apply any built-in detector-level config effect (e.g. `flowchart-elk` -> `layout: "elk"`).
        if let Some((path, value)) = crate::detect::builtin_config_effect(diagram_type).assignment()
        {
            effective.set_value(path, serde_json::Value::String(value.to_owned()));
        }
        if policy.is_mermaid_13() {
            for (root, scoped) in compatibility::ROOT_FALLBACKS {
                if let Some(value) = effective.get(root)
                    && compatibility::admits_root_overlay(root, value) == Some(true)
                    && !effective.explicit_config_owns_path(scoped)
                    && target_defaults
                        .and_then(|config| config.get_dotted_path(scoped))
                        .is_none()
                {
                    effective.set_computed_value(scoped, value.clone());
                }
            }
        }
        Ok(Ok(effective.with_compatibility_policy(policy)))
    }

    pub(super) fn materialize_operation_theme(
        engine: &MermaidEngine,
        decision: &AppearanceDecision<'_>,
        source_config: &MermaidConfig,
        selected: crate::MermaidThemeId,
        control: &OperationControl,
    ) -> OperationControlResult<
        std::result::Result<SourcePresentationConfig, theme::ThemeResolutionError>,
    > {
        #[cfg(feature = "benchmark-stages")]
        let _stage = merman_model::benchmark_stages::enter(
            merman_model::benchmark_stages::Stage::ThemePrepare,
        );
        let mut raw_config = engine
            .initialization
            .site_config
            .clone()
            .with_shared_sections();
        // Every actual theme recalculation consumes raw initialization and allowed source inputs.
        // The inherited path instead keeps ordinary updates to initialized derivations.
        let initial_variables = if engine.site.defaults().is_some() {
            raw_config.get("themeVariables")
        } else {
            engine.site.overrides().get("themeVariables")
        }
        .filter(|value| theme::is_js_truthy(value))
        .map(|value| crate::json_value::clone_value_nonrecursive_with_control(value, control))
        .transpose()?
        .unwrap_or_else(|| serde_json::json!({}));
        raw_config.set_computed_value("themeVariables", initial_variables);
        raw_config.deep_merge_controlled(source_config.as_value(), control)?;
        decision.apply_to_presentation_controlled(&mut raw_config, control)?;
        theme::materialize_selected_theme_controlled(raw_config, selected, control)
    }
}
