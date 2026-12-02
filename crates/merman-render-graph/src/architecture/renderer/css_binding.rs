use merman_model::presentation::PresentationConfig;
use merman_render_core::config::{config_css_number_or_string, config_f64};
use merman_render_core::svg_css::PreparedCommonCss;
use merman_render_core::theme_svg::marker::CanonicalMarkerSpec;
use merman_theme_contract::v2::MarkerStyle;

#[derive(Debug)]
pub struct ArchitectureCssBinding {
    pub(crate) common: PreparedCommonCss,
    pub(crate) edge_color: String,
    pub(crate) arrow_color: String,
    pub edge_width: String,
    pub(crate) group_border_color: String,
    pub(crate) group_border_width: String,
    pub icon_size_px: f64,
    pub padding_px: f64,
    native_shoal_viewport_padding_px: f64,
    pub(crate) arch_font_size_px: f64,
    pub(crate) use_max_width: bool,
}

impl ArchitectureCssBinding {
    #[doc(hidden)]
    pub fn arrow_marker(&self, style: MarkerStyle) -> Option<CanonicalMarkerSpec> {
        self.arrow_marker_for_icon(style, self.icon_size_px)
    }

    #[doc(hidden)]
    pub fn arrow_marker_for_icon(
        &self,
        style: MarkerStyle,
        icon_size_px: f64,
    ) -> Option<CanonicalMarkerSpec> {
        CanonicalMarkerSpec::new(style, icon_size_px / 6.0, 2.0 * self.edge_stroke_outset())
    }

    /// Diagram-local padding. The SVG root adds the theme's canvas padding separately.
    #[doc(hidden)]
    pub fn shoal_viewport_padding_px(&self) -> f64 {
        self.native_shoal_viewport_padding_px
    }

    #[doc(hidden)]
    pub fn native_shoal_group_icon_size_px(&self) -> f64 {
        (self.arch_font_size_px * 1.25).clamp(16.0, 22.0)
    }

    pub fn edge_stroke_outset(&self) -> f64 {
        self.stroke_outset(&self.edge_width, 3.0)
    }

    #[doc(hidden)]
    pub fn group_stroke_outset(&self) -> f64 {
        self.stroke_outset(&self.group_border_width, 2.0)
    }

    fn stroke_outset(&self, width: &str, fallback: f64) -> f64 {
        use merman_render_core::mermaid_style::{CssFontSizeContext, resolve_mermaid_font_size_px};

        let base = CssFontSizeContext::uniform(16.0);
        let width = width.trim();
        let resolved = if width.contains('%') {
            // SVG resolves stroke percentages against its viewport, not its font.
            None
        } else {
            let font_size =
                resolve_mermaid_font_size_px(self.common.font_size_css(), base).unwrap_or(16.0);
            resolve_mermaid_font_size_px(width, CssFontSizeContext::new(font_size, 16.0))
        };
        resolved.unwrap_or(fallback) / 2.0
    }

    pub(super) fn apply_native(
        &mut self,
        theme: &merman_theme_contract::v2::FamilyTheme,
        native: &super::ArchitectureNativeStyle,
        config: &PresentationConfig,
    ) {
        use super::native_theme::authored;

        self.common = self.common.clone().with_text_color(&native.text_ink);
        self.arch_font_size_px = native.layout_text.font_size;
        if !config.explicit_config_owns_path("architecture.padding") {
            let padding = theme.form.density.scales().0;
            self.padding_px *= padding;
            self.native_shoal_viewport_padding_px = 12.0 * padding;
        }
        self.edge_color = authored(
            config,
            &["themeVariables.archEdgeColor", "themeVariables.lineColor"],
        )
        .map_or_else(|| theme.roles.stroke_connector.to_string(), str::to_owned);
        self.arrow_color = authored(config, &["themeVariables.archEdgeArrowColor"])
            .map_or_else(|| self.edge_color.clone(), str::to_owned);
        if !config.explicit_config_owns_path("themeVariables.archEdgeWidth") {
            self.edge_width = format!("{}px", theme.form.connector_width);
        }
        self.group_border_color = authored(
            config,
            &[
                "themeVariables.archGroupBorderColor",
                "themeVariables.primaryBorderColor",
            ],
        )
        .map_or_else(|| native.node_stroke.clone(), str::to_owned);
        if !config.explicit_config_owns_path("themeVariables.archGroupBorderWidth") {
            self.group_border_width = format!("{}px", native.stroke_width);
        }
    }

    pub(super) fn resolve(
        config: &PresentationConfig,
        font_family: &str,
        font_size_css: String,
    ) -> Self {
        let edge_color = config
            .get_str("themeVariables.archEdgeColor")
            .or_else(|| config.get_str("themeVariables.lineColor"))
            .unwrap_or("#333333");
        let padding_px = config_f64(config, &["architecture", "padding"])
            .unwrap_or(40.0)
            .max(0.0);
        Self {
            common: PreparedCommonCss::with_resolved_typography(
                config,
                font_family.to_owned(),
                font_size_css,
            ),
            arrow_color: config
                .get_str("themeVariables.archEdgeArrowColor")
                .unwrap_or(edge_color)
                .to_owned(),
            edge_color: edge_color.to_owned(),
            edge_width: config_css_number_or_string(config, &["themeVariables", "archEdgeWidth"])
                .unwrap_or_else(|| "3".to_owned()),
            group_border_color: config
                .get_str("themeVariables.archGroupBorderColor")
                .or_else(|| config.get_str("themeVariables.primaryBorderColor"))
                .unwrap_or("hsl(240, 60%, 86.2745098039%)")
                .to_owned(),
            group_border_width: config_css_number_or_string(
                config,
                &["themeVariables", "archGroupBorderWidth"],
            )
            .unwrap_or_else(|| "2px".to_owned()),
            icon_size_px: config_f64(config, &["architecture", "iconSize"])
                .unwrap_or(80.0)
                .max(1.0),
            padding_px,
            native_shoal_viewport_padding_px: padding_px,
            arch_font_size_px: config_f64(config, &["architecture", "fontSize"])
                .unwrap_or(16.0)
                .max(1.0),
            use_max_width: config.get_bool("architecture.useMaxWidth").unwrap_or(true),
        }
    }
}
