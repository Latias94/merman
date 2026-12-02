use std::borrow::Cow;

use merman_model::presentation::PresentationConfig;

use merman_render_core::text::TextStyle;

use super::{MindmapCssBinding, MindmapNativeStyle, MindmapNodeModel, mindmap_node_is_root};

#[derive(Debug)]
pub(crate) enum MindmapAppearance {
    Mermaid(Box<MindmapCssBinding>),
    Native(MindmapNativeStyle),
}

impl MindmapAppearance {
    pub(crate) fn text_style(&self) -> &TextStyle {
        match self {
            Self::Mermaid(binding) => &binding.label_style,
            Self::Native(style) => &style.label,
        }
    }

    pub(crate) fn html_label_ink(&self, node: &MindmapNodeModel, ordinal: usize) -> Cow<'_, str> {
        let is_root = mindmap_node_is_root(node);
        let ink = match self {
            Self::Native(style) => {
                return Cow::Owned(style.node_ink(is_root, node.section, ordinal).to_string());
            }
            Self::Mermaid(binding) => {
                let neo = binding.model_look(&node.look) == "neo";
                if !neo
                    && node.icon.is_some()
                    && let Some(ink) = binding.label_text.as_deref()
                {
                    ink
                } else if is_root {
                    binding.root_html_label_ink(neo)
                } else {
                    let slot = node
                        .section
                        .and_then(|section| usize::try_from(i64::from(section) + 1).ok())
                        .filter(|&slot| slot < binding.sections.len());
                    slot.map_or("#333", |slot| binding.branch_label_ink(slot, neo))
                }
            }
        };
        Cow::Borrowed(ink)
    }
}

const MINDMAP_THEME_COLOR_LIMIT_DEFAULT: usize = 12;

pub(super) fn mindmap_color_scale_css(config: &PresentationConfig, slot: usize) -> String {
    config
        .get_str(&format!("themeVariables.cScale{slot}"))
        .map(str::to_string)
        .unwrap_or_else(|| {
            merman_render_core::svg_css::default_c_scale(slot % MINDMAP_THEME_COLOR_LIMIT_DEFAULT)
                .to_owned()
        })
}

pub(super) fn mindmap_theme_color_limit(config: &PresentationConfig) -> usize {
    merman_render_core::config::config_f64(
        config.as_value(),
        &["themeVariables", "THEME_COLOR_LIMIT"],
    )
    .map(|value| value.round() as i64)
    .filter(|value| *value > 0)
    .unwrap_or(MINDMAP_THEME_COLOR_LIMIT_DEFAULT as i64)
    .clamp(1, 64) as usize
}
