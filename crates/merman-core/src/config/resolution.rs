//! Unified per-operation configuration resolution shared by [`crate::SemanticParser`]
//! and [`crate::MermaidEngine`].
//!
//! Both parse entrypoints execute the same core pipeline:
//! 1. Filter source overrides against the site's `SiteSecurityPolicy` and presentation policy.
//! 2. Record frozen editor appearance evidence when `editor-facts` is enabled.
//! 3. Merge admitted overrides and resolve diagram appearance / built-in config effects in
//!    either [`ConfigResolutionMode::SemanticOnly`] or [`ConfigResolutionMode::Presentation`].
//! 4. Filter authored source metadata under the site's `SiteConfigState`.
//! 5. Sanitize the frontmatter title with cooperative cancellation checkpoints.

use super::SiteConfigState;
#[cfg(feature = "lean-presentation")]
use super::presentation::SourcePresentationConfig;
#[cfg(feature = "editor-facts")]
use crate::preprocess::SourceConfigEvidence;
use crate::{MermaidConfig, OperationControl, OperationControlResult, Result};

/// Selects whether per-operation configuration resolution computes semantic-only
/// configuration or full presentation configuration with theme materialization.
pub(crate) enum ConfigResolutionMode<'a> {
    SemanticOnly {
        site_config: &'a MermaidConfig,
    },
    #[cfg(feature = "lean-presentation")]
    Presentation {
        engine: &'a crate::MermaidEngine,
        builder: crate::presentation::engine::parse_pipeline::OperationConfigBuilder,
    },
}

/// Effective configuration produced by [`ConfigResolutionPipeline::resolve_operation_config`].
pub(crate) enum ResolvedEffectiveConfig {
    Semantic(MermaidConfig),
    #[cfg(feature = "lean-presentation")]
    Presentation(SourcePresentationConfig),
}

impl ResolvedEffectiveConfig {
    fn as_config(&self) -> &MermaidConfig {
        match self {
            Self::Semantic(config) => config,
            #[cfg(feature = "lean-presentation")]
            Self::Presentation(config) => config.as_config(),
        }
    }

    pub(crate) fn into_semantic(self) -> MermaidConfig {
        match self {
            Self::Semantic(config) => config,
            #[cfg(feature = "lean-presentation")]
            Self::Presentation(_) => {
                unreachable!("semantic resolution mode produces semantic config")
            }
        }
    }

    #[cfg(feature = "lean-presentation")]
    pub(crate) fn into_presentation(self) -> SourcePresentationConfig {
        match self {
            Self::Presentation(config) => config,
            Self::Semantic(_) => {
                unreachable!("presentation resolution mode produces presentation config")
            }
        }
    }
}

/// Complete resolved configuration and sanitized frontmatter title for one parse operation.
pub(crate) struct ResolvedOperationConfig {
    pub(crate) authored_config: MermaidConfig,
    pub(crate) effective_config: ResolvedEffectiveConfig,
    pub(crate) title: Option<String>,
}

/// Shared configuration resolution pipeline parameterized by [`ConfigResolutionMode`].
pub(crate) struct ConfigResolutionPipeline<'a> {
    site: &'a SiteConfigState,
    diagram_type: &'a str,
    raw_source_config: MermaidConfig,
    raw_title: Option<&'a str>,
}

impl<'a> ConfigResolutionPipeline<'a> {
    pub(crate) fn new(
        site: &'a SiteConfigState,
        diagram_type: &'a str,
        raw_source_config: MermaidConfig,
        raw_title: Option<&'a str>,
    ) -> Self {
        Self {
            site,
            diagram_type,
            raw_source_config,
            raw_title,
        }
    }

    pub(crate) fn resolve_operation_config(
        self,
        mode: ConfigResolutionMode<'_>,
        #[cfg(feature = "editor-facts")] source_evidence: Option<&mut SourceConfigEvidence>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<ResolvedOperationConfig>> {
        control.checkpoint()?;

        let effective_config = match mode {
            ConfigResolutionMode::SemanticOnly { site_config } => {
                let upstream_defaults = crate::generated::upstream_default_config();
                let admitted_source = crate::config::source_filtered_overrides(
                    site_config,
                    &self.raw_source_config,
                    control,
                )?;
                #[cfg(feature = "editor-facts")]
                if let Some(evidence) = source_evidence {
                    evidence.freeze_appearance(self.diagram_type, &admitted_source);
                }
                let mut semantic_config = site_config.clone();
                if !admitted_source.is_empty_object() {
                    semantic_config.deep_merge_controlled(admitted_source.as_value(), control)?;
                }
                crate::config::resolve_semantic_appearance(
                    self.diagram_type,
                    &admitted_source,
                    self.site.overrides(),
                    &upstream_defaults,
                    &mut semantic_config,
                    control,
                )?;
                crate::detect::builtin_config_effect(self.diagram_type).apply(&mut semantic_config);
                ResolvedEffectiveConfig::Semantic(semantic_config)
            }
            #[cfg(feature = "lean-presentation")]
            ConfigResolutionMode::Presentation { engine, builder } => {
                #[cfg(feature = "editor-facts")]
                if let Some(evidence) = source_evidence {
                    evidence.freeze_appearance(self.diagram_type, builder.filtered_source());
                }
                let effective = match builder.finalize(engine, self.diagram_type, control)? {
                    Ok(config) => config,
                    Err(error) => return Ok(Err(error)),
                };
                ResolvedEffectiveConfig::Presentation(effective)
            }
        };

        // Public parse metadata follows upstream source authority while effective config
        // retains Merman's hardened secure keys and presentation-value admission.
        let authored_config = self.site.authored_source(self.raw_source_config, control)?;
        control.checkpoint()?;
        let title = crate::common_db::sanitize_frontmatter_title_controlled(
            self.raw_title,
            effective_config.as_config(),
            control,
        )?;
        control.checkpoint()?;

        Ok(Ok(ResolvedOperationConfig {
            authored_config,
            effective_config,
            title,
        }))
    }
}
