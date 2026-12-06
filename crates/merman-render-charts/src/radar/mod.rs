//! Radar layout, presentation bindings, and SVG emission.

use merman_model::{
    ManagedJson, families::radar::RadarDiagramModel, json::clone_value_nonrecursive,
    presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    resources::OperationWorkMeter,
    text::{DeterministicTextMeasurer, TextMeasurer},
};
use merman_theme_contract::v2::FamilyTheme;
use serde_json::Value;

#[cfg(feature = "native-compact")]
mod compact;
mod config;
mod css_binding;
mod layout;
mod model;
mod native_theme;
mod point_list;
mod svg;
mod theme;

#[cfg(feature = "native-compact")]
pub use compact::with_radar_compact_scene;
pub use layout::layout_radar_diagram_typed_with_work_meter;
pub use model::{
    RadarAxisLayout, RadarCurveLayout, RadarDiagramLayout, RadarGraticuleShapeLayout,
    RadarLegendItemLayout,
};
pub use svg::{RadarSvgContext, render_radar_svg};
pub use theme::RadarStyle;

/// Prepares the chart layout and SVG appearance with the same operation meter.
///
/// `fallback_c_scale` is the renderer's shared Mermaid palette.
pub fn prepare_radar_diagram(
    model: &RadarDiagramModel,
    config: &PresentationConfig,
    native_theme: Option<&FamilyTheme>,
    fallback_c_scale: &[&str; 12],
    work_meter: &OperationWorkMeter,
) -> Result<(RadarDiagramLayout, RadarStyle)> {
    prepare_radar_diagram_with_text_measurer(
        model,
        config,
        native_theme,
        fallback_c_scale,
        &DeterministicTextMeasurer::default(),
        work_meter,
    )
}

#[doc(hidden)]
pub fn prepare_radar_diagram_with_text_measurer(
    model: &RadarDiagramModel,
    config: &PresentationConfig,
    native_theme: Option<&FamilyTheme>,
    fallback_c_scale: &[&str; 12],
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<(RadarDiagramLayout, RadarStyle)> {
    prepare_radar_with_style(model, config, measurer, work_meter, || {
        RadarStyle::resolve(native_theme, config, model, fallback_c_scale)
    })
}

fn prepare_radar_with_style(
    model: &RadarDiagramModel,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
    resolve_style: impl FnOnce() -> RadarStyle,
) -> Result<(RadarDiagramLayout, RadarStyle)> {
    let layout_config = ManagedJson::from_value(Value::Object(
        config
            .get("radar")
            .into_iter()
            .map(|section| ("radar".to_owned(), clone_value_nonrecursive(section)))
            .collect(),
    ));
    let mut layout = layout::layout_radar_geometry(model, layout_config.as_value(), work_meter)?;
    let style = resolve_style();
    layout::fit_radar_legend(&mut layout, &style.typography, measurer, work_meter)?;
    Ok((layout, style))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::radar::RadarCurve;
    use merman_render_core::{
        Error,
        resources::{RenderResourcePolicy, ResourceLimitId},
    };

    #[test]
    fn radar_admission_rejects_expensive_models_before_resolving_style() {
        let mut model = RadarDiagramModel::default();
        model.curves.push(RadarCurve {
            name: "series".to_owned(),
            label: "Series".to_owned(),
            entries: vec![1.0, 2.0],
        });
        for limit in [
            ResourceLimitId::MaxModelItems,
            ResourceLimitId::MaxLayoutWorkUnits,
        ] {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(limit, 1)
                .unwrap();
            let meter = OperationWorkMeter::new(policy);
            let result = prepare_radar_with_style(
                &model,
                &PresentationConfig::empty_object(),
                &DeterministicTextMeasurer::default(),
                &meter,
                || panic!("rejected Radar model must not resolve style"),
            );
            assert!(matches!(result, Err(Error::ResourceLimitExceeded(_))));
        }
    }
}

#[cfg(test)]
mod test_support {
    use merman_model::{
        MermaidConfig, OperationControl,
        presentation::PresentationConfig,
        resources::{InputResourcePolicy, ResourceProfile},
    };

    pub(super) const FALLBACK_C_SCALE: [&str; 12] = [
        "hsl(240, 100%, 76.2745098039%)",
        "blue",
        "gray",
        "black",
        "orange",
        "green",
        "yellow",
        "purple",
        "brown",
        "pink",
        "white",
        "hsl(210, 100%, 76.2745098039%)",
    ];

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
