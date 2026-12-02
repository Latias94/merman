use merman_theme_contract::v2::DataPalette;

use merman_render_core::mermaid_style::font_family_css;
use merman_render_core::text::TextStyle;
use merman_theme_contract::v2::{Color, FamilyTheme};

#[derive(Debug)]
pub(crate) struct MindmapNativeStyle {
    pub(crate) label: TextStyle,
    pub(crate) title: Color,
    pub(crate) data: DataPalette,
    pub(crate) node_ordinal_palette: bool,
    pub(crate) node: Color,
    pub(crate) emphasis: Color,
    pub(crate) primary: Color,
    pub(crate) on_emphasis: Color,
    pub(crate) border: Color,
    pub(crate) connector: Color,
    pub(crate) radius: f64,
    pub(crate) stroke_width: f64,
    pub(crate) connector_width: f64,
}

impl MindmapNativeStyle {
    pub(crate) fn node_ink(&self, is_root: bool, section: Option<i32>, ordinal: usize) -> Color {
        if is_root {
            self.on_emphasis
        } else {
            self.node_slot(section, ordinal)
                .map_or(self.primary, |slot| self.data.fill_ink(slot))
        }
    }

    pub(crate) fn resolve(theme: &FamilyTheme) -> Self {
        let typography = &theme.typography;
        let roles = &theme.roles;
        Self {
            label: TextStyle {
                font_family: Some(font_family_css(typography.stack(typography.body_family))),
                font_size: typography.base_size_px,
                font_weight: Some(typography.label_weight.to_string()),
                font_style: None,
            },
            title: roles.text_title,
            data: theme.data.clone(),
            node_ordinal_palette: theme.node_ordinal_palette,
            node: roles.surface_node,
            emphasis: roles.surface_emphasis,
            primary: roles.text_primary,
            on_emphasis: roles.text_on_emphasis,
            border: roles.stroke_border,
            connector: roles.stroke_connector,
            radius: theme.form.radius,
            stroke_width: theme.form.stroke_width,
            connector_width: theme.form.connector_width,
        }
    }

    pub(crate) fn node_slot(&self, section: Option<i32>, ordinal: usize) -> Option<usize> {
        if self.node_ordinal_palette {
            Some(ordinal.saturating_sub(1))
        } else {
            self.branch_slot(section)
        }
    }

    pub(crate) fn branch_slot(&self, section: Option<i32>) -> Option<usize> {
        usize::try_from(section?)
            .ok()
            .map(|section| section % self.data.fill.len())
    }
}
