use merman_model::presentation::PresentationConfig;
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    graph_layout::Size,
    theme_svg::{edge_label_background::TransparentCanvasCaption, marker::CanonicalMarkerSpec},
};
use merman_render_core::{
    mermaid_style::font_family_css, route_types::Marker, theme_svg::best_ink,
};
use merman_theme_contract::v2::{Color, EdgeLabelBackground, EdgeStyle, FamilyTheme, MarkerStyle};

use super::{RequirementConfigView, RequirementCssBinding};

#[derive(Debug)]
pub(crate) struct RequirementNativeStyle {
    pub(crate) emphasis: String,
    pub(crate) emphasis_ink: String,
    pub(crate) title_family: String,
    pub(crate) title_weight: String,
    pub(crate) title_ink: String,
    pub(crate) guide: String,
    pub(crate) radius: f64,
    pub(crate) border_width: f64,
    pub(crate) connector_width: f64,
    pub(crate) edge_style: EdgeStyle,
    pub(crate) marker_style: MarkerStyle,
    #[cfg(feature = "layout-shoal")]
    pub(crate) automatic_caption: Option<TransparentCanvasCaption>,
    risk_ink: [String; 4],
}

impl RequirementNativeStyle {
    pub(crate) const ARROW_SIZE: f64 = 20.0;

    pub(crate) fn arrow_path(&self) -> Option<&'static str> {
        merman_render_core::theme_svg::marker::arrow_path(self.marker_style)
    }

    pub(crate) fn risk_ink(&self, risk: &str) -> &str {
        let risk = risk.trim();
        let [low, medium, high, other] = &self.risk_ink;
        if risk.eq_ignore_ascii_case("low") {
            low
        } else if risk.eq_ignore_ascii_case("medium") {
            medium
        } else if risk.eq_ignore_ascii_case("high") {
            high
        } else {
            other
        }
    }
}

impl RequirementCssBinding {
    pub fn edge_style(&self) -> Option<EdgeStyle> {
        self.native.as_ref().map(|style| style.edge_style)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn shoal_caption_size(&self, label: Size) -> Size {
        let plate = self
            .native
            .as_ref()
            .and_then(|style| style.automatic_caption);
        plate.map_or(label, |plate| {
            let envelope = plate.footprint(kurbo::Rect::from_origin_size(
                (0.0, 0.0),
                (label.width, label.height),
            ));
            Size {
                width: envelope.width(),
                height: envelope.height(),
            }
        })
    }

    pub(crate) fn canonical_stroke_width(
        &self,
        config: &RequirementConfigView<'_, impl merman_render_core::config::ConfigLookup + ?Sized>,
    ) -> f64 {
        self.native.as_ref().map_or_else(
            || config.canonical_stroke_width(),
            |style| style.connector_width,
        )
    }

    pub fn relation_markers(
        &self,
        config: &RequirementConfigView<'_, impl merman_render_core::config::ConfigLookup + ?Sized>,
    ) -> (Marker, Marker) {
        let half_stroke = self.canonical_stroke_width(config) / 2.0;
        let contains_radius = (9.0 + half_stroke).min(10.0);
        let contains = Marker {
            trim: 0.0,
            depth: 10.0 + contains_radius,
            width: 2.0 * contains_radius,
        };
        let custom_arrow = self
            .native
            .as_ref()
            .and_then(RequirementNativeStyle::arrow_path);
        let arrow = if config.look().is_neo() && custom_arrow.is_none() {
            let trim = half_stroke / 5.0_f64.sqrt();
            let half_width = 10.0 + 2.0 * trim;
            let scale = 20.0 / 25.0;
            Marker {
                trim: trim.min(5.0) * scale,
                depth: 20.0 * scale,
                width: 2.0 * half_width.min(12.5) * scale,
            }
        } else {
            Marker {
                trim: 0.0,
                depth: RequirementNativeStyle::ARROW_SIZE,
                width: RequirementNativeStyle::ARROW_SIZE,
            }
        };
        (contains, arrow)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn native_relation_markers(&self) -> [Option<CanonicalMarkerSpec>; 2] {
        self.native.as_ref().map_or([None; 2], |theme| {
            let size = RequirementNativeStyle::ARROW_SIZE;
            [
                CanonicalMarkerSpec::contains(size, theme.connector_width),
                CanonicalMarkerSpec::new(theme.marker_style, size, theme.connector_width),
            ]
        })
    }

    #[cfg(feature = "layout-shoal")]
    pub fn canonical_relation_markers(
        &self,
        config: &RequirementConfigView<'_, impl merman_render_core::config::ConfigLookup + ?Sized>,
    ) -> (Marker, Marker) {
        let (contains, arrow) = self.relation_markers(config);
        let [start, end] = self.native_relation_markers();
        (
            start.map_or(contains, CanonicalMarkerSpec::routing),
            end.map_or(arrow, CanonicalMarkerSpec::routing),
        )
    }

    pub(super) fn resolve_native(
        theme: &FamilyTheme,
        config: &PresentationConfig,
        canvas: Option<Color>,
    ) -> Self {
        let roles = &theme.roles;
        let typography = &theme.typography;
        let owns = |key: &str| config.explicit_config_owns_path(key);
        let native_font = (!owns("fontFamily"))
            .then(|| font_family_css(typography.stack(typography.body_family)));
        let native_size = (!owns("fontSize")).then_some(typography.base_size_px);
        let size_css = native_size.map(|size| format!("{size}px"));
        let mut binding = Self::resolve(config, native_font.as_deref(), size_css.as_deref());
        if let Some(size) = native_size {
            binding.layout.calculation_font_size = size;
        }
        binding.default_fill = roles.surface_node.to_string();
        binding
            .requirement_background
            .clone_from(&binding.default_fill);
        binding.default_stroke = roles.stroke_border.to_string();
        binding
            .requirement_border_color
            .clone_from(&binding.default_stroke);
        binding.node_border.clone_from(&binding.default_stroke);
        let primary = roles.text_primary.to_string();
        binding.common = binding.common.clone().with_text_color(&primary);
        binding.node_text_color.clone_from(&primary);
        binding.requirement_text_color.clone_from(&primary);
        binding.relation_label_color = primary;
        binding.line_color = roles.stroke_connector.to_string();
        binding.relation_color.clone_from(&binding.line_color);
        let connector_width = theme.form.connector_width;
        binding.relationship_line_stroke_width = format!("{connector_width}px");
        let background = match theme.form.edge_label_bg {
            EdgeLabelBackground::Auto | EdgeLabelBackground::Canvas => {
                canvas.unwrap_or_else(|| roles.canvas.first_color())
            }
            EdgeLabelBackground::Pill => roles.surface_node,
            EdgeLabelBackground::Transparent => Color::TRANSPARENT,
        };
        binding.edge_label_background = background.to_string();
        binding
            .requirement_edge_label_background
            .clone_from(&binding.edge_label_background);
        let title_family = if native_font.is_some() {
            font_family_css(typography.stack(typography.title_family))
        } else {
            binding.layout.font_family.clone()
        };
        let host = best_ink(roles.text_primary, None, &[], 4.5);
        let canvas_color = canvas
            .unwrap_or_else(|| roles.canvas.first_color())
            .composite(host, 1.0);
        let node_background = roles.surface_node.composite(canvas_color, 1.0);
        let risk_ink = |status| {
            best_ink(
                node_background,
                Some(status),
                &[
                    roles.text_primary,
                    Color::rgb(0, 0, 0),
                    Color::rgb(255, 255, 255),
                ],
                4.5,
            )
            .to_string()
        };
        binding.native = Some(RequirementNativeStyle {
            emphasis: roles.surface_emphasis.to_string(),
            emphasis_ink: roles.text_on_emphasis.to_string(),
            title_family,
            title_weight: typography.title_weight.to_string(),
            title_ink: roles.text_title.to_string(),
            guide: roles.stroke_guide.to_string(),
            radius: theme.form.radius,
            border_width: theme.form.stroke_width,
            connector_width,
            edge_style: theme.form.edge_style,
            marker_style: theme.form.marker_style,
            #[cfg(feature = "layout-shoal")]
            automatic_caption: TransparentCanvasCaption::for_theme(theme, canvas),
            risk_ink: [
                roles.status_success,
                roles.status_warn,
                roles.status_danger,
                roles.status_info,
            ]
            .map(risk_ink),
        });
        binding
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_theme_contract::v2::{Appearance, BuiltinPreset, ThemeCompiler};

    #[test]
    fn risk_ink_has_aa_contrast_in_every_preset_appearance() {
        let mut checked = 0;
        for &preset in BuiltinPreset::ALL {
            for &appearance in preset.supported_appearances() {
                let theme = ThemeCompiler::new()
                    .compile_preset(preset, Some(appearance))
                    .unwrap();
                let family = theme.family("requirement");
                let binding = RequirementCssBinding::resolve_native(
                    family,
                    &PresentationConfig::default(),
                    None,
                );
                let style = binding.native.unwrap();
                let host = match appearance {
                    Appearance::Light => Color::rgb(255, 255, 255),
                    Appearance::Dark => Color::rgb(0, 0, 0),
                };
                let canvas = family.roles.canvas.first_color().composite(host, 1.0);
                let background = family.roles.surface_node.composite(canvas, 1.0);
                for (risk, status) in [
                    ("low", family.roles.status_success),
                    ("medium", family.roles.status_warn),
                    ("high", family.roles.status_danger),
                    ("unknown", family.roles.status_info),
                ] {
                    let ink = Color::parse(style.risk_ink(risk)).unwrap();
                    let ratio = ink.composite(background, 1.0).contrast(background);
                    assert!(ratio >= 4.5, "{preset}/{appearance}/{risk}: {ratio:.2}:1");
                    if status.composite(background, 1.0).contrast(background) >= 4.5 {
                        assert_eq!(ink, status, "{preset}/{appearance}/{risk}");
                    }
                    checked += 1;
                }
            }
        }
        let appearances: usize = BuiltinPreset::ALL
            .iter()
            .map(|preset| preset.supported_appearances().len())
            .sum();
        assert_eq!(checked, appearances * 4);
    }
}
