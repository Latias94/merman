use super::{
    CssOverridePolicy, CssOverridePostprocessor, GitGraphBranchLabelBaselinePostprocessor,
    NativeMathFallbackPolicy, RootBackgroundPostprocessor, ScopedCssPostprocessor, SvgPipeline,
    SvgPipelinePreset,
};

/// Canonical consumer-facing SVG output policy shared by presentation, bindings, and CLI exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgOutputPolicy {
    pub preset: SvgPipelinePreset,
    pub css_override_policy: CssOverridePolicy,
    /// Explicit host canvas color. `None` preserves Mermaid's unpainted root.
    pub root_background_color: Option<String>,
    pub drop_native_duplicate_fallbacks: bool,
    pub scoped_css: Option<String>,
    pub native_math_fallback: NativeMathFallbackPolicy,
}

impl Default for SvgOutputPolicy {
    fn default() -> Self {
        Self {
            preset: SvgPipelinePreset::Parity,
            css_override_policy: CssOverridePolicy::Preserve,
            root_background_color: None,
            drop_native_duplicate_fallbacks: false,
            scoped_css: None,
            native_math_fallback: NativeMathFallbackPolicy::Strict,
        }
    }
}

impl SvgOutputPolicy {
    /// Selects a policy for unavailable native math.
    pub fn with_native_math_fallback(mut self, policy: NativeMathFallbackPolicy) -> Self {
        self.native_math_fallback = policy;
        self
    }

    pub fn pipeline(&self) -> SvgPipeline {
        let mut pipeline = SvgPipeline::from_preset(self.preset)
            .with_native_math_fallback(self.native_math_fallback);

        if matches!(
            self.css_override_policy,
            CssOverridePolicy::StripExistingImportant
        ) {
            pipeline.push_css_postprocessor(CssOverridePostprocessor::strip_existing_important());
        }

        pipeline =
            pipeline.with_drop_native_duplicate_fallbacks(self.drop_native_duplicate_fallbacks);

        if matches!(self.preset, SvgPipelinePreset::ResvgSafe) {
            pipeline.push_family_postprocessor_preserving_prepared_math(
                crate::DiagramFamilyId::GIT_GRAPH,
                GitGraphBranchLabelBaselinePostprocessor,
            );
        }

        if let Some(color) = self
            .root_background_color
            .as_deref()
            .filter(|color| !color.trim().is_empty())
        {
            pipeline.push_postprocessor_preserving_prepared_math(RootBackgroundPostprocessor::new(
                color.trim(),
            ));
        }

        if let Some(css) = self
            .scoped_css
            .as_deref()
            .filter(|css| !css.trim().is_empty())
        {
            pipeline.push_css_postprocessor(
                ScopedCssPostprocessor::new(css.to_string())
                    .with_override_policy(self.css_override_policy),
            );
        }

        pipeline
    }
}

#[cfg(test)]
#[test]
fn output_policy_drives_native_math_fallback() {
    let default = SvgOutputPolicy::default();
    assert_eq!(
        default.pipeline().native_math_fallback_policy(),
        NativeMathFallbackPolicy::Strict
    );
    let policy = SvgOutputPolicy {
        native_math_fallback: NativeMathFallbackPolicy::Drop,
        ..default
    };
    assert_eq!(
        policy.pipeline().native_math_fallback_policy(),
        NativeMathFallbackPolicy::Drop
    );
    let policy = policy.with_native_math_fallback(NativeMathFallbackPolicy::FallbackToSourceText);
    assert_eq!(
        policy.pipeline().native_math_fallback_policy(),
        NativeMathFallbackPolicy::FallbackToSourceText
    );
}

#[cfg(all(test, feature = "math"))]
mod tests {
    use super::*;

    #[test]
    fn canonical_resvg_passes_preserve_renderer_owned_math_evidence() {
        let pipeline = SvgOutputPolicy {
            preset: SvgPipelinePreset::ResvgSafe,
            root_background_color: Some("#111827".to_owned()),
            ..SvgOutputPolicy::default()
        }
        .pipeline();

        for family in crate::DiagramFamilyId::all()
            .iter()
            .copied()
            .map(Some)
            .chain([None])
        {
            assert!(
                pipeline
                    .postprocessors
                    .iter()
                    .all(|entry| { !entry.applies_to(family) || entry.preserves_prepared_math })
            );
        }
    }
}
