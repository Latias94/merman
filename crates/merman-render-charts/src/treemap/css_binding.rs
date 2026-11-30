use merman_markup::theme_color::{ColorChannel, ThemeColor, invert};
use merman_render_core::{
    Result,
    config::{
        config_css_number_or_string, config_string,
        config_theme_font_size_css_or_root_number_px_opt, selected_config_string,
    },
    mermaid_style::{is_safe_css_interpolation_value, visit_style_declaration_boundaries},
    svg_css::PreparedCommonCss,
};

#[derive(Debug)]
pub(crate) struct TreemapCssBinding {
    pub(crate) common: PreparedCommonCss,
    root_font_size_px: f64,
    pub(crate) title_color: String,
    pub(crate) label_color: String,
    pub(crate) value_color: String,
    pub(crate) section_stroke_color: String,
    pub(crate) section_stroke_width: String,
    pub(crate) section_fill_color: String,
    pub(crate) leaf_stroke_color: String,
    pub(crate) leaf_stroke_width: String,
    pub(crate) leaf_fill_color: String,
    pub(crate) label_font_size: String,
    pub(crate) value_font_size: String,
    pub(crate) title_font_size: String,
    pub(crate) color_scale: Vec<String>,
    pub(crate) color_scale_peer: Vec<String>,
    pub(super) color_scale_label: Vec<String>,
    text_color: String,
}

impl TreemapCssBinding {
    pub(super) fn new(
        config: &serde_json::Value,
        font_family: &str,
        fallback_c_scale: &[&'static str; 12],
    ) -> Result<Self> {
        let root_font_size_px =
            config_theme_font_size_css_or_root_number_px_opt(config).unwrap_or(16.0);
        let css_string = |path: &[&str]| {
            config_string(config, path).filter(|value| is_safe_css_interpolation_value(value))
        };
        let optional_color = |key: &str| css_string(&["themeVariables", key]);
        let color =
            |key: &str, fallback: &str| optional_color(key).unwrap_or_else(|| fallback.to_owned());
        let style_option = |key: &str, fallback: &str| {
            let value_at = |path: &[&str]| {
                config_css_number_or_string(config, path)
                    .filter(|value| is_safe_css_interpolation_value(value))
            };
            value_at(&["themeVariables", "treemap", key])
                .or_else(|| value_at(&["treemap", key]))
                .unwrap_or_else(|| fallback.to_owned())
        };

        let text_color = color("textColor", "#333");
        let selected_color = |paths: &[&'static str], fallback: &str| {
            paths
                .iter()
                .find_map(|path| {
                    selected_config_string(config, std::slice::from_ref(path))
                        .map(|(_, value)| value)
                        .filter(|value| is_safe_css_interpolation_value(value))
                })
                .unwrap_or(fallback)
                .to_owned()
        };
        let title_color = selected_color(
            &[
                "themeVariables.treemap.titleColor",
                "treemap.titleColor",
                "themeVariables.titleColor",
                "themeVariables.textColor",
            ],
            &text_color,
        );
        let raw_theme_name =
            config_string(config, &["theme"]).unwrap_or_else(|| "default".to_owned());
        let theme_name = raw_theme_name.trim().to_ascii_lowercase();
        let label_text_color = color("labelTextColor", "black");
        let label_text_is_calculated = label_text_color.trim() == "calculated";
        let scale_label_color = selected_color(
            &[
                "themeVariables.scaleLabelColor",
                "themeVariables.labelTextColor",
            ],
            "black",
        );
        let neutral_special_label_color = color("cScale1", fallback_c_scale[1]);

        let color_scale = (0..12)
            .map(|i| color(&format!("cScale{i}"), fallback_c_scale[i]))
            .collect();
        let color_scale_peer = (0..12)
            .map(|i| color(&format!("cScalePeer{i}"), default_c_scale_peer(i)))
            .collect();
        let color_scale_label = (0..12)
            .map(|i| -> Result<String> {
                if let Some(color) = optional_color(&format!("cScaleLabel{i}")) {
                    return Ok(color);
                }
                Ok(match theme_name.as_str() {
                    "dark" | "forest" => scale_label_color.clone(),
                    "neutral" => {
                        if i == 0 || i == 2 {
                            neutral_special_label_color.clone()
                        } else {
                            scale_label_color.clone()
                        }
                    }
                    _ => {
                        if label_text_is_calculated {
                            scale_label_color.clone()
                        } else if i == 0 || i == 3 {
                            invert(&label_text_color)?
                        } else {
                            label_text_color.clone()
                        }
                    }
                })
            })
            .collect::<Result<Vec<_>>>()?;

        Ok(Self {
            common: PreparedCommonCss::with_resolved_typography(
                config,
                font_family.to_owned(),
                format!("{root_font_size_px}px"),
            ),
            root_font_size_px,
            title_color,
            label_color: css_string(&["themeVariables", "treemap", "labelColor"])
                .or_else(|| css_string(&["treemap", "labelColor"]))
                .unwrap_or_else(|| text_color.clone()),
            value_color: css_string(&["themeVariables", "treemap", "valueColor"])
                .or_else(|| css_string(&["treemap", "valueColor"]))
                .unwrap_or_else(|| text_color.clone()),
            section_stroke_color: style_option("sectionStrokeColor", "black"),
            section_stroke_width: style_option("sectionStrokeWidth", "1"),
            section_fill_color: style_option("sectionFillColor", "#efefef"),
            leaf_stroke_color: style_option("leafStrokeColor", "black"),
            leaf_stroke_width: style_option("leafStrokeWidth", "1"),
            leaf_fill_color: style_option("leafFillColor", "#efefef"),
            label_font_size: style_option("labelFontSize", "12px"),
            value_font_size: style_option("valueFontSize", "10px"),
            title_font_size: style_option("titleFontSize", "14px"),
            color_scale,
            color_scale_peer,
            color_scale_label,
            text_color,
        })
    }

    pub(super) const fn root_font_size_px(&self) -> f64 {
        self.root_font_size_px
    }

    pub(super) fn set_root_font_size_px(&mut self, size: f64) {
        self.root_font_size_px = size;
    }

    pub(crate) fn readable_leaf_label_fill(
        &self,
        leaf_fill: &str,
        leaf_rect_style: &str,
        leaf_label_fill: String,
    ) -> String {
        if is_transparent(leaf_fill)
            && !style_has_non_empty_decl(leaf_rect_style, "fill")
            && is_white_like(&leaf_label_fill)
        {
            self.text_color.clone()
        } else {
            leaf_label_fill
        }
    }
}

fn default_c_scale_peer(index: usize) -> &'static str {
    match index {
        0 => "hsl(240, 100%, 61.2745098039%)",
        1 => "hsl(60, 100%, 48.5294117647%)",
        2 => "hsl(80, 100%, 56.2745098039%)",
        3 => "hsl(270, 100%, 61.2745098039%)",
        4 => "hsl(300, 100%, 61.2745098039%)",
        5 => "hsl(330, 100%, 61.2745098039%)",
        6 => "hsl(0, 100%, 61.2745098039%)",
        7 => "hsl(30, 100%, 61.2745098039%)",
        8 => "hsl(90, 100%, 61.2745098039%)",
        9 => "hsl(150, 100%, 61.2745098039%)",
        10 => "hsl(180, 100%, 61.2745098039%)",
        _ => "hsl(210, 100%, 61.2745098039%)",
    }
}

fn is_transparent(color: &str) -> bool {
    ThemeColor::parse(color.trim()).is_ok_and(|color| color.channel(ColorChannel::Alpha) == 0.0)
}

fn is_white_like(color: &str) -> bool {
    ThemeColor::parse(color.trim()).is_ok_and(|color| {
        color.channel(ColorChannel::Red) >= 250.0
            && color.channel(ColorChannel::Green) >= 250.0
            && color.channel(ColorChannel::Blue) >= 250.0
    })
}

fn style_has_non_empty_decl(style: &str, property: &str) -> bool {
    let mut found = false;
    visit_style_declaration_boundaries(style, |boundary| {
        let declaration = boundary.raw();
        let declaration = declaration.strip_suffix(';').unwrap_or(declaration);
        found |= declaration.split_once(':').is_some_and(|(key, value)| {
            key.trim().eq_ignore_ascii_case(property) && !value.trim().is_empty()
        });
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::treemap::test_support::FALLBACK_C_SCALE;
    use serde_json::json;

    #[test]
    fn prepared_roles_keep_root_options_and_raw_css_spelling() {
        let binding = TreemapCssBinding::new(
            &json!({
                "theme": "custom",
                "themeVariables": {
                    "textColor": "#101010", "titleColor": "#202020",
                    "labelTextColor": "rgb(10, 20, 30)",
                    "cScale0": "#010203", "cScalePeer0": "#040506", "cScaleLabel0": "#070809",
                    "treemap": {"titleColor": "#888888", "sectionFillColor": "#999999"}
                },
                "treemap": {
                    "titleColor": "#777777", "labelColor": "#555555", "valueColor": "#666666",
                    "sectionStrokeColor": "#111111", "sectionStrokeWidth": 2,
                    "sectionFillColor": "#222222", "leafStrokeColor": "#333333",
                    "leafStrokeWidth": "3px", "leafFillColor": "#444444",
                    "labelFontSize": "13px", "valueFontSize": "11px", "titleFontSize": "15px"
                }
            }),
            "Inter",
            &FALLBACK_C_SCALE,
        )
        .expect("prepared Treemap roles");
        assert_eq!(binding.title_color, "#888888");
        assert_eq!(binding.label_color, "#555555");
        assert_eq!(binding.value_color, "#666666");
        assert_eq!(binding.section_stroke_color, "#111111");
        assert_eq!(binding.section_stroke_width, "2");
        assert_eq!(binding.section_fill_color, "#999999");
        assert_eq!(binding.leaf_stroke_color, "#333333");
        assert_eq!(binding.leaf_stroke_width, "3px");
        assert_eq!(binding.leaf_fill_color, "#444444");
        assert_eq!(binding.label_font_size, "13px");
        assert_eq!(binding.value_font_size, "11px");
        assert_eq!(binding.title_font_size, "15px");
        assert_eq!(binding.color_scale[0], "#010203");
        assert_eq!(binding.color_scale_peer[0], "#040506");
        assert_eq!(binding.color_scale_label[0], "#070809");
    }

    #[test]
    fn prepared_default_scales_keep_configured_colors_and_transparent_readability() {
        let binding = TreemapCssBinding::new(&json!({
            "themeVariables": {"labelTextColor": "rgb(10, 20, 30)", "cScale0": "#123456", "cScalePeer0": "#654321"}
        }), "Inter", &FALLBACK_C_SCALE).expect("prepared default scales");
        assert_eq!(binding.color_scale[0], "#123456");
        assert_eq!(binding.color_scale[1], FALLBACK_C_SCALE[1]);
        assert_eq!(binding.color_scale_peer[0], "#654321");
        assert_eq!(binding.color_scale_label[0], "#f5ebe1");
        assert_eq!(binding.color_scale_label[1], "rgb(10, 20, 30)");
        assert_eq!(binding.color_scale_label[3], "#f5ebe1");
        assert_eq!(
            binding.readable_leaf_label_fill(
                "transparent",
                r#"--annotation:"a;fill:red" !important"#,
                "#ffffff".into()
            ),
            "#333".to_owned()
        );
        assert_eq!(
            binding.readable_leaf_label_fill(
                "rgba(10 20 30 / 0)",
                r##"--annotation:"a;b" !important;FiLL:url("#paint") !important"##,
                "white".into()
            ),
            "white".to_owned()
        );
        assert_eq!(
            binding.readable_leaf_label_fill("transparent", "", "var(--label)".into()),
            "var(--label)".to_owned()
        );
        assert_eq!(
            binding.readable_leaf_label_fill("rgba(10 20 30 / 0)", "", "rgb(250 251 252)".into()),
            "#333".to_owned()
        );
    }

    #[test]
    fn calculated_labels_and_theme_specific_fallbacks_do_not_parse_sentinel() {
        let calculated = TreemapCssBinding::new(&json!({
            "theme": "base", "themeVariables": {"labelTextColor": "calculated", "scaleLabelColor": "var(--label)"}
        }), "Inter", &FALLBACK_C_SCALE).expect("calculated label sentinel");
        assert!(
            calculated
                .color_scale_label
                .iter()
                .all(|color| color == "var(--label)")
        );
        let neutral = TreemapCssBinding::new(&json!({
            "theme": "neutral", "themeVariables": {"cScale1": "#112233", "scaleLabelColor": "#445566"}
        }), "Inter", &FALLBACK_C_SCALE).expect("neutral label roles");
        assert_eq!(neutral.color_scale_label[0], "#112233");
        assert_eq!(neutral.color_scale_label[2], "#112233");
        assert_eq!(neutral.color_scale_label[1], "#445566");
        let fallback = TreemapCssBinding::new(
            &json!({"themeVariables": {"textColor": "#101010", "titleColor": "#202020"}}),
            "Inter",
            &FALLBACK_C_SCALE,
        )
        .unwrap();
        assert_eq!(fallback.title_color, "#202020");
        assert_eq!(fallback.label_color, "#101010");
        assert_eq!(fallback.value_color, "#101010");
        assert!(matches!(
            TreemapCssBinding::new(
                &json!({"themeVariables":{"labelTextColor":"not-a-color"}}),
                "Inter",
                &FALLBACK_C_SCALE,
            ),
            Err(merman_render_core::Error::Color(_))
        ));
    }
}
