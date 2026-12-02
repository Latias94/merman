use merman_model::presentation::PresentationConfig;
use merman_render_core::config::config_f64;
use merman_render_core::mermaid_style::font_family_css;
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::edge_label_background::TransparentCanvasCaption;
use merman_theme_contract::v2::{Color, EdgeLabelBackground, EdgeStyle, FamilyTheme};

#[derive(Debug)]
pub struct ErNativeStyle {
    pub(super) body_family: Option<String>,
    pub(super) code_family: String,
    pub title_family: Option<String>,
    pub(super) font_size: Option<f64>,
    min_entity_height: Option<f64>,
    layout_scales: [f64; 4],
    pub title_weight: String,
    pub(super) heading_ink: String,
    pub guide: String,
    pub radius: f64,
    pub border_width: f64,
    pub connector_width: f64,
    pub edge_style: EdgeStyle,
    pub(super) label_background: String,
    #[cfg(feature = "layout-shoal")]
    pub(super) automatic_caption: Option<TransparentCanvasCaption>,
}

impl ErNativeStyle {
    pub fn resolve(
        theme: &FamilyTheme,
        config: &PresentationConfig,
        canvas: Option<Color>,
    ) -> Self {
        let typography = &theme.typography;
        let roles = &theme.roles;
        let owns = |paths: &[&str]| {
            paths
                .iter()
                .any(|path| config.explicit_config_owns_path(path))
        };
        let family = |role| font_family_css(typography.stack(role));
        let theme_family_active = !config.explicit_config_owns_path("fontFamily");
        // The schema's inherited 75px never constrained Mermaid's ER boxes. Only a caller
        // or source assignment requests a height floor for the native presentation.
        let min_entity_height = if config.explicit_config_owns_path("er.minEntityHeight") {
            config_f64(config, &["er", "minEntityHeight"]).filter(|value| *value >= 0.0)
        } else {
            None
        };
        let label_background = match theme.form.edge_label_bg {
            EdgeLabelBackground::Transparent => Color::TRANSPARENT,
            EdgeLabelBackground::Pill => roles.surface_node,
            EdgeLabelBackground::Auto | EdgeLabelBackground::Canvas => {
                canvas.unwrap_or_else(|| roles.canvas.first_color())
            }
        }
        .to_string();
        let (padding, spacing) = theme.form.density.scales();
        let layout_scales = [
            ("er.diagramPadding", padding),
            ("er.entityPadding", padding),
            ("er.nodeSpacing", spacing),
            ("er.rankSpacing", spacing),
        ]
        .map(|(path, scale)| {
            if config.explicit_config_owns_path(path) {
                1.0
            } else {
                scale
            }
        });
        Self {
            body_family: theme_family_active.then(|| family(typography.body_family)),
            code_family: family(typography.code_family),
            title_family: theme_family_active.then(|| family(typography.title_family)),
            font_size: (!owns(&["fontSize", "er.fontSize"])).then_some(typography.base_size_px),
            min_entity_height,
            layout_scales,
            title_weight: typography.title_weight.to_string(),
            heading_ink: roles.text_on_emphasis.to_string(),
            guide: roles.stroke_guide.to_string(),
            radius: theme.form.radius,
            border_width: theme.form.stroke_width,
            connector_width: theme.form.connector_width,
            edge_style: theme.form.edge_style,
            label_background,
            #[cfg(feature = "layout-shoal")]
            automatic_caption: TransparentCanvasCaption::for_theme(theme, canvas),
        }
    }

    pub(super) fn apply_layout(&self, settings: &mut super::ErLayoutSettings) {
        settings.code_family = Some(self.code_family.clone());
        settings.calculation_style = settings.label_style.clone();
        self.apply_entity_measurement(&mut settings.entity_measurement);
        let [_, _, node_spacing, rank_spacing] = self.layout_scales;
        settings.node_spacing *= node_spacing;
        settings.rank_spacing *= rank_spacing;
    }

    pub(super) fn apply_entity_measurement(
        &self,
        settings: &mut super::ErEntityMeasurementSettings,
    ) {
        let [diagram_padding, entity_padding, _, _] = self.layout_scales;
        settings.min_entity_height = self.min_entity_height;
        settings.diagram_padding *= diagram_padding;
        settings.entity_padding *= entity_padding;
    }
}
