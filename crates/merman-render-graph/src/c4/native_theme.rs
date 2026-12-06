use merman_model::presentation::PresentationConfig;
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::{Color, EdgeLabelBackground};
use merman_theme_contract::v2::{DataPalette, Density, EdgeStyle, MarkerStyle};

use merman_render_core::mermaid_style::font_family_css;
use merman_render_core::theme_svg::marker::CanonicalMarkerSpec;
use merman_theme_contract::v2::FamilyTheme;

#[derive(Debug)]
pub struct C4NativeStyle {
    pub density: Density,
    pub radius: f64,
    pub(crate) shape_width: f64,
    pub connector_width: f64,
    pub edge_style: EdgeStyle,
    pub(crate) marker_style: MarkerStyle,
    pub(crate) title_ink: String,
    pub(crate) title_family: String,
    pub(crate) title_weight: u16,
    pub(crate) text_ink: String,
    pub(crate) node_palette: Option<DataPalette>,
    #[cfg(feature = "native-compact")]
    pub(super) flat_elevation: bool,
    #[cfg(feature = "native-compact")]
    pub(super) gradient_canvas: bool,
    #[cfg(feature = "layout-shoal")]
    pub(crate) container_background: Color,
    #[cfg(feature = "layout-shoal")]
    pub(crate) edge_label_bg: EdgeLabelBackground,
}

impl C4NativeStyle {
    #[doc(hidden)]
    pub fn relation_marker(&self) -> Option<CanonicalMarkerSpec> {
        CanonicalMarkerSpec::new(self.marker_style, 10.0, self.connector_width)
    }

    pub(super) fn resolve(theme: &FamilyTheme, title_family: String) -> Self {
        Self {
            density: theme.form.density,
            radius: theme.form.radius,
            shape_width: theme.form.stroke_width,
            connector_width: theme.form.connector_width,
            edge_style: theme.form.edge_style,
            marker_style: theme.form.marker_style,
            title_ink: theme.roles.text_title.to_string(),
            title_family,
            title_weight: theme.typography.title_weight,
            text_ink: theme.roles.text_primary.to_string(),
            node_palette: theme.node_ordinal_palette.then(|| theme.data.clone()),
            #[cfg(feature = "native-compact")]
            flat_elevation: theme.elevation == merman_theme_contract::v2::Elevation::Flat,
            #[cfg(feature = "native-compact")]
            gradient_canvas: matches!(
                theme.roles.canvas,
                merman_theme_contract::v2::Paint::LinearGradient(_)
            ),
            #[cfg(feature = "layout-shoal")]
            container_background: theme.roles.surface_container,
            #[cfg(feature = "layout-shoal")]
            edge_label_bg: theme.form.edge_label_bg,
        }
    }
}

pub(super) fn element_colors(
    name: &str,
    theme: &FamilyTheme,
    config: &PresentationConfig,
) -> super::typography::C4ElementColors {
    let slot = |kind: &str| match kind {
        "person" => Some(0),
        "system" => Some(1),
        "container" => Some(2),
        "component" => Some(3),
        _ => None,
    };
    let data_slot = slot(name.split('_').next().unwrap_or_default());
    let (fill, ink) = data_slot.map_or_else(
        || (theme.roles.surface_node, theme.roles.text_primary),
        |index| (theme.data.fill(index), theme.data.fill_ink(index)),
    );
    let color = |key| {
        let path = format!("c4.{name}_{key}_color");
        config
            .get_str(&path)
            .filter(|_| config.explicit_config_owns_path(&path))
    };
    super::typography::C4ElementColors {
        background: color("bg").map_or_else(|| fill.to_string(), str::to_owned),
        border: color("border")
            .map_or_else(|| theme.roles.stroke_border.to_string(), str::to_owned),
        text: color("font").map_or_else(|| ink.to_string(), str::to_owned),
    }
}

pub(super) fn authored_font_family(config: &PresentationConfig) -> Option<String> {
    config
        .explicit_config_owns_path("fontFamily")
        .then(|| config.get_str("fontFamily"))
        .flatten()
        .and_then(merman_render_core::config::normalized_config_font_family)
}

pub(super) fn font_stack(theme: &FamilyTheme, role: merman_theme_contract::v2::FontRole) -> String {
    font_family_css(theme.typography.stack(role))
}
