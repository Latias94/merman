use super::site_security::{SiteSecurityPolicy, authored_site_authority, normalized_site_theme};
use crate::json_value::clone_value_nonrecursive;
use crate::{
    CompatibilityPolicy, MermaidConfig, OperationControl, OperationControlResult, generated,
};

#[derive(Clone, Debug, Default)]
pub(crate) struct SiteConfigState {
    overrides: MermaidConfig,
    policy: SiteSecurityPolicy,
    #[cfg(feature = "lean-presentation")]
    defaults: Option<MermaidConfig>,
}

impl SiteConfigState {
    pub(crate) fn append(&mut self, mut layer: MermaidConfig) -> bool {
        if layer.is_empty_object() {
            return false;
        }
        let secure = self
            .policy
            .normalize_overrides(layer.as_value_mut(), self.overrides.get("secure"));
        self.overrides.deep_merge(layer.as_value());
        if let Some(secure) = secure {
            self.overrides.set_value("secure", secure);
        }
        true
    }

    #[cfg(feature = "lean-presentation")]
    pub(crate) fn prepend_defaults(&mut self, mut layer: MermaidConfig) -> bool {
        let Some(root) = layer.as_value_mut().as_object_mut() else {
            return false;
        };
        if let Some(value) = root.remove("secure") {
            crate::json_value::drop_value_nonrecursive(value);
        }
        if root.is_empty() {
            return false;
        }
        let _ = self.policy.normalize_overrides(layer.as_value_mut(), None);
        if let Some(previous) = &self.defaults {
            Self::merge_into(previous, &mut layer, &mut |_| {});
        }
        self.defaults = Some(layer);
        true
    }

    #[cfg(feature = "lean-presentation")]
    pub(crate) fn defaults(&self) -> Option<&MermaidConfig> {
        self.defaults.as_ref()
    }

    pub(crate) fn exact(layer: Option<MermaidConfig>) -> Self {
        let mut state = Self::default();
        if let Some(layer) = layer {
            state.append(layer);
        }
        state
    }

    #[cfg(all(feature = "lean-presentation", feature = "compat-json"))]
    pub(crate) fn upstream_compat(layer: MermaidConfig) -> Self {
        let mut state = Self {
            policy: SiteSecurityPolicy::UpstreamCompat,
            ..Self::default()
        };
        if let Some(secure) = generated::upstream_default_config().get("secure") {
            state
                .overrides
                .set_value("secure", clone_value_nonrecursive(secure));
        }
        state.append(layer);
        state
    }

    pub(crate) fn overrides(&self) -> &MermaidConfig {
        &self.overrides
    }

    pub(crate) fn into_overrides(self) -> MermaidConfig {
        self.overrides
    }

    pub(crate) fn authored_source(
        &self,
        source: MermaidConfig,
        control: &OperationControl,
    ) -> OperationControlResult<MermaidConfig> {
        let upstream = generated::upstream_default_config();
        let authority = authored_site_authority(&self.overrides, &upstream);
        super::authored_source_overrides(authority, source, control)
    }

    pub(crate) fn semantic_config(&self, policy: CompatibilityPolicy) -> MermaidConfig {
        let mut config = super::compatibility::semantic_site_defaults(policy);
        Self::merge_into(&self.overrides, &mut config, &mut |_| {});
        if let Some(theme) = normalized_site_theme(&config, policy) {
            config.set_value("theme", theme.into());
        }
        config
    }

    #[cfg(feature = "lean-presentation")]
    pub(super) fn presentation_overrides(&self) -> MermaidConfig {
        let mut overrides = self.overrides.clone();
        if super::legacy_font_family_for_mirroring(overrides.as_value()).is_some() {
            super::mirror_legacy_font_family_into_theme_variables(&mut overrides);
        }
        overrides
    }

    pub(super) fn merge_into(
        overrides: &MermaidConfig,
        target: &mut MermaidConfig,
        record: &mut impl FnMut(&[&str]),
    ) {
        target.merge_with_mutation_observer(overrides.as_value(), record);
        if let Some(secure) = overrides.get("secure") {
            target.set_value("secure", clone_value_nonrecursive(secure));
            record(&["secure"]);
        }
    }
}

/// Merges two host `site_config` layers using the exact same [`SiteConfigState`] policy
/// applied by `with_site_config` (Mermaid `assignWithDepth(2)` merge, per-layer legacy
/// `fontFamily` mirroring, unknown theme fallback, and hardened `secure` union).
#[doc(hidden)]
pub fn merge_site_config_layers(base: MermaidConfig, overlay: MermaidConfig) -> MermaidConfig {
    let mut state = SiteConfigState::default();
    state.append(base);
    state.append(overlay);
    state.into_overrides()
}
