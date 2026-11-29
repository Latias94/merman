use super::{super::ArchitectureDiagramLayout, ArchitectureGroupThemePlan};
#[cfg(feature = "layout-cytoscape")]
use merman_model::families::architecture::ArchitectureDiagramModel;
use merman_model::presentation::PresentationConfig;
use merman_render_core::Result;
#[cfg(feature = "layout-cytoscape")]
use merman_render_core::{resources::OperationWorkMeter, text::TextMeasurer};
use merman_theme_contract::v2::FamilyTheme;

/// Layout and the shared measurement and SVG theme for one Architecture render.
#[derive(Debug)]
pub struct ArchitecturePreparedArtifact {
    layout: ArchitectureDiagramLayout,
    group_theme: ArchitectureGroupThemePlan,
}

impl ArchitecturePreparedArtifact {
    pub const fn layout(&self) -> &ArchitectureDiagramLayout {
        &self.layout
    }

    pub(super) const fn group_theme(&self) -> &ArchitectureGroupThemePlan {
        &self.group_theme
    }

    #[cfg(feature = "layout-cytoscape")]
    pub fn prepare_fcose(
        model: &ArchitectureDiagramModel,
        config: &PresentationConfig,
        native_theme: Option<&FamilyTheme>,
        measurer: &dyn TextMeasurer,
        operation_seed: u64,
        work_meter: &OperationWorkMeter,
    ) -> Result<Self> {
        let group_theme = ArchitectureGroupThemePlan::resolve(native_theme, config);
        let layout = super::fcose::layout_architecture_diagram_typed(
            model,
            config.as_value(),
            measurer,
            operation_seed,
            work_meter,
            group_theme.native_style().map(|native| &native.layout_text),
        )?;
        Ok(Self {
            layout,
            group_theme,
        })
    }

    #[cfg(feature = "layout-shoal")]
    pub fn prepare_canonical<Routes>(
        config: &PresentationConfig,
        native_theme: Option<&FamilyTheme>,
        solve: impl FnOnce(&ArchitectureGroupThemePlan) -> Result<(ArchitectureDiagramLayout, Routes)>,
    ) -> Result<(Self, Routes)> {
        let group_theme = ArchitectureGroupThemePlan::resolve(native_theme, config);
        let (layout, routes) = solve(&group_theme)?;
        Ok((
            Self {
                layout,
                group_theme,
            },
            routes,
        ))
    }
}
