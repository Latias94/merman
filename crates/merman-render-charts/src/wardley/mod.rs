//! Wardley layout, presentation binding, and SVG emission.

use merman_model::{families::wardley::WardleyDiagramModel, presentation::PresentationConfig};
use merman_render_core::{
    Result,
    text::{TextMeasurer, TextStyle},
};
use merman_theme_contract::v2::FamilyTheme;

#[cfg(feature = "native-compact")]
mod compact;
mod font_size;
mod geometry;
mod layout;
mod model;
mod svg;
mod theme;

#[cfg(test)]
mod layout_tests;

#[cfg(feature = "native-compact")]
pub use compact::with_wardley_compact_scene;
pub use layout::{
    WardleyAnnotationMeasurement, WardleyLayoutFontSizes, WardleyLayoutOverrides,
    layout_wardley_diagram_typed,
};
pub use model::{
    WardleyAnnotationLayout, WardleyAnnotationPointLayout, WardleyAnnotationsBoxLayout,
    WardleyArrowDirection, WardleyArrowLayout, WardleyAxesLayout, WardleyCircleLayout,
    WardleyDiagramLayout, WardleyDominantBaseline, WardleyFlowMarkersLayout, WardleyFontWeight,
    WardleyGridLayout, WardleyLineLayout, WardleyLinkLayout, WardleyNodeLayout,
    WardleyNodeShapeLayout, WardleyNoteLayout, WardleyPipelineBoxLayout, WardleyPipelineLinkLayout,
    WardleyPointLayout, WardleyRectLayout, WardleyRotationLayout, WardleySourceOverlayLayout,
    WardleyStageLayout, WardleyTextAnchor, WardleyTextLayout, WardleyTrendLayout,
};
pub use svg::{WardleySvgContext, render_wardley_svg, render_wardley_svg_with_measured_text};
pub use theme::WardleyStyle;

/// Binds the effective Wardley styles and prepares the matching layout for this operation.
pub fn prepare_wardley_diagram(
    model: &WardleyDiagramModel,
    diagram_title: Option<&str>,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
) -> Result<(WardleyDiagramLayout, WardleyStyle)> {
    let style = WardleyStyle::resolve(config, native);
    crate::geometry_limits::require_geometry(
        crate::geometry_limits::nonnegative_svg_number(style.paint_binding().connector_width),
        "Wardley connector stroke width",
    )?;
    let mut annotation_style = None;
    let mut measure_annotation = |text: &str, font_size, measurement| {
        let text_style = annotation_style.get_or_insert_with(|| TextStyle {
            font_family: Some(style.font_family_css().to_owned()),
            font_size,
            font_weight: style
                .native_font_weight(theme::WardleyTextRole::AnnotationBoxLine)
                .map(|weight| weight.to_string()),
            font_style: None,
        });
        match measurement {
            WardleyAnnotationMeasurement::ComputedLength => {
                measurer.measure_svg_text_computed_length_px(text, text_style)
            }
            WardleyAnnotationMeasurement::RawBboxHeight => {
                measurer.measure_svg_raw_text_bbox_height_px(text, text_style)
            }
        }
    };
    let mut layout = layout_wardley_diagram_typed(
        model,
        diagram_title,
        config,
        style.layout_overrides(),
        &mut measure_annotation,
    )?;
    if style.is_native() {
        geometry::fit_native_geometry(model, &mut layout, &style, measurer, measure_annotation)?;
    }
    Ok((layout, style))
}

#[cfg(test)]
mod test_support {
    use merman_model::{
        MermaidConfig, OperationControl,
        presentation::PresentationConfig,
        resources::{InputResourcePolicy, ResourceProfile},
    };

    pub(super) fn presentation_config(value: serde_json::Value) -> PresentationConfig {
        PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(value),
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }
}
