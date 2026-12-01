use merman_model::families::gantt::GanttDiagramRenderModel;
use merman_model::presentation::PresentationConfig;
use merman_model::{OperationControl, OperationControlResult, OperationPhase};

use merman_render_core::{
    Result,
    config::ConfigLookup,
    resources::OperationWorkMeter,
    text::{TextMeasurer, TextStyle},
};
use merman_theme_contract::v2::{Color, FamilyTheme};

use super::{GanttAxisTickLayout, GanttNativeStyle};

mod css_binding;
mod font_size;
pub(crate) use css_binding::GanttCssBinding;

/// Reports a consumed Gantt font size that the host cannot resolve for native output.
pub fn unsupported_native_font_size(
    model: &GanttDiagramRenderModel,
    config: &PresentationConfig,
    control: &OperationControl,
) -> OperationControlResult<Option<String>> {
    control.checkpoint()?;
    if model.tasks.is_empty() {
        return Ok(None);
    }
    // Admission shares both the emitted root size and the exact attribute resolver with layout.
    let css = GanttCssBinding::new(config, "");
    control.checkpoint()?;
    if css.section_font_size.used_px().is_some() {
        return Ok(None);
    }
    let compact =
        model.display_mode == "compact" || config.get_str("gantt.displayMode") == Some("compact");
    for task in &model.tasks {
        control.checkpoint()?;
        if !task.vert {
            let section = if compact {
                &task.section
            } else {
                &task.task_type
            };
            let text =
                merman_render_core::text::line_break::mermaid_html_breaks_to_newlines(section);
            if native_text_is_nonempty(&text, control)? {
                return Ok(Some(
                    "gantt.sectionFontSize (unresolved CSS value)".to_owned(),
                ));
            }
        }
    }
    control.checkpoint()?;
    Ok(None)
}

fn native_text_is_nonempty(text: &str, control: &OperationControl) -> OperationControlResult<bool> {
    let mut next_checkpoint = 0;
    for (offset, character) in text.char_indices() {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset.saturating_add(1024);
        }
        if !character.is_whitespace() {
            return Ok(true);
        }
    }
    control.checkpoint()?;
    Ok(false)
}

/// Resolved Gantt layout typography and SVG presentation.
#[derive(Debug)]
pub struct GanttStyle {
    css: GanttCssBinding,
    native: Option<GanttNativeStyle>,
    canvas: Option<Color>,
    export_backdrop: Option<Color>,
    axis_label_visibility: Vec<bool>,
}

impl GanttStyle {
    pub(crate) fn resolve(config: &PresentationConfig, native: Option<&FamilyTheme>) -> Self {
        match native {
            Some(theme) => {
                let (native, css) = GanttCssBinding::for_native(theme, config);
                Self {
                    css,
                    native: Some(native),
                    canvas: None,
                    export_backdrop: None,
                    axis_label_visibility: Vec::new(),
                }
            }
            None => Self {
                css: GanttCssBinding::new(config, &gantt_config_font_family_css(config)),
                native: None,
                canvas: None,
                export_backdrop: None,
                axis_label_visibility: Vec::new(),
            },
        }
    }

    pub(super) fn fit_axis_labels(
        &mut self,
        ticks: &[GanttAxisTickLayout],
        measurer: &dyn TextMeasurer,
        work_meter: &OperationWorkMeter,
    ) -> Result<()> {
        let Some(native) = self.native().filter(|_| ticks.len() > 1) else {
            return Ok(());
        };
        let style = TextStyle {
            font_family: Some(self.font_family_css().to_owned()),
            font_size: native.tick_size,
            font_weight: Some(native.label_weight.clone()),
            font_style: None,
        };
        let gap = style.font_size / 4.0;
        let mut next_left = f64::NEG_INFINITY;
        work_meter.charge(ticks.len())?;
        let mut visibility = vec![true; ticks.len()];
        for (visible, tick) in visibility.iter_mut().zip(ticks) {
            if tick.label.is_empty() {
                continue;
            }
            if tick.x < next_left {
                *visible = false;
                continue;
            }

            work_meter.charge(tick.label.len())?;
            let (left, right) =
                measurer.measure_svg_text_bbox_x_with_ascii_overhang(&tick.label, &style);
            *visible = tick.x - left.max(0.0) >= next_left;
            if *visible {
                next_left = tick.x + right.max(0.0) + gap;
            }
        }
        work_meter.checkpoint(OperationPhase::Layout)?;
        self.axis_label_visibility = visibility;
        Ok(())
    }

    pub(super) fn axis_label_visibility(&self) -> &[bool] {
        &self.axis_label_visibility
    }

    #[doc(hidden)]
    pub fn with_canvas_background(mut self, canvas: Option<Color>) -> Self {
        self.canvas = canvas;
        self
    }

    #[doc(hidden)]
    pub fn with_export_backdrop(mut self, export_backdrop: Option<Color>) -> Self {
        self.export_backdrop = export_backdrop;
        self
    }

    pub(super) fn canvas_background(&self) -> Option<Color> {
        self.canvas
    }

    pub(super) fn export_backdrop(&self) -> Option<Color> {
        self.export_backdrop
    }

    pub(crate) fn native(&self) -> Option<&GanttNativeStyle> {
        self.native.as_ref()
    }

    pub(crate) const fn css_binding(&self) -> &GanttCssBinding {
        &self.css
    }

    pub(crate) fn font_family_css(&self) -> &str {
        self.css.common.font_family()
    }

    pub(super) fn radius_px(&self) -> f64 {
        self.native().map_or(3.0, |style| style.bar_radius)
    }
}

fn gantt_config_font_family_css(config: &dyn ConfigLookup) -> String {
    let value = config
        .get("gantt")
        .and_then(|gantt| gantt.get("fontFamily"))
        .and_then(serde_json::Value::as_str)
        .and_then(merman_render_core::config::normalized_config_font_family);
    value.unwrap_or_else(|| {
        merman_render_core::config::ResolvedRootConfig::from_config(config)
            .font_family_css(merman_render_core::config::FontFamilyPolicy::ThemeThenRoot)
            .to_owned()
    })
}
