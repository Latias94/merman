use merman_model::{
    families::quadrant_chart::QuadrantChartDiagramModel, presentation::PresentationConfig,
};
use merman_render_core::{
    config::{FontFamilyPolicy, ResolvedRootConfig},
    number_format::canonicalize_number,
    resources::{OperationWorkError, OperationWorkMeter},
    svg_css::PreparedCommonCss,
    text::{TextMeasurer, TextStyle},
};
use merman_theme_contract::v2::FamilyTheme;

use super::{
    QuadrantChartCssBinding, QuadrantChartDiagramLayout, QuadrantChartLayoutSettings,
    layout::layout_quadrantchart_diagram_measured, native_theme::QuadrantNativeStyle,
};

/// Resolves point and typography roles before laying out the semantic chart.
pub fn prepare_quadrantchart_diagram(
    model: &QuadrantChartDiagramModel,
    diagram_title: Option<&str>,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    work_meter: &OperationWorkMeter,
) -> merman_render_core::Result<(QuadrantChartDiagramLayout, QuadrantChartPointThemePlan)> {
    prepare_quadrantchart_diagram_with_measurer(
        model,
        diagram_title,
        config,
        native,
        work_meter,
        None,
    )
}

/// Uses the operation's host measurement route when the host owns layout typography.
pub fn prepare_quadrantchart_diagram_with_measurer(
    model: &QuadrantChartDiagramModel,
    diagram_title: Option<&str>,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    work_meter: &OperationWorkMeter,
    measurer: Option<&dyn TextMeasurer>,
) -> merman_render_core::Result<(QuadrantChartDiagramLayout, QuadrantChartPointThemePlan)> {
    let point_theme = QuadrantChartPointThemePlan::resolve(native, config, model, work_meter)?;
    let mut settings = QuadrantChartLayoutSettings::from_effective_config(config);
    point_theme.apply_native_layout(&mut settings);
    let measure = measurer.map(|measurer| {
        let theme = &point_theme;
        move |text: &str, size: f64, title: bool| {
            let style = theme.text_style(size, title);
            let metrics = measurer.measure(text, &style);
            (metrics.width, metrics.height)
        }
    });
    let layout = layout_quadrantchart_diagram_measured(
        model,
        diagram_title,
        &settings,
        &point_theme.css,
        point_theme.native_point_inks(),
        measure
            .as_ref()
            .map(|measure| measure as &dyn Fn(&str, f64, bool) -> (f64, f64)),
    )?;
    work_meter.checkpoint(merman_model::OperationPhase::Layout)?;
    Ok((layout, point_theme))
}

/// Presentation bound to the prepared point order.
#[derive(Debug)]
pub struct QuadrantChartPointThemePlan {
    css: QuadrantChartCssBinding,
    native: Option<QuadrantNativeStyle>,
    common_css: PreparedCommonCss,
    point_count: usize,
}

impl QuadrantChartPointThemePlan {
    fn resolve(
        theme: Option<&FamilyTheme>,
        config: &PresentationConfig,
        model: &QuadrantChartDiagramModel,
        work_meter: &OperationWorkMeter,
    ) -> Result<Self, OperationWorkError> {
        let point_count = model.points.len();
        work_meter.charge(point_count)?;
        let root = ResolvedRootConfig::from_presentation(config);
        let mut css = QuadrantChartCssBinding::resolve(config);
        let native = theme.map(|theme| QuadrantNativeStyle::bind(theme, config, &mut css));
        let common_css = if let Some(style) = &native {
            let family = style.body_family.clone().unwrap_or_else(|| {
                root.font_family_css(FontFamilyPolicy::ThemeThenRoot)
                    .to_owned()
            });
            let size = style.base_size.unwrap_or_else(|| {
                canonicalize_number(root.theme_css_or_root_number_font_size_px_or(16.0))
            });
            PreparedCommonCss::with_resolved_typography(config, family, format!("{size}px"))
        } else {
            PreparedCommonCss::new(config, None)
        };
        Ok(Self {
            css,
            native,
            common_css,
            point_count,
        })
    }

    fn apply_native_layout(&self, cfg: &mut QuadrantChartLayoutSettings) {
        if let Some(style) = &self.native {
            style.apply_layout(cfg);
        }
    }

    pub(super) fn text_style(&self, size: f64, title: bool) -> TextStyle {
        let (family, weight) = match self.native_title_style() {
            Some((family, title_weight, _)) if title => (family, Some(title_weight)),
            Some((_, _, label_weight)) => (self.common_css.font_family(), Some(label_weight)),
            None => (self.common_css.font_family(), None),
        };
        TextStyle {
            font_family: Some(family.to_owned()),
            font_size: size,
            font_weight: weight.map(|weight| weight.to_string()),
            font_style: None,
        }
    }

    pub(super) fn native_title_style(&self) -> Option<(&str, u16, u16)> {
        let native = self.native.as_ref()?;
        Some((
            native
                .title_family
                .as_deref()
                .unwrap_or_else(|| self.common_css.font_family()),
            native.title_weight,
            native.label_weight,
        ))
    }

    fn native_point_inks(&self) -> Option<&[String]> {
        self.native.as_ref().map(|style| style.points.as_ref())
    }

    pub(super) fn common_css(&self) -> &PreparedCommonCss {
        &self.common_css
    }

    pub(super) fn point_count(&self) -> usize {
        self.point_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quadrantchart::layout_quadrantchart_diagram_typed;
    use merman_render_core::Error;
    use serde_json::json;

    fn point_model() -> QuadrantChartDiagramModel {
        serde_json::from_value(json!({
            "title": null, "accTitle": null, "accDescr": null,
            "quadrants": {
                "quadrant1Text": "", "quadrant2Text": "",
                "quadrant3Text": "", "quadrant4Text": ""
            },
            "axes": {
                "xAxisLeftText": "", "xAxisRightText": "",
                "yAxisBottomText": "", "yAxisTopText": ""
            },
            "points": [
                {
                    "text": "source", "x": 0.25, "y": 0.25,
                    "styles": { "color": "var(--source)", "radius": 5 }
                },
                {
                    "text": "class", "x": 0.75, "y": 0.75,
                    "className": "custom", "styles": {}
                }
            ],
            "classes": { "custom": { "color": "#abcdef", "radius": 7 } }
        }))
        .unwrap()
    }

    #[test]
    fn point_layout_keeps_source_and_class_values() {
        let model = point_model();
        let config = PresentationConfig::empty_object();
        let work_meter = OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let (layout, plan) =
            prepare_quadrantchart_diagram(&model, None, &config, None, &work_meter).unwrap();

        assert_eq!(plan.point_count(), 2);
        assert_eq!(layout.points[0].radius, 5.0);
        assert_eq!(layout.points[0].fill, "var(--source)");
        assert_eq!(layout.points[1].radius, 7.0);
        assert_eq!(layout.points[1].fill, "#abcdef");
        assert_eq!(plan.point_count(), layout.points.len());
    }

    #[test]
    fn quadrant_rejects_negative_dimensions_and_padding() {
        let model = point_model();
        let theme = QuadrantChartCssBinding::resolve(&json!({}));
        for field in [
            "chartWidth",
            "chartHeight",
            "xAxisLabelPadding",
            "yAxisLabelPadding",
            "quadrantPadding",
        ] {
            let config = json!({"quadrantChart": {(field): -1e308}});
            let settings = QuadrantChartLayoutSettings::from_effective_config(&config);
            let result = layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None);
            assert!(
                matches!(result, Err(Error::InvalidModel { message }) if message.contains(field))
            );
        }
    }

    #[test]
    fn quadrant_rejects_invalid_point_and_class_radii() {
        let config = PresentationConfig::empty_object();
        let meter = OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        for radius in [-10.0, f64::NAN, 1e308] {
            for from_class in [false, true] {
                let mut model = point_model();
                if from_class {
                    model.classes.get_mut("custom").unwrap().radius = Some(radius);
                } else {
                    model.points[0].styles.radius = Some(radius);
                }
                let result = prepare_quadrantchart_diagram(&model, None, &config, None, &meter);
                assert!(
                    matches!(result, Err(Error::InvalidModel { message }) if message.contains("point radius"))
                );
            }
        }
    }
}
