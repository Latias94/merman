use merman_model::presentation::PresentationConfig;

use merman_render_core::{
    config::{FontFamilyPolicy, ResolvedRootConfig},
    mermaid_style::font_family_css,
};
use merman_theme_contract::v2::FamilyTheme;

use super::config::{PacketBitOrder, PacketConfigView, PacketStyleSettings};

/// Presentation settings bound before emitting Packet SVG.
#[derive(Debug)]
pub struct PacketStyle {
    pub(super) css_binding: PacketStyleSettings,
    pub(super) bit_order: PacketBitOrder,
    use_max_width: bool,
    pub(super) font_family_css: Box<str>,
    pub(super) root_font_size_px: f64,
    pub(super) native_typography: Option<Box<PacketNativeTypography>>,
}

#[derive(Debug)]
pub(super) struct PacketNativeTypography {
    pub(super) byte_font_family: Option<String>,
    pub(super) title_font_family: Option<String>,
    pub(super) label_weight: u16,
    pub(super) title_weight: u16,
    pub(super) text_color: String,
    pub(super) line_color: String,
    pub(super) error_bkg: String,
    pub(super) error_text: String,
}

impl PacketStyle {
    fn from_config(root: &ResolvedRootConfig, packet: &PacketConfigView<'_>) -> Self {
        Self {
            css_binding: packet.style_settings(),
            bit_order: packet.bit_order(),
            use_max_width: packet.use_max_width(),
            font_family_css: root.font_family_css(FontFamilyPolicy::ThemeThenRoot).into(),
            root_font_size_px: root.theme_css_or_root_number_font_size_px_or(16.0),
            native_typography: None,
        }
    }

    pub fn resolve(native: Option<&FamilyTheme>, config: &PresentationConfig) -> Self {
        let root = ResolvedRootConfig::from_presentation(config);
        let packet = PacketConfigView::new(config);
        let mut plan = Self::from_config(&root, &packet);
        let Some(theme) = native else { return plan };
        let roles = &theme.roles;
        let css = &mut plan.css_binding;
        css.block_fill_color = roles.surface_node.to_string().into();
        css.block_stroke_color = roles.stroke_border.to_string().into();
        css.start_byte_color = roles.text_muted.to_string().into();
        css.end_byte_color = roles.text_muted.to_string().into();
        css.label_color = roles.text_primary.to_string().into();
        css.title_color = roles.text_title.to_string().into();

        let typography = &theme.typography;
        let base_size = typography.base_size_px;
        css.byte_font_size = format!("{:.3}px", base_size * 10.0 / 14.0).into();
        css.label_font_size = format!("{:.3}px", base_size * 12.0 / 14.0).into();
        css.title_font_size = format!("{base_size:.3}px").into();
        css.block_stroke_width = theme.form.stroke_width.to_string().into();
        plan.root_font_size_px = root
            .theme_css_or_root_number_font_size_px()
            .filter(|(_, path)| match *path {
                "themeVariables.fontSize" => root.explicit().theme_font_size(),
                "fontSize" => root.explicit().root_font_size(),
                _ => false,
            })
            .map_or(base_size, |(size, _)| size);
        let explicit_font = root.owned_root_font_family();
        let has_explicit_font = explicit_font.is_some();
        plan.font_family_css = explicit_font
            .map_or_else(
                || font_family_css(typography.stack(typography.body_family)),
                str::to_owned,
            )
            .into_boxed_str();
        plan.native_typography = Some(Box::new(PacketNativeTypography {
            byte_font_family: (!has_explicit_font)
                .then(|| font_family_css(typography.stack(typography.code_family))),
            title_font_family: (!has_explicit_font)
                .then(|| font_family_css(typography.stack(typography.title_family))),
            label_weight: typography.label_weight,
            title_weight: typography.title_weight,
            text_color: roles.text_primary.to_string(),
            line_color: roles.stroke_connector.to_string(),
            error_bkg: roles.status_danger.to_string(),
            error_text: roles.text_callout.to_string(),
        }));
        plan
    }

    pub const fn use_max_width(&self) -> bool {
        self.use_max_width
    }
}
