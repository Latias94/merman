use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    config::json_f64,
    mermaid_style::{css_font_size_is_zero, resolve_explicit_css_absolute_font_size_px},
    number_format::canonical_number,
};
use serde_json::Value;

use crate::geometry_limits::{
    invalid_literal_length, invalid_signed_literal_length, nonnegative_svg_number,
};

use super::{WardleyLayoutFontSizes, theme::WardleyTextRole};

/// The four configurable SVG font-size expressions in the pinned Wardley renderer.
#[derive(Debug)]
pub(super) struct WardleyFontSizes {
    title: WardleyFontSize,
    axis: WardleyFontSize,
    stage: WardleyFontSize,
    label: WardleyFontSize,
    native_base: Option<WardleyFontSize>,
}

#[derive(Debug)]
pub(super) struct WardleyFontSize {
    pub(super) css: String,
    pub(super) used_px: Option<f64>,
}

impl WardleyFontSize {
    pub(super) fn numeric(size: f64) -> Self {
        if size.is_nan() {
            return Self::css("NaN".to_owned());
        }
        Self::css(canonical_number(size).to_string())
    }

    fn css(css: String) -> Self {
        let invalid_attribute = {
            let mut parser = cssparser::Parser::new(&css);
            let mut invalid = false;
            while let Ok(token) = parser.next() {
                if matches!(
                    token,
                    cssparser::Token::Semicolon | cssparser::Token::Delim('!')
                ) {
                    invalid = true;
                    break;
                }
            }
            invalid
        };
        if invalid_attribute {
            return Self { css, used_px: None };
        }
        // SVG attributes accept unitless numbers, but not declaration priority. Reuse the
        // existing absolute-length parser; relative, invalid and host-owned sizes stay unknown.
        let used_px = if css_font_size_is_zero(&css) {
            Some(0.0)
        } else {
            let mut parser = cssparser::Parser::new(&css);
            let coefficient = match parser.next() {
                Ok(cssparser::Token::Number { value, .. }) => {
                    let value = *value;
                    parser.is_exhausted().then_some(value)
                }
                Ok(cssparser::Token::Dimension { value, .. }) => Some(*value),
                _ => None,
            };
            coefficient
                .filter(|value| *value > 0.0 && value.is_normal())
                .and_then(|_| {
                    css.trim()
                        .parse::<f64>()
                        .ok()
                        .or_else(|| resolve_explicit_css_absolute_font_size_px(&css))
                })
                .filter(|size| *size > 0.0 && (*size as f32).is_normal())
        };
        Self { css, used_px }
    }
}

impl WardleyFontSizes {
    pub(super) fn from_config(config: &PresentationConfig) -> Self {
        let config = config.get("wardley-beta").unwrap_or(&Value::Null);
        let axis = config.get("axisFontSize").filter(|value| !value.is_null());
        let label = config.get("labelFontSize").filter(|value| !value.is_null());
        let axis_number = match axis {
            None => Some(12.0),
            Some(Value::String(css)) if invalid_literal_length(css) => Some(12.0),
            Some(value) => json_f64(value),
        };
        let direct = |value: Option<&Value>, fallback, invalid_length: fn(&str) -> bool| {
            value.map_or_else(
                || WardleyFontSize::numeric(fallback),
                |value| match value {
                    Value::Number(number) => {
                        WardleyFontSize::numeric(number.as_f64().unwrap_or(fallback))
                    }
                    Value::String(css) if !invalid_length(css) => WardleyFontSize::css(css.clone()),
                    _ => WardleyFontSize::numeric(fallback),
                },
            )
        };
        Self {
            title: WardleyFontSize::numeric(axis_number.map_or(f64::NAN, |size| size * 1.05)),
            axis: direct(axis, 12.0, invalid_literal_length),
            stage: WardleyFontSize::numeric(axis_number.map_or(f64::NAN, |size| size - 2.0)),
            label: direct(label, 10.0, invalid_signed_literal_length),
            native_base: None,
        }
    }

    pub(super) fn apply_native(&mut self, config: &PresentationConfig, base_size: f64) {
        let base_size = if nonnegative_svg_number(base_size * 1.05) {
            base_size
        } else {
            16.0
        };
        if !config.explicit_config_owns_path("wardley-beta.axisFontSize") {
            self.title = WardleyFontSize::numeric(base_size * 1.05);
            self.axis = WardleyFontSize::numeric(base_size);
            self.stage = WardleyFontSize::numeric((base_size - 2.0).max(0.0));
        }
        if !config.explicit_config_owns_path("wardley-beta.labelFontSize") {
            self.label = WardleyFontSize::numeric(base_size);
        }
        self.native_base = Some(WardleyFontSize::numeric(base_size));
    }

    pub(super) fn role(&self, role: WardleyTextRole) -> Option<&WardleyFontSize> {
        match role {
            WardleyTextRole::Title => Some(&self.title),
            WardleyTextRole::AxisLabel => Some(&self.axis),
            WardleyTextRole::StageLabel => Some(&self.stage),
            WardleyTextRole::NodeLabel
            | WardleyTextRole::AnchorLabel
            | WardleyTextRole::EvolvedLabel
            | WardleyTextRole::LinkLabel => Some(&self.label),
            WardleyTextRole::AnnotationPoint
            | WardleyTextRole::AnnotationBoxLine
            | WardleyTextRole::Note
            | WardleyTextRole::Accelerator
            | WardleyTextRole::Deaccelerator => self.native_base.as_ref(),
        }
    }

    pub(super) fn layout_sizes(&self) -> WardleyLayoutFontSizes {
        WardleyLayoutFontSizes {
            title_px: self.title.used_px,
            axis_px: self.axis.used_px,
            stage_px: self.stage.used_px,
            label_px: self.label.used_px,
            fixed_px: self.native_base.as_ref().and_then(|font| font.used_px),
        }
    }
}
