use merman_model::presentation::PresentationConfig;
use merman_render_core::config::{ConfigLookup, FontFamilyPolicy, ResolvedRootConfig};
use merman_render_core::mermaid_style::font_family_css;
use merman_render_core::text::TextStyle;

use super::{
    DEFAULT_NODE_SPACING, DEFAULT_RANK_SPACING, FlowchartConfigView, FlowchartLayoutSettings,
    density_scales, scale_density_dimension, scale_resolved_node_padding,
};
use crate::preparation::ResolvedFlowConfig;

impl ResolvedFlowConfig {
    pub(crate) fn new(
        effective_config: &PresentationConfig,
        root: std::sync::Arc<ResolvedRootConfig>,
        typography: &FlowchartBaseTypographyPlan,
        density: Option<merman_theme_contract::v2::Density>,
    ) -> Self {
        let config = FlowchartConfigView::with_root(effective_config, &root);
        let mut settings = config.layout_settings();
        typography.apply_to_styles(
            &mut settings.text_style,
            &mut settings.html_label_text_style,
        );
        if let Some(density) = density {
            let (_, spacing) = density_scales(density);
            settings.node_padding =
                scale_resolved_node_padding(config.resolved_node_padding(), density);
            settings.nodesep = scale_density_dimension(settings.nodesep, spacing)
                .unwrap_or(DEFAULT_NODE_SPACING * spacing);
            settings.ranksep = scale_density_dimension(settings.ranksep, spacing)
                .unwrap_or(DEFAULT_RANK_SPACING * spacing);
        }
        Self {
            root,
            settings: std::sync::Arc::new(settings),
        }
    }
}

/// Shared family text defaults for layout, HTML measurement and SVG.
#[derive(Debug, Clone)]
pub struct FlowchartBaseTypographyPlan {
    font_family_css: String,
    font_size_px: f64,
    html_font_size_px: f64,
    native_weight: Option<u16>,
    code_font_family: Option<String>,
}

#[derive(Debug)]
pub struct FlowchartBaseTypographyStyles {
    pub font_family: String,
    pub font_size: f64,
    pub text_style: TextStyle,
    pub html_label_text_style: TextStyle,
}

impl FlowchartBaseTypographyPlan {
    pub fn resolve(effective_config: &PresentationConfig) -> Self {
        let root = ResolvedRootConfig::from_presentation(effective_config);
        Self::resolve_with_root(effective_config, &root)
    }

    pub(crate) fn resolve_with_root(
        effective_config: &PresentationConfig,
        root: &ResolvedRootConfig,
    ) -> Self {
        let config = FlowchartConfigView::with_root(effective_config, root);
        let font_family_css = root
            .font_family_css(FontFamilyPolicy::FlowchartGeneratedThemeAware)
            .to_owned();
        let font_size_px = config.render_font_size();
        Self {
            font_family_css,
            font_size_px,
            html_font_size_px: font_size_px,
            native_weight: None,
            code_font_family: None,
        }
    }

    pub fn native(typography: &merman_theme_contract::v2::Typography) -> Self {
        Self {
            font_family_css: font_family_css(typography.stack(typography.body_family)),
            font_size_px: typography.base_size_px,
            html_font_size_px: typography.base_size_px,
            native_weight: Some(typography.label_weight),
            code_font_family: Some(font_family_css(typography.stack(typography.code_family))),
        }
    }

    pub(crate) fn code_font_family(&self) -> Option<&str> {
        self.code_font_family.as_deref()
    }

    pub(super) fn layout_settings(
        &self,
        effective_config: &(impl ConfigLookup + ?Sized),
    ) -> FlowchartLayoutSettings {
        let config = FlowchartConfigView::new(effective_config);
        let mut settings = config.layout_settings();
        self.apply_to_styles(
            &mut settings.text_style,
            &mut settings.html_label_text_style,
        );
        settings
    }

    pub fn render_styles(
        &self,
        effective_config: &(impl ConfigLookup + ?Sized),
    ) -> FlowchartBaseTypographyStyles {
        let root = ResolvedRootConfig::from_config(effective_config);
        self.render_styles_with_root(effective_config, &root)
    }

    pub(super) fn render_styles_with_root(
        &self,
        effective_config: &(impl ConfigLookup + ?Sized),
        root: &ResolvedRootConfig,
    ) -> FlowchartBaseTypographyStyles {
        let config = FlowchartConfigView::with_root(effective_config, root);
        let mut text_style = config.render_text_style(&self.font_family_css, self.font_size_px);
        if let Some(weight) = self.native_weight {
            text_style.font_weight = Some(weight.to_string());
        }
        let mut html_label_text_style = text_style.clone();
        html_label_text_style.font_size = self.html_font_size_px;
        FlowchartBaseTypographyStyles {
            font_family: self.font_family_css.to_string(),
            font_size: self.font_size_px,
            text_style,
            html_label_text_style,
        }
    }

    fn apply_to_styles(&self, text_style: &mut TextStyle, html_label_text_style: &mut TextStyle) {
        if text_style.font_family.as_deref() != Some(self.font_family_css.as_str()) {
            text_style.font_family = Some(self.font_family_css.clone());
        }
        text_style.font_size = self.font_size_px;
        if html_label_text_style.font_family.as_deref() != Some(self.font_family_css.as_str()) {
            html_label_text_style.font_family = Some(self.font_family_css.clone());
        }
        html_label_text_style.font_size = self.html_font_size_px;
        if let Some(weight) = self.native_weight {
            text_style.font_weight = Some(weight.to_string());
            html_label_text_style
                .font_weight
                .clone_from(&text_style.font_weight);
        }
    }
}
