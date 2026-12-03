use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    config::config_css_number_or_string, mermaid_style::parse_css_absolute_length_px,
};
use serde_json::Value;

/// The CSS token and its measurable width share the same source selection.
#[derive(Debug)]
pub(crate) struct ClassRelationWidthBinding {
    css: String,
    measured: Option<f32>,
    owns_parity_bounds: bool,
}

impl ClassRelationWidthBinding {
    pub(super) fn from_config(config: &PresentationConfig) -> Self {
        let theme_variables = config.get("themeVariables").unwrap_or(&Value::Null);
        let css = config_css_number_or_string(theme_variables, &["strokeWidth"]);
        Self {
            measured: css
                .as_deref()
                .and_then(parse_css_absolute_length_px)
                .filter(|value| *value <= f32::MAX as f64)
                .map(|value| value as f32),
            owns_parity_bounds: css.is_some()
                && config.explicit_config_owns_path("themeVariables.strokeWidth"),
            css: css.unwrap_or_else(|| "1".to_owned()),
        }
    }

    pub(super) fn from_native(width: f64) -> Self {
        Self {
            css: width.to_string(),
            measured: Some(width as f32),
            owns_parity_bounds: true,
        }
    }

    pub(crate) fn css(&self) -> &str {
        &self.css
    }

    pub(crate) fn paint_width(&self) -> Option<f32> {
        self.measured.filter(|_| self.owns_parity_bounds)
    }

    pub(crate) fn canonical_width(&self) -> f32 {
        self.measured.unwrap_or(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn class_relation_width_uses_css_absolute_units_for_geometry() {
        for (authored, pixels) in [
            ("24px", 24.0),
            ("18pt", 24.0),
            ("24pt", 32.0),
            ("2pc", 32.0),
            ("1in", 96.0),
            ("2.54cm", 96.0),
            ("25.4mm", 96.0),
            ("101.6q", 96.0),
        ] {
            let explicit = json!({ "themeVariables": { "strokeWidth": authored } });
            let config = PresentationConfig::from_config_controlled(
                merman_model::MermaidConfig::from_value(explicit),
                &Default::default(),
                &Default::default(),
            )
            .unwrap()
            .unwrap();
            let binding = ClassRelationWidthBinding::from_config(&config);
            assert_eq!(binding.css(), authored);
            assert_eq!(binding.canonical_width(), pixels);
            assert_eq!(binding.paint_width(), Some(pixels));
        }
    }
}
