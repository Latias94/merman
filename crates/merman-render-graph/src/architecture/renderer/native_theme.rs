use merman_model::presentation::PresentationConfig;
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::{Color, EdgeLabelBackground};
use merman_theme_contract::v2::{DataPalette, EdgeStyle, Elevation, MarkerStyle};

use merman_render_core::mermaid_style::font_family_css;
use merman_render_core::text::TextStyle;
use merman_theme_contract::v2::FamilyTheme;

#[derive(Debug)]
pub struct ArchitectureNativeStyle {
    pub layout_text: TextStyle,
    pub density: merman_theme_contract::v2::Density,
    #[cfg(feature = "layout-cytoscape")]
    pub(super) layout_scales: [f64; 3],
    pub(crate) node_fill: String,
    pub(crate) group_fill: String,
    pub(crate) node_stroke: String,
    pub(crate) node_palette: Option<DataPalette>,
    pub(crate) text_ink: String,
    pub(crate) icon_ink: String,
    pub(crate) title_family: String,
    pub(crate) title_weight: u16,
    pub(crate) title_ink: String,
    pub(crate) stroke_width: f64,
    pub radius: f64,
    pub group_radius: f64,
    pub(crate) elevation: Elevation,
    pub(crate) edge_style: EdgeStyle,
    pub marker_style: MarkerStyle,
    #[cfg(feature = "layout-shoal")]
    pub(crate) edge_label_bg: EdgeLabelBackground,
    #[cfg(feature = "layout-shoal")]
    pub(crate) edge_label_fill: Color,
}

impl ArchitectureNativeStyle {
    pub fn edge_style(&self) -> EdgeStyle {
        self.edge_style
    }

    #[cfg(feature = "layout-shoal")]
    #[doc(hidden)]
    pub fn service_horizontal_ink(&self, icon: f64) -> [f64; 2] {
        let card = kurbo::Rect::new(0.0, 0.0, icon, icon);
        let depth = merman_render_core::theme_svg::elevation::bounds(&self.elevation, card);
        let stroke = self.stroke_width / 2.0;
        [depth.x0.min(-stroke), depth.x1.max(icon + stroke)]
    }

    pub(super) fn resolve(theme: &FamilyTheme, config: &PresentationConfig) -> Self {
        let typography = &theme.typography;
        let roles = &theme.roles;
        let authored_font = authored(config, &["fontFamily"])
            .and_then(merman_render_core::config::normalized_config_font_family);
        let title_family = authored_font
            .clone()
            .unwrap_or_else(|| font_family_css(typography.stack(typography.title_family)));
        let body_family = authored_font
            .unwrap_or_else(|| font_family_css(typography.stack(typography.body_family)));
        let size = config
            .explicit_config_owns_path("architecture.fontSize")
            .then(|| merman_render_core::config::config_f64(config, &["architecture", "fontSize"]))
            .flatten()
            .filter(|size| size.is_finite())
            .map_or(typography.base_size_px, |size| size.max(1.0));
        #[cfg(feature = "layout-cytoscape")]
        let layout_scales = {
            let (padding, spacing) = theme.form.density.scales();
            [
                ("architecture.padding", padding),
                ("architecture.nodeSeparation", spacing),
                ("architecture.idealEdgeLengthMultiplier", spacing),
            ]
            .map(|(path, scale)| {
                if config.explicit_config_owns_path(path) {
                    1.0
                } else {
                    scale
                }
            })
        };
        Self {
            layout_text: TextStyle {
                font_family: Some(body_family),
                font_size: size,
                ..TextStyle::default()
            },
            density: theme.form.density,
            #[cfg(feature = "layout-cytoscape")]
            layout_scales,
            node_fill: roles.surface_node.to_string(),
            group_fill: roles.surface_container.to_string(),
            node_stroke: roles.stroke_border.to_string(),
            node_palette: theme.node_ordinal_palette.then(|| theme.data.clone()),
            text_ink: roles.text_primary.to_string(),
            icon_ink: roles.text_title.to_string(),
            title_family,
            title_weight: typography.title_weight,
            title_ink: roles.text_title.to_string(),
            stroke_width: theme.form.stroke_width,
            radius: theme.form.radius,
            group_radius: theme.form.container_radius,
            elevation: theme.elevation.clone(),
            edge_style: theme.form.edge_style,
            marker_style: theme.form.marker_style,
            #[cfg(feature = "layout-shoal")]
            edge_label_bg: theme.form.edge_label_bg,
            #[cfg(feature = "layout-shoal")]
            edge_label_fill: match theme.form.edge_label_bg {
                EdgeLabelBackground::Auto | EdgeLabelBackground::Canvas => {
                    roles.canvas.first_color()
                }
                EdgeLabelBackground::Pill => roles.surface_node,
                EdgeLabelBackground::Transparent => Color::TRANSPARENT,
            },
        }
    }
}

pub(super) fn authored<'a>(config: &'a PresentationConfig, paths: &[&str]) -> Option<&'a str> {
    paths
        .iter()
        .filter(|path| config.explicit_config_owns_path(path))
        .find_map(|path| config.get_str(path))
}
