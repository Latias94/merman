use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    config::{self as mermaid_config, ConfigLookup},
    text::TextStyle,
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SequenceTypographyConfigRole {
    Actor,
    Message,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SequenceTypographyMeasurementWinner {
    path: &'static str,
}

impl SequenceTypographyMeasurementWinner {
    #[cfg(test)]
    pub(crate) const fn path(self) -> &'static str {
        self.path
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SequenceRoleTypographyConfig {
    measurement_style: TextStyle,
    #[cfg(test)]
    font_stack_measurement_winner: Option<SequenceTypographyMeasurementWinner>,
    #[cfg(test)]
    font_size_measurement_winner: Option<SequenceTypographyMeasurementWinner>,
    #[cfg(test)]
    font_weight_measurement_winner: Option<SequenceTypographyMeasurementWinner>,
    explicit_style: bool,
}

impl SequenceRoleTypographyConfig {
    #[cfg(test)]
    pub(crate) const fn measurement_style(&self) -> &TextStyle {
        &self.measurement_style
    }

    pub(crate) fn into_style(self) -> (TextStyle, bool) {
        (self.measurement_style, self.explicit_style)
    }

    #[cfg(test)]
    const fn measurement_winner(
        &self,
        property: SequenceFontProperty,
    ) -> Option<SequenceTypographyMeasurementWinner> {
        match property {
            SequenceFontProperty::Stack => self.font_stack_measurement_winner,
            SequenceFontProperty::Size => self.font_size_measurement_winner,
            SequenceFontProperty::Weight => self.font_weight_measurement_winner,
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
enum SequenceFontProperty {
    Stack,
    Size,
    Weight,
}

pub struct SequenceConfigView<'a> {
    effective_config: &'a dyn ConfigLookup,
    root: mermaid_config::ResolvedRootConfig,
    sequence_config: &'a Value,
    config_provenance: Option<&'a PresentationConfig>,
}

impl<'a> SequenceConfigView<'a> {
    pub fn new(effective_config: &'a dyn ConfigLookup) -> Self {
        Self {
            effective_config,
            root: mermaid_config::ResolvedRootConfig::from_config(effective_config),
            sequence_config: effective_config.get("sequence").unwrap_or(&Value::Null),
            config_provenance: None,
        }
    }

    pub(crate) fn from_mermaid_config(effective_config: &'a PresentationConfig) -> Self {
        Self {
            effective_config,
            root: mermaid_config::ResolvedRootConfig::from_presentation(effective_config),
            sequence_config: effective_config.get("sequence").unwrap_or(&Value::Null),
            config_provenance: Some(effective_config),
        }
    }

    fn explicitly_configured(&self, path: &str) -> bool {
        self.config_provenance
            .is_some_and(|config| config.explicit_config_owns_path(path))
    }

    pub fn sequence_bool(&self, key: &str, default: bool) -> bool {
        self.sequence_config_bool(key).unwrap_or(default)
    }

    pub fn sequence_config_bool(&self, key: &str) -> Option<bool> {
        self.sequence_config.get(key).and_then(Value::as_bool)
    }

    fn sequence_json_number_or(&self, key: &str, default: f64) -> f64 {
        self.sequence_json_number(key).unwrap_or(default)
    }

    pub fn sequence_json_number(&self, key: &str) -> Option<f64> {
        self.sequence_config.get(key).and_then(Value::as_f64)
    }

    pub fn sequence_json_number_min(&self, key: &str, default: f64, min: f64) -> f64 {
        self.sequence_json_number_or(key, default).max(min)
    }

    pub fn root_bool(&self, key: &str) -> Option<bool> {
        self.effective_config.get(key).and_then(Value::as_bool)
    }

    pub fn sequence_string(&self, key: &str) -> Option<String> {
        mermaid_config::config_string(self.sequence_config, &[key])
    }

    #[cfg(any(
        feature = "diagram-sequence",
        feature = "diagram-zenuml",
        feature = "svg"
    ))]
    fn parse_font_weight(value: &Value) -> Option<String> {
        use cssparser::ToCss;

        let raw = match value {
            Value::String(value) => value.clone(),
            Value::Number(value) => value.to_string(),
            _ => return None,
        };
        let mut parser = cssparser::Parser::new(&raw);
        let token = parser.next().ok()?;
        let css = match token {
            cssparser::Token::Number { value, .. } if (1.0..=1000.0).contains(value) => {
                token.to_css_string()
            }
            cssparser::Token::Ident(value)
                if [
                    "normal",
                    "bold",
                    "bolder",
                    "lighter",
                    "inherit",
                    "initial",
                    "unset",
                    "revert",
                    "revert-layer",
                ]
                .iter()
                .any(|keyword| value.eq_ignore_ascii_case(keyword)) =>
            {
                value.to_ascii_lowercase()
            }
            _ => return None,
        };
        parser.is_exhausted().then_some(css)
    }

    #[cfg(not(any(
        feature = "diagram-sequence",
        feature = "diagram-zenuml",
        feature = "svg"
    )))]
    fn parse_font_weight(value: &Value) -> Option<String> {
        let raw = match value {
            Value::String(value) => value.trim().to_ascii_lowercase(),
            Value::Number(value) => value.to_string(),
            _ => return None,
        };
        if matches!(
            raw.as_str(),
            "normal"
                | "bold"
                | "bolder"
                | "lighter"
                | "inherit"
                | "initial"
                | "unset"
                | "revert"
                | "revert-layer"
        ) {
            return Some(raw);
        }
        let number = raw.parse::<f32>().ok()?;
        (1.0..=1000.0).contains(&number).then(|| number.to_string())
    }

    fn sequence_compat_f64(&self, key: &str, default: f64) -> f64 {
        mermaid_config::config_f64(self.sequence_config, &[key]).unwrap_or(default)
    }

    fn sequence_compat_f64_min(&self, key: &str, default: f64, min: f64) -> f64 {
        self.sequence_compat_f64(key, default).max(min)
    }

    pub(crate) fn resolve_role_typography(
        &self,
        role: SequenceTypographyConfigRole,
    ) -> SequenceRoleTypographyConfig {
        let (family_key, family_path, size_key, size_path, weight_key, weight_path) = match role {
            SequenceTypographyConfigRole::Actor => (
                "actorFontFamily",
                "sequence.actorFontFamily",
                "actorFontSize",
                "sequence.actorFontSize",
                "actorFontWeight",
                "sequence.actorFontWeight",
            ),
            SequenceTypographyConfigRole::Message => (
                "messageFontFamily",
                "sequence.messageFontFamily",
                "messageFontSize",
                "sequence.messageFontSize",
                "messageFontWeight",
                "sequence.messageFontWeight",
            ),
            SequenceTypographyConfigRole::Note => (
                "noteFontFamily",
                "sequence.noteFontFamily",
                "noteFontSize",
                "sequence.noteFontSize",
                "noteFontWeight",
                "sequence.noteFontWeight",
            ),
        };

        let root_font_family_value = self
            .effective_config
            .get("fontFamily")
            .filter(|value| mermaid_config::json_value_is_truthy(value));
        let root_font_family = root_font_family_value
            .and_then(Value::as_str)
            .map(str::to_owned);
        let role_font_family = self.sequence_string(family_key);
        let theme_variable_font_family =
            mermaid_config::config_string(self.effective_config, &["themeVariables", "fontFamily"]);
        let theme_variable_font_family_owns =
            self.root.explicit().theme_font_family() && theme_variable_font_family.is_some();
        let root_font_family_present = root_font_family_value.is_some();
        let root_font_family_owns =
            root_font_family_present && self.root.explicit().root_font_family();
        let role_font_family_owns =
            role_font_family.is_some() && self.explicitly_configured(family_path);
        // Mermaid mirrors truthy root font values over the role-local Sequence value.
        let (font_family, _font_stack_measurement_winner) = if root_font_family_present {
            (
                root_font_family,
                Some(SequenceTypographyMeasurementWinner { path: "fontFamily" }),
            )
        } else if let Some(value) = role_font_family {
            (
                Some(value),
                Some(SequenceTypographyMeasurementWinner { path: family_path }),
            )
        } else {
            (None, None)
        };

        let root_font_size_value = self
            .effective_config
            .get("fontSize")
            .filter(|value| mermaid_config::json_value_is_truthy(value));
        let root_font_size = root_font_size_value
            .is_some()
            .then_some(self.root.root_font_size_css_px())
            .flatten();
        let role_font_size = self
            .sequence_config
            .get(size_key)
            .and_then(mermaid_config::json_f64_css_px);
        let root_font_size_present = root_font_size_value.is_some();
        let root_font_size_owns = root_font_size_present && self.root.explicit().root_font_size();
        let role_font_size_owns = role_font_size.is_some() && self.explicitly_configured(size_path);
        let (font_size, _font_size_measurement_winner) = if root_font_size_present {
            (
                root_font_size.unwrap_or(16.0),
                Some(SequenceTypographyMeasurementWinner { path: "fontSize" }),
            )
        } else if let Some(value) = role_font_size {
            (
                value,
                Some(SequenceTypographyMeasurementWinner { path: size_path }),
            )
        } else {
            (16.0, None)
        };

        let root_font_weight_value = self
            .effective_config
            .get("fontWeight")
            .filter(|value| mermaid_config::json_value_is_truthy(value));
        let role_font_weight_value = self.sequence_config.get(weight_key);
        let root_font_weight = root_font_weight_value.and_then(Self::parse_font_weight);
        let role_font_weight = role_font_weight_value.and_then(Self::parse_font_weight);
        let root_font_weight_present = root_font_weight_value.is_some();
        let root_font_weight_owns =
            root_font_weight_present && self.explicitly_configured("fontWeight");
        let role_font_weight_owns =
            role_font_weight_value.is_some() && self.explicitly_configured(weight_path);
        let (font_weight, _font_weight_measurement_winner) = if root_font_weight_present {
            (
                root_font_weight,
                Some(SequenceTypographyMeasurementWinner { path: "fontWeight" }),
            )
        } else if role_font_weight_value.is_some() {
            (
                role_font_weight,
                Some(SequenceTypographyMeasurementWinner { path: weight_path }),
            )
        } else {
            (Some("400".to_string()), None)
        };

        let explicit_style = theme_variable_font_family_owns
            || root_font_family_owns
            || (role_font_family_owns && !root_font_family_present)
            || root_font_size_owns
            || (role_font_size_owns && !root_font_size_present)
            || root_font_weight_owns
            || (role_font_weight_owns && !root_font_weight_present);

        SequenceRoleTypographyConfig {
            measurement_style: TextStyle {
                font_family,
                font_size,
                font_weight,
                font_style: None,
            },
            #[cfg(test)]
            font_stack_measurement_winner: _font_stack_measurement_winner,
            #[cfg(test)]
            font_size_measurement_winner: _font_size_measurement_winner,
            #[cfg(test)]
            font_weight_measurement_winner: _font_weight_measurement_winner,
            explicit_style,
        }
    }
}

pub(super) struct SequenceLayoutSettings {
    pub(super) diagram_margin_x: f64,
    pub(super) diagram_margin_y: f64,
    pub(super) bottom_margin_adj: f64,
    pub(super) box_margin: f64,
    pub(super) actor_margin: f64,
    pub(super) sequence_default_width: f64,
    pub(super) actor_height: f64,
    pub(super) wrap_padding: f64,
    pub(super) note_margin: f64,
    pub(super) box_text_margin: f64,
    pub(super) label_box_height: f64,
    pub(super) label_box_width: f64,
    pub(super) mirror_actors: bool,
    pub(super) right_angles: bool,
    pub(super) is_neo: bool,
    pub(super) activation_width: f64,
    pub(super) actor_text_style: TextStyle,
    pub(super) note_text_style: TextStyle,
    pub(super) msg_text_style: TextStyle,
    pub(super) loop_text_style: TextStyle,
}

pub(crate) fn density_default(
    config: &PresentationConfig,
    path: &str,
    value: f64,
    scale: f64,
) -> f64 {
    if config.explicit_config_owns_path(path) {
        value
    } else {
        value * scale
    }
}

impl SequenceLayoutSettings {
    pub(super) fn apply_density(
        &mut self,
        density: merman_theme_contract::v2::Density,
        config: &PresentationConfig,
    ) {
        let (padding, spacing) = density.scales();
        for (path, value, scale) in [
            (
                "sequence.diagramMarginX",
                &mut self.diagram_margin_x,
                padding,
            ),
            (
                "sequence.diagramMarginY",
                &mut self.diagram_margin_y,
                padding,
            ),
            ("sequence.boxMargin", &mut self.box_margin, spacing),
            ("sequence.actorMargin", &mut self.actor_margin, spacing),
            ("sequence.height", &mut self.actor_height, padding),
            ("sequence.noteMargin", &mut self.note_margin, padding),
            ("sequence.boxTextMargin", &mut self.box_text_margin, padding),
        ] {
            *value = density_default(config, path, *value, scale);
        }
    }

    pub(super) fn from_effective_config(
        effective_config: &PresentationConfig,
        typography: &super::typography::SequenceTypographyPlan,
    ) -> Self {
        let config = SequenceConfigView::from_mermaid_config(effective_config);

        let diagram_margin_x = config.sequence_compat_f64("diagramMarginX", 50.0);
        let diagram_margin_y = config.sequence_compat_f64("diagramMarginY", 10.0);
        let bottom_margin_adj = config.sequence_compat_f64("bottomMarginAdj", 1.0);
        let box_margin = config.sequence_compat_f64("boxMargin", 10.0);
        let actor_margin = config.sequence_compat_f64("actorMargin", 50.0);
        let sequence_default_width = config.sequence_compat_f64("width", 150.0);
        let actor_height = config.sequence_compat_f64("height", 65.0);
        let wrap_padding = config.sequence_compat_f64("wrapPadding", 10.0);
        let note_margin = config.sequence_compat_f64("noteMargin", 10.0);
        let box_text_margin = config.sequence_compat_f64("boxTextMargin", 5.0);
        let label_box_height = config.sequence_compat_f64("labelBoxHeight", 20.0);
        let label_box_width = config.sequence_compat_f64("labelBoxWidth", 50.0);
        let mirror_actors = config.sequence_bool("mirrorActors", true);
        let right_angles = config.sequence_bool("rightAngles", false);
        let is_neo = config.root.look().is_neo();
        let activation_width = config.sequence_compat_f64_min("activationWidth", 10.0, 1.0);

        Self {
            diagram_margin_x,
            diagram_margin_y,
            bottom_margin_adj,
            box_margin,
            actor_margin,
            sequence_default_width,
            actor_height,
            wrap_padding,
            note_margin,
            box_text_margin,
            label_box_height,
            label_box_width,
            mirror_actors,
            right_angles,
            is_neo,
            activation_width,
            actor_text_style: typography.actor().measurement_style().clone(),
            note_text_style: typography.note().measurement_style().clone(),
            msg_text_style: typography.message().measurement_style().clone(),
            loop_text_style: typography.loop_label().measurement_style().clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sequence_layout_settings(config: Value) -> SequenceLayoutSettings {
        let effective_config = crate::preparation::test_support::presentation_config(config);
        let typography =
            super::super::typography::SequenceTypographyPlan::resolve(&effective_config);
        SequenceLayoutSettings::from_effective_config(&effective_config, &typography)
    }

    #[test]
    fn note_weight_matches_source_numeric_string_and_global_precedence() {
        for (config, expected) in [
            (json!({}), Some("400")),
            (json!({"sequence": {"noteFontWeight": 700}}), Some("700")),
            (
                json!({"sequence": {"noteFontWeight": "bold"}}),
                Some("bold"),
            ),
            (
                json!({"fontWeight": 500, "sequence": {"noteFontWeight": 700}}),
                Some("500"),
            ),
            (
                json!({"fontWeight": "600", "sequence": {"noteFontWeight": 700}}),
                Some("600"),
            ),
            (
                json!({"fontWeight": 0, "sequence": {"noteFontWeight": 700}}),
                Some("700"),
            ),
            (
                json!({"fontWeight": "", "sequence": {"noteFontWeight": 700}}),
                Some("700"),
            ),
            (
                json!({"sequence": {"noteFontWeight": "700; font-style: italic"}}),
                None,
            ),
            (
                json!({"sequence": {"noteFontWeight": "700 !important"}}),
                None,
            ),
            (
                json!({"sequence": {"noteFontWeight": "bolder"}}),
                Some("bolder"),
            ),
            (
                json!({"sequence": {"noteFontWeight": "inherit"}}),
                Some("inherit"),
            ),
            (
                json!({"sequence": {"noteFontWeight": 700.5}}),
                Some("700.5"),
            ),
            (json!({"sequence": {"noteFontWeight": 0}}), None),
        ] {
            let settings = sequence_layout_settings(config.clone());
            assert_eq!(
                settings.note_text_style.font_weight.as_deref(),
                expected,
                "{config}"
            );
        }
    }

    #[test]
    fn actor_weight_uses_one_selected_value_for_layout_and_rendering() {
        for (root, expected) in [
            (json!("bogus"), None),
            (json!(true), None),
            (json!("700; font-style: italic"), None),
            (json!("bolder"), Some("bolder")),
            (json!("inherit"), Some("inherit")),
            (json!(false), Some("700")),
            (json!(0), Some("700")),
            (json!(""), Some("700")),
        ] {
            let config = json!({
                "fontWeight": root,
                "sequence": {
                    "actorFontWeight": 700,
                    "noteFontWeight": 700,
                    "messageFontWeight": 700
                }
            });
            let view = SequenceConfigView::new(&config);
            let settings = sequence_layout_settings(config.clone());
            for weight in [
                view.resolve_role_typography(SequenceTypographyConfigRole::Actor)
                    .measurement_style()
                    .font_weight
                    .clone(),
                settings.actor_text_style.font_weight,
                settings.note_text_style.font_weight,
                settings.msg_text_style.font_weight,
            ] {
                assert_eq!(weight.as_deref(), expected, "{config}");
            }
        }
    }

    #[test]
    fn sequence_weights_preserve_static_css_keywords() {
        for weight in [
            "normal",
            "bold",
            "bolder",
            "lighter",
            "inherit",
            "initial",
            "unset",
            "revert",
            "revert-layer",
        ] {
            assert_eq!(
                SequenceConfigView::parse_font_weight(&json!(weight.to_uppercase())).as_deref(),
                Some(weight),
            );
        }
    }

    #[test]
    fn sequence_layout_settings_preserve_layout_numeric_string_config() {
        let cfg = json!({
            "look": "neo",
            "fontFamily": "Global, Arial",
            "fontSize": "22",
            "fontWeight": 700,
            "sequence": {
                "width": "240",
                "height": "80",
                "activationWidth": "0.25",
                "mirrorActors": false,
                "messageFontFamily": "Message",
                "messageFontSize": "18",
                "messageFontWeight": "300"
            }
        });

        let settings = sequence_layout_settings(cfg);

        assert_eq!(settings.sequence_default_width, 240.0);
        assert_eq!(settings.actor_height, 80.0);
        assert_eq!(settings.activation_width, 1.0);
        assert!(!settings.mirror_actors);
        assert!(settings.is_neo);
        assert_eq!(
            settings.msg_text_style.font_family.as_deref(),
            Some("Global, Arial")
        );
        assert_eq!(settings.msg_text_style.font_size, 22.0);
        assert_eq!(settings.msg_text_style.font_weight.as_deref(), Some("700"));
    }

    #[test]
    fn sequence_layout_settings_use_family_font_fallbacks_without_global_font() {
        let cfg = json!({
            "sequence": {
                "actorFontFamily": "Actor",
                "actorFontSize": "19",
                "actorFontWeight": "500",
                "noteFontFamily": "Note",
                "noteFontSize": 20,
                "noteFontWeight": "600",
                "messageFontFamily": "Message",
                "messageFontSize": 21,
                "messageFontWeight": "700"
            }
        });

        let settings = sequence_layout_settings(cfg);

        assert_eq!(
            settings.actor_text_style.font_family.as_deref(),
            Some("Actor")
        );
        assert_eq!(settings.actor_text_style.font_size, 19.0);
        assert_eq!(
            settings.actor_text_style.font_weight.as_deref(),
            Some("500")
        );
        assert_eq!(
            settings.note_text_style.font_family.as_deref(),
            Some("Note")
        );
        assert_eq!(settings.note_text_style.font_size, 20.0);
        assert_eq!(settings.note_text_style.font_weight.as_deref(), Some("600"));
        assert_eq!(
            settings.msg_text_style.font_family.as_deref(),
            Some("Message")
        );
        assert_eq!(settings.msg_text_style.font_size, 21.0);
        assert_eq!(settings.msg_text_style.font_weight.as_deref(), Some("700"));
    }

    #[test]
    fn sequence_role_typography_keeps_winner_paths_after_css_size_selection() {
        for (root, expected_size, expected_path) in [
            (json!(""), 19.5, "sequence.actorFontSize"),
            (json!(0), 19.5, "sequence.actorFontSize"),
            (json!("22.25px"), 22.25, "fontSize"),
            (json!("invalid"), 16.0, "fontSize"),
        ] {
            let config = json!({
                "fontSize": root,
                "sequence": { "actorFontSize": "19.5px" }
            });
            let resolved = SequenceConfigView::new(&config)
                .resolve_role_typography(SequenceTypographyConfigRole::Actor);
            assert_eq!(
                resolved.measurement_style().font_size,
                expected_size,
                "{config}"
            );
            assert_eq!(
                resolved
                    .measurement_winner(SequenceFontProperty::Size)
                    .map(SequenceTypographyMeasurementWinner::path),
                Some(expected_path),
                "{config}"
            );
        }
    }

    #[test]
    fn sequence_role_typography_reports_root_winners_ahead_of_role_local_config() {
        let cfg = json!({
            "fontFamily": "Root Family",
            "fontSize": 22,
            "fontWeight": 700,
            "sequence": {
                "actorFontFamily": "Actor Family",
                "actorFontSize": 19,
                "actorFontWeight": 500
            }
        });

        let resolved = SequenceConfigView::new(&cfg)
            .resolve_role_typography(SequenceTypographyConfigRole::Actor);

        assert_eq!(
            resolved.measurement_style().font_family.as_deref(),
            Some("Root Family")
        );
        assert_eq!(resolved.measurement_style().font_size, 22.0);
        assert_eq!(
            resolved.measurement_style().font_weight.as_deref(),
            Some("700")
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Stack),
            Some(SequenceTypographyMeasurementWinner { path: "fontFamily" })
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Size),
            Some(SequenceTypographyMeasurementWinner { path: "fontSize" })
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Weight),
            Some(SequenceTypographyMeasurementWinner { path: "fontWeight" })
        );
    }

    #[test]
    fn sequence_role_typography_ignores_unowned_theme_defaults_ahead_of_root_config() {
        let cfg = json!({
            "fontFamily": "Root Family",
            "themeVariables": {"fontFamily": "Theme Family"},
            "sequence": {"actorFontFamily": "Actor Family"}
        });

        let resolved = SequenceConfigView::new(&cfg)
            .resolve_role_typography(SequenceTypographyConfigRole::Actor);

        assert_eq!(
            resolved.measurement_style().font_family.as_deref(),
            Some("Root Family")
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Stack),
            Some(SequenceTypographyMeasurementWinner { path: "fontFamily" })
        );
    }

    #[test]
    fn sequence_role_typography_keeps_explicit_root_font_ownership_after_mirroring() {
        let metadata = merman_core::MermaidEngine::new()
            .with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(json!({
                    "fontFamily": "Root Family",
                })),
            )
            .parse_metadata_sync("sequenceDiagram\nAlice->>Bob: Hello")
            .expect("parse Sequence site font config");
        let resolved = SequenceConfigView::from_mermaid_config(&metadata.effective_config)
            .resolve_role_typography(SequenceTypographyConfigRole::Actor);

        assert_eq!(
            resolved.measurement_style().font_family.as_deref(),
            Some("Root Family")
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Stack),
            Some(SequenceTypographyMeasurementWinner { path: "fontFamily" })
        );
    }

    #[test]
    fn sequence_role_typography_keeps_theme_variable_ownership_separate_from_measurement() {
        let metadata = merman_core::MermaidEngine::new()
            .with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(json!({
                    "fontFamily": "Root Family",
                    "themeVariables": {"fontFamily": "Theme Family"},
                })),
            )
            .parse_metadata_sync("sequenceDiagram\nAlice->>Bob: Hello")
            .expect("parse Sequence theme-variable font config");
        let resolved = SequenceConfigView::from_mermaid_config(&metadata.effective_config)
            .resolve_role_typography(SequenceTypographyConfigRole::Actor);

        assert_eq!(
            resolved.measurement_style().font_family.as_deref(),
            Some("Root Family")
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Stack),
            Some(SequenceTypographyMeasurementWinner { path: "fontFamily" })
        );
    }

    #[test]
    fn sequence_role_typography_uses_generated_root_defaults_on_mermaid_compatibility_path() {
        let metadata = merman_core::MermaidEngine::new()
            .with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(json!({
                    "sequence": {
                        "actorFontFamily": "Actor Family",
                        "actorFontSize": 19,
                        "actorFontWeight": 500,
                    },
                })),
            )
            .parse_metadata_sync("sequenceDiagram\nAlice->>Bob: Hello")
            .expect("parse Sequence role typography config");
        let resolved = SequenceConfigView::from_mermaid_config(&metadata.effective_config)
            .resolve_role_typography(SequenceTypographyConfigRole::Actor);
        let generated_root_family = metadata
            .effective_config
            .get_str("fontFamily")
            .expect("generated root fontFamily");

        assert_eq!(
            resolved.measurement_style().font_family.as_deref(),
            Some(generated_root_family)
        );
        assert_eq!(resolved.measurement_style().font_size, 16.0);
        assert_eq!(
            resolved.measurement_style().font_weight.as_deref(),
            Some("500")
        );
    }

    #[test]
    fn sequence_role_typography_reports_role_winners_only_without_global_values() {
        let cfg = json!({
            "sequence": {
                "actorFontFamily": "Actor Family",
                "actorFontSize": 19,
                "actorFontWeight": 500
            }
        });

        let resolved = SequenceConfigView::new(&cfg)
            .resolve_role_typography(SequenceTypographyConfigRole::Actor);

        assert_eq!(
            resolved.measurement_style().font_family.as_deref(),
            Some("Actor Family")
        );
        assert_eq!(resolved.measurement_style().font_size, 19.0);
        assert_eq!(
            resolved.measurement_style().font_weight.as_deref(),
            Some("500")
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Stack),
            Some(SequenceTypographyMeasurementWinner {
                path: "sequence.actorFontFamily",
            })
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Size),
            Some(SequenceTypographyMeasurementWinner {
                path: "sequence.actorFontSize",
            })
        );
        assert_eq!(
            resolved.measurement_winner(SequenceFontProperty::Weight),
            Some(SequenceTypographyMeasurementWinner {
                path: "sequence.actorFontWeight",
            })
        );
    }
}
