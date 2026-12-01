use merman_model::{families::journey::JourneyTask, presentation::PresentationConfig};

use merman_render_core::config::{
    config_font_family_css, config_theme_font_size_css_or_root_number_px_opt,
};
use merman_render_core::mermaid_style::font_family_css;
use merman_render_core::svg_css::PreparedCommonCss;
use merman_render_core::text::{TextMeasurer, TextStyle, wrap_text_lines_measurer};
use merman_theme_contract::v2::FamilyTheme;

use super::config::{JourneyConfigView, JourneyLayoutSettings, JourneyRenderSettings};
use super::{
    JOURNEY_LEGEND_CIRCLE_R_PX, JourneyCssBinding, JourneyNativeStyle, JourneyTextPlacement,
};

#[derive(Debug)]
enum JourneyAppearance {
    Mermaid(JourneyCssBinding),
    Native(JourneyNativeStyle),
}

#[derive(Debug)]
pub(super) struct JourneyNativeText {
    pub(super) section_lines: Vec<Vec<String>>,
    pub(super) tasks: Vec<JourneyTaskText>,
    pub(super) section_height: f64,
    pub(super) task_height: f64,
}

#[derive(Debug)]
pub(super) struct JourneyTaskText {
    pub(super) lines: Vec<String>,
    pub(super) top_inset: f64,
}

/// Resolved Journey layout and SVG presentation.
#[derive(Debug)]
pub struct JourneyStyle {
    appearance: JourneyAppearance,
    common_css: PreparedCommonCss,
    layout_settings: JourneyLayoutSettings,
    render_settings: JourneyRenderSettings,
    font_size_px: f64,
    native_text: Option<JourneyNativeText>,
}

impl JourneyStyle {
    #[doc(hidden)]
    pub fn with_export_backdrop(
        mut self,
        canvas: Option<merman_theme_contract::v2::Color>,
        export_backdrop: Option<merman_theme_contract::v2::Color>,
    ) -> Self {
        if let JourneyAppearance::Native(native) = &mut self.appearance {
            native.apply_export_backdrop(canvas, export_backdrop);
        }
        self
    }

    pub(crate) fn resolve(config: &PresentationConfig, native: Option<&FamilyTheme>) -> Self {
        match native {
            Some(theme) => Self::resolve_native(config, theme),
            None => Self::resolve_mermaid(config),
        }
    }

    fn resolve_mermaid(config: &PresentationConfig) -> Self {
        let config_view = JourneyConfigView::new(config);
        let font_size_px = config_theme_font_size_css_or_root_number_px_opt(config)
            .filter(|size| *size >= 0.0)
            .unwrap_or(16.0)
            .max(0.0);
        Self {
            appearance: JourneyAppearance::Mermaid(JourneyCssBinding::new(config)),
            common_css: PreparedCommonCss::with_resolved_typography(
                config,
                config_font_family_css(config),
                format!("{font_size_px}px"),
            ),
            layout_settings: config_view.layout_settings(None),
            render_settings: config_view.render_settings(),
            font_size_px,
            native_text: None,
        }
    }

    fn resolve_native(config: &PresentationConfig, theme: &FamilyTheme) -> Self {
        let config_view = JourneyConfigView::new(config);
        let typography = &theme.typography;
        let family = font_family_css(typography.stack(typography.body_family));
        let font_size_px = typography.base_size_px;
        let native = JourneyNativeStyle::new(theme, config);
        let layout_settings = config_view.layout_settings(Some(&native));
        let render_settings = config_view.native_render_settings(
            theme,
            &family,
            font_size_px,
            config.explicit_config_owns_path("journey.textPlacement"),
        );
        let common_css = PreparedCommonCss::with_resolved_typography(
            config,
            family,
            format!("{font_size_px}px"),
        )
        .with_text_color(&native.text);
        Self {
            appearance: JourneyAppearance::Native(native),
            common_css,
            layout_settings,
            render_settings,
            font_size_px,
            native_text: None,
        }
    }

    pub(super) fn prepare_native_text(
        &mut self,
        tasks: &[JourneyTask],
        measurer: &dyn TextMeasurer,
    ) {
        if self.native().is_none()
            || self.render_settings.text_placement == JourneyTextPlacement::Old
        {
            return;
        }
        let layout = &self.layout_settings;
        let style = &self.render_settings.task_text_style;
        let padding = 2.0 * layout.box_text_margin;
        let wrap = |text: &str, width: f64| {
            wrap_text_lines_measurer(text, measurer, style, Some((width - padding).max(1.0)))
        };
        let caption_height = |lines: &[String]| {
            let line_height = lines.iter().fold(style.font_size, |height, line| {
                height.max(measurer.measure_svg_raw_text_bbox_height_px(line, style))
            });
            let rows = style.font_size * lines.len().saturating_sub(1) as f64;
            line_height + rows + padding
        };
        let task_texts: Vec<_> = tasks
            .iter()
            .map(|task| {
                let lines = wrap(&task.task, layout.cell_width);
                let top_inset = if lines.len() > 1 && !task.people.is_empty() {
                    // Include the circle's half stroke and a gap above the caption.
                    JOURNEY_LEGEND_CIRCLE_R_PX + 0.5 + 3.0
                } else {
                    0.0
                };
                JourneyTaskText { lines, top_inset }
            })
            .collect();
        let section_lines: Vec<_> = tasks
            .chunk_by(|a, b| a.section == b.section)
            .enumerate()
            .filter(|(index, section)| *index != 0 || !section[0].section.is_empty())
            .map(|(_, section)| wrap(&section[0].section, layout.section_width(section.len())))
            .collect();
        self.native_text = Some(JourneyNativeText {
            section_height: section_lines
                .iter()
                .map(|lines| caption_height(lines))
                .fold(layout.cell_height, f64::max),
            task_height: task_texts
                .iter()
                .map(|text| caption_height(&text.lines) + text.top_inset)
                .fold(layout.cell_height, f64::max),
            section_lines,
            tasks: task_texts,
        });
    }

    pub(super) fn native_text(&self) -> Option<&JourneyNativeText> {
        self.native_text.as_ref()
    }

    pub(crate) fn native(&self) -> Option<&JourneyNativeStyle> {
        match &self.appearance {
            JourneyAppearance::Native(native) => Some(native),
            JourneyAppearance::Mermaid(_) => None,
        }
    }

    pub(super) fn native_title_style(&self) -> Option<TextStyle> {
        let native = self.native()?;
        let render = &self.render_settings;
        let size = merman_render_core::mermaid_style::resolve_mermaid_font_size_px(
            &render.title_font_size,
            merman_render_core::mermaid_style::CssFontSizeContext::uniform(self.font_size_px),
        )
        .unwrap_or(self.font_size_px * 1.9375);
        Some(TextStyle {
            font_family: Some(render.title_font_family.clone()),
            font_size: size,
            font_weight: Some(native.title_weight.to_string()),
            font_style: None,
        })
    }

    pub(crate) fn css_binding(&self) -> Option<&JourneyCssBinding> {
        match &self.appearance {
            JourneyAppearance::Mermaid(css) => Some(css),
            JourneyAppearance::Native(_) => None,
        }
    }

    pub(crate) const fn common_css(&self) -> &PreparedCommonCss {
        &self.common_css
    }

    pub(super) const fn layout_settings(&self) -> &JourneyLayoutSettings {
        &self.layout_settings
    }

    pub(crate) const fn render_settings(&self) -> &JourneyRenderSettings {
        &self.render_settings
    }

    pub(crate) fn text_color(&self) -> &str {
        match &self.appearance {
            JourneyAppearance::Mermaid(css) => &css.text_color,
            JourneyAppearance::Native(native) => &native.text,
        }
    }

    pub(super) fn legend_text_style(&self) -> TextStyle {
        TextStyle {
            font_family: Some(self.common_css.font_family().to_owned()),
            font_size: self.font_size_px,
            font_weight: self.native().map(|style| style.label_weight.to_string()),
            font_style: None,
        }
    }
}
