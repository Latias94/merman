use super::{super::ArchitectureDiagramLayout, ArchitectureGroupThemePlan};
#[cfg(feature = "layout-cytoscape")]
use merman_model::families::architecture::{ArchitectureDiagramModel, ArchitectureNodeKind};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{Bounds, Result};
#[cfg(feature = "layout-cytoscape")]
use merman_render_core::{resources::OperationWorkMeter, text::TextMeasurer};
use merman_theme_contract::v2::FamilyTheme;
use rustc_hash::FxHashMap;

/// Layout and the shared measurement and SVG theme for one Architecture render.
#[derive(Debug)]
pub struct ArchitecturePreparedArtifact {
    layout: ArchitectureDiagramLayout,
    group_theme: ArchitectureGroupThemePlan,
    fcose_group_frames: Option<FxHashMap<String, Bounds>>,
}

impl ArchitecturePreparedArtifact {
    pub const fn layout(&self) -> &ArchitectureDiagramLayout {
        &self.layout
    }

    pub(super) const fn group_theme(&self) -> &ArchitectureGroupThemePlan {
        &self.group_theme
    }

    pub(super) fn fcose_group_frames(&self) -> Option<&FxHashMap<String, Bounds>> {
        self.fcose_group_frames.as_ref()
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
        let mut layout = super::fcose::layout_architecture_diagram_typed(
            model,
            config,
            measurer,
            operation_seed,
            work_meter,
            group_theme.native_style().map(|native| &native.layout_text),
        )?;
        let mut services = layout.cytoscape_service_bounds.iter();
        let members = model.nodes.iter().zip(&layout.nodes).map(|(model, node)| {
            let bounds = match model.node_type {
                ArchitectureNodeKind::Service => {
                    services.next().map(|service| service.union_bounds.clone())
                }
                ArchitectureNodeKind::Junction => None,
            };
            (
                model.in_group.as_deref(),
                bounds.unwrap_or(Bounds {
                    min_x: node.x,
                    min_y: node.y,
                    max_x: node.x + node.width,
                    max_y: node.y + node.height,
                }),
            )
        });
        let binding = group_theme.typography_theme().css_binding();
        let frames = super::group_frames::architecture_group_frames(
            model
                .groups
                .iter()
                .map(|group| (group.id.as_str(), group.in_group.as_deref())),
            members,
            binding.icon_size_px,
            binding.padding_px,
            |units| Ok(work_meter.charge(units)?),
        )?;
        if frames.has_empty {
            work_meter.charge(frames.bounds.len())?;
            for bounds in frames.bounds.values() {
                super::metrics::extend_bounds(&mut layout.bounds, bounds.clone());
            }
        }
        Ok(Self {
            layout,
            group_theme,
            fcose_group_frames: Some(frames.bounds),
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
                fcose_group_frames: None,
            },
            routes,
        ))
    }
}
