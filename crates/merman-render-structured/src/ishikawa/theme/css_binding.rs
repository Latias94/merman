use merman_model::presentation::PresentationConfig;
use merman_render_core::config::{ConfigLookup, ResolvedRootConfig, config_string};
use merman_theme_contract::v2::FamilyTheme;

#[derive(Debug)]
pub(crate) struct IshikawaCssBinding {
    pub(crate) line_color: String,
    pub(crate) main_bkg: String,
    pub(crate) node_stroke: String,
    pub(crate) marker_fill: String,
    pub(crate) text_color: String,
    pub(crate) look: String,
    #[cfg(feature = "rough-svg")]
    pub(crate) hand_drawn_seed: Option<f64>,
    pub(crate) native: Option<IshikawaNativePaint>,
}

#[derive(Debug)]
pub(crate) struct IshikawaNativePaint {
    pub(crate) head_fill: String,
    pub(crate) head_ink: String,
}

impl IshikawaCssBinding {
    #[cfg(test)]
    pub(super) fn resolve(config: &impl ConfigLookup) -> Self {
        let root = ResolvedRootConfig::from_config(config);
        Self::resolve_with_root(config, &root)
    }

    pub(super) fn resolve_with_root(
        config: &(impl ConfigLookup + ?Sized),
        root: &ResolvedRootConfig,
    ) -> Self {
        let color = |key, fallback: &str| {
            config_string(config, &["themeVariables", key]).unwrap_or_else(|| fallback.to_owned())
        };
        Self {
            look: root.look().as_str().to_owned(),
            #[cfg(feature = "rough-svg")]
            hand_drawn_seed: root
                .hand_drawn_seed_with(merman_render_core::config::HandDrawnSeedPolicy::JsonNumber),
            line_color: color("lineColor", "#333"),
            main_bkg: color("mainBkg", "#fff"),
            node_stroke: color("lineColor", "#333"),
            marker_fill: color("lineColor", "#333"),
            text_color: color("textColor", "#333"),
            native: None,
        }
    }

    pub(super) fn apply_native(
        &mut self,
        theme: &FamilyTheme,
        config: &PresentationConfig,
        root: &ResolvedRootConfig,
    ) {
        let roles = &theme.roles;
        let has_authored_line = root.explicit().theme_line_color()
            && config.get_str("themeVariables.lineColor").is_some();
        let has_authored_surface = config.explicit_config_owns_path("themeVariables.mainBkg")
            && config.get_str("themeVariables.mainBkg").is_some();
        let has_authored_text = root.explicit().theme_text_color()
            && config.get_str("themeVariables.textColor").is_some();
        if !has_authored_line {
            self.line_color = roles.stroke_connector.to_string();
            self.marker_fill.clone_from(&self.line_color);
            self.node_stroke = roles.stroke_border.to_string();
        }
        if !has_authored_surface {
            self.main_bkg = roles.surface_node.to_string();
        }
        if !has_authored_text {
            self.text_color = roles.text_primary.to_string();
        }
        self.native = Some(IshikawaNativePaint {
            head_fill: if has_authored_surface {
                self.main_bkg.clone()
            } else {
                roles.surface_emphasis.to_string()
            },
            head_ink: if has_authored_text || has_authored_surface {
                self.text_color.clone()
            } else {
                roles.text_on_emphasis.to_string()
            },
        });
    }

    pub(crate) fn head_fill(&self) -> &str {
        self.native
            .as_ref()
            .map_or(&self.main_bkg, |paint| &paint.head_fill)
    }

    pub(crate) fn sub_branch_stroke(&self) -> &str {
        if self.native.is_some() {
            &self.node_stroke
        } else {
            &self.line_color
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn raw_css_spelling_is_not_restricted_to_native_colors() {
        let binding = IshikawaCssBinding::resolve(&json!({"themeVariables": {
            "lineColor": "var(--line)", "mainBkg": "currentColor", "textColor": "red"
        }}));
        assert_eq!(binding.line_color, "var(--line)");
        assert_eq!(binding.main_bkg, "currentColor");
        assert_eq!(binding.text_color, "red");
        let defaults = IshikawaCssBinding::resolve(&json!({}));
        assert_eq!(defaults.line_color, "#333");
        assert_eq!(defaults.main_bkg, "#fff");
        assert_eq!(defaults.text_color, "#333");
    }
}
