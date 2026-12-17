use merman_theme_contract::v2::{DataPalette, EdgeLabelBackground, Elevation, Form};

use merman_render_core::config::{HtmlLabelsPolicy, ResolvedRootConfig};
use merman_render_core::mermaid_style::font_family_css;
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::edge_label_background::TransparentCanvasCaption;
use merman_theme_contract::v2::{Color, FamilyTheme};

use super::BlockCssThemeBinding;

#[derive(Debug)]
pub struct BlockNativeStyle {
    pub form: Form,
    pub(crate) elevation: Elevation,
    pub(crate) node_palette: Option<DataPalette>,
    #[cfg(feature = "layout-shoal")]
    pub(crate) canvas_caption: Option<TransparentCanvasCaption>,
}

impl BlockNativeStyle {
    pub(super) fn resolve(
        theme: &FamilyTheme,
        background: Option<Color>,
        root: &ResolvedRootConfig,
    ) -> (Self, BlockCssThemeBinding) {
        let roles = &theme.roles;
        let canvas = background.unwrap_or_else(|| roles.canvas.first_color());
        let typography = &theme.typography;
        let text_color = roles.text_primary.to_string();
        let border = roles.stroke_border.to_string();
        let connector = roles.stroke_connector.to_string();
        let edge_label_background = match theme.form.edge_label_bg {
            EdgeLabelBackground::Auto | EdgeLabelBackground::Canvas => canvas,
            EdgeLabelBackground::Pill => roles.surface_container,
            EdgeLabelBackground::Transparent => Color::TRANSPARENT,
        }
        .to_string();
        (
            Self {
                form: theme.form,
                elevation: theme.elevation.clone(),
                node_palette: theme.node_ordinal_palette.then(|| theme.data.clone()),
                #[cfg(feature = "layout-shoal")]
                canvas_caption: TransparentCanvasCaption::for_theme(theme, background),
            },
            BlockCssThemeBinding {
                class_definitions: Default::default(),
                look_defs: None,
                node_text_color: text_color.clone(),
                text_color,
                title_color: roles.text_title.to_string(),
                main_bkg: roles.surface_node.to_string(),
                node_border: border.clone(),
                line_color: connector.clone(),
                arrowhead_color: connector,
                stroke_width: theme.form.stroke_width.to_string(),
                edge_label_background,
                cluster_bkg: roles.surface_container.to_string(),
                cluster_border: border,
                html_labels: root.html_labels_with(HtmlLabelsPolicy::Effective),
                palette_look: String::new(),
                palette: Vec::new(),
                root_font_family: font_family_css(typography.stack(typography.body_family)),
                edge_stroke_width_px: Some(theme.form.connector_width),
                look: root.look().serialized().to_owned(),
                #[cfg(feature = "rough-svg")]
                hand_drawn_seed: root.hand_drawn_seed_with(
                    merman_render_core::config::HandDrawnSeedPolicy::JsonNumber,
                ),
            },
        )
    }
}
