//! GitGraph preparation, layout, styling, and rendering.

use merman_model::{families::git_graph::GitGraphDiagramModel, presentation::PresentationConfig};
use merman_render_core::{
    Result,
    resources::{OperationWorkMeter, RenderResourcePolicy},
    text::TextMeasurer,
};
use merman_theme_contract::v2::FamilyTheme;

#[cfg(feature = "native-compact")]
mod compact;
mod css_binding;
mod layout;
mod model;
mod native_theme;
mod svg;
mod tags;
mod typography;

use css_binding::GitGraphCssBinding;
use native_theme::GitGraphNativeStyle;

#[cfg(feature = "native-compact")]
pub use compact::with_gitgraph_compact_scene;
pub use model::{
    GitGraphArrowLayout, GitGraphBranchLayout, GitGraphCommitLayout, GitGraphDiagramLayout,
};
pub use svg::{GitGraphSvgContext, render_gitgraph_diagram_svg_model};
pub use typography::{GitGraphTypographyThemePlan, unsupported_native_font_size};

/// Prepares GitGraph's typed geometry and shared layout/paint typography.
pub fn prepare_gitgraph_diagram(
    model: &GitGraphDiagramModel,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
) -> Result<(GitGraphDiagramLayout, GitGraphTypographyThemePlan)> {
    prepare_gitgraph_diagram_with_work_meter(
        model,
        config,
        native,
        measurer,
        &OperationWorkMeter::new(RenderResourcePolicy::interactive()),
    )
}

/// Prepares GitGraph geometry under the caller's shared layout work and cancellation control.
pub fn prepare_gitgraph_diagram_with_work_meter(
    model: &GitGraphDiagramModel,
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<(GitGraphDiagramLayout, GitGraphTypographyThemePlan)> {
    work_meter.charge(0)?;
    let mut typography = match native {
        Some(theme) => GitGraphTypographyThemePlan::for_native(config, theme),
        None => GitGraphTypographyThemePlan::resolve(config),
    };
    typography.measure_native_tags(model, measurer);
    let layout =
        layout::layout_gitgraph_diagram_typed(model, config, &typography, measurer, work_meter)?;
    Ok((layout, typography))
}

#[cfg(test)]
fn test_config(value: serde_json::Value) -> PresentationConfig {
    use merman_model::{
        MermaidConfig, OperationControl,
        resources::{InputResourcePolicy, ResourceProfile},
    };

    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}
