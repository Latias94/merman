//! Preparation shared by Flowchart, Agentflow, and Swimlane.

use std::sync::Arc;

use merman_model::{
    families::flowchart::{
        FlowchartRenderContext, render_graph::RenderGraph as FlowchartModel,
        render_graph::RenderNode as FlowNode,
    },
    presentation::{PresentationConfig, PresentationMetadata},
};
use merman_render_core::{
    Error, LayoutNode, Result,
    config::ResolvedRootConfig,
    math::{ConfiguredMathBackend, PreparedMathEvidenceLease},
    resources::OperationWorkMeter,
    text::TextMeasurer,
};
use merman_theme_contract::v2::{Color, FamilyTheme};

use crate::{
    class_style::FlowchartClassDefinitions,
    layout_config::{
        FlowchartBaseTypographyPlan, FlowchartLayoutSettings, FlowchartRenderConfig,
        prepare_flowchart_render_config_with_root,
    },
    node_inventory::{FlowchartNodeLayoutView, FlowchartPreparedNodes},
    projection::FlowchartRenderModelRef,
    shape_geometry::FlowchartShapeGeometry,
    shapes::FlowchartShape,
    style::FlowchartEdgeStylePlan,
    svg::{FlowchartSvgLayout, FlowchartSvgModelRequest, SwimlaneSvgLayout},
    svg_label::{FlowchartSvgLabelSidecar, FlowchartSvgLabelSidecarBuilder},
    theme::FlowchartPreparedTheme,
};

pub(crate) use crate::shape_geometry::prepare_local_shape;

/// Frozen layout configuration shared across attempts within a render request.
#[derive(Clone)]
pub(crate) struct ResolvedFlowConfig {
    pub(crate) root: Arc<ResolvedRootConfig>,
    #[cfg_attr(
        not(any(
            feature = "layout-elk",
            feature = "layout-grid",
            feature = "layout-layered",
            feature = "layout-shoal-flat"
        )),
        allow(dead_code)
    )]
    pub(crate) settings: Arc<FlowchartLayoutSettings>,
}

impl std::fmt::Debug for ResolvedFlowConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolvedFlowConfig")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// The admitted environment for one Flow-family layout and paint preparation.
pub struct FlowchartPreparation<'a> {
    pub model: &'a FlowchartModel,
    pub render_context: &'a FlowchartRenderContext,
    pub effective_config: &'a PresentationConfig,
    pub native_theme: Option<&'a FamilyTheme>,
    pub canvas_background: Option<Color>,
    pub math_backend: Option<&'a ConfiguredMathBackend>,
    pub compact_math: Option<merman_render_core::math::NativeMathFallbackPolicy>,
    pub measurer: &'a dyn TextMeasurer,
    pub work_meter: &'a Arc<OperationWorkMeter>,
    pub grid: bool,
    pub swimlane: bool,
    pub prepare_svg_labels: bool,
    pub prepare_node_paint: bool,
}

/// The Flow inputs borrowed by a host layout provider for one attempt.
pub struct FlowchartLayoutInputs<'a> {
    pub model: &'a FlowchartModel,
    pub render_context: &'a FlowchartRenderContext,
    pub class_defs: &'a FlowchartClassDefinitions<'a>,
    pub labels: Option<&'a FlowchartSvgLabelSidecarBuilder>,
    pub edge_style_plan: &'a FlowchartEdgeStylePlan,
    pub theme: &'a FlowchartPreparedTheme,
}

/// Resolved Flow paint and label leases for the layout returned by preparation.
#[derive(Debug)]
pub struct FlowchartPreparedPaint {
    edge_style_plan: FlowchartEdgeStylePlan,
    theme: FlowchartPreparedTheme,
    nodes: Option<FlowchartPreparedNodes>,
    render_config: FlowchartRenderConfig,
    svg_label_sidecar: FlowchartSvgLabelSidecar,
    shape_geometries: Vec<FlowchartShapeGeometry>,
}

impl FlowchartPreparation<'_> {
    /// Resolve the Flow inputs, run the host layout, and bind paint to its geometry. The host
    /// may authorize one fresh attempt on the same operation meter.
    pub fn prepare<L, E>(
        self,
        layout_view: impl for<'a> FnOnce(&'a L) -> FlowchartNodeLayoutView<'a>,
        layout: impl Fn(FlowchartLayoutInputs<'_>, bool) -> std::result::Result<L, E>,
        retry: impl FnOnce(&E) -> Result<bool>,
    ) -> Result<(L, FlowchartPreparedPaint)>
    where
        E: From<Error>,
        Error: From<E>,
    {
        let Self {
            model,
            render_context,
            effective_config,
            native_theme,
            canvas_background,
            math_backend,
            compact_math,
            measurer,
            work_meter,
            grid,
            swimlane,
            prepare_svg_labels,
            prepare_node_paint,
        } = self;
        let work_meter = Arc::clone(work_meter);
        let root = Arc::new(ResolvedRootConfig::from_presentation(effective_config));
        let class_defs = FlowchartClassDefinitions::new(&model.class_defs);
        let label_rect = swimlane || grid;
        let density = native_theme.map(|theme| theme.form.density);
        let base_typography = native_theme.map_or_else(
            || FlowchartBaseTypographyPlan::resolve_with_root(effective_config, &root),
            |theme| FlowchartBaseTypographyPlan::native(&theme.typography),
        );
        let resolved_flow = prepare_svg_labels.then(|| {
            ResolvedFlowConfig::new(
                effective_config,
                Arc::clone(&root),
                &base_typography,
                density,
            )
        });
        // Each attempt owns its retained labels and typography. A failed attempt releases
        // those leases while leaving its consumed work on the same operation meter.
        let attempt = |fallback| {
            let edge_style_plan = FlowchartEdgeStylePlan::prepare_with_class_definitions(
                model,
                effective_config,
                label_rect,
                &class_defs,
                work_meter.as_ref(),
            )?;
            let theme = {
                #[cfg(feature = "benchmark-stages")]
                let _stage = merman_model::benchmark_stages::enter(
                    merman_model::benchmark_stages::Stage::ThemePrepare,
                );
                FlowchartPreparedTheme::resolve_with_root(
                    effective_config,
                    &root,
                    native_theme,
                    canvas_background,
                )
            };
            let edge_style_plan = edge_style_plan
                .with_typography_work_meter(Arc::clone(&work_meter))
                .with_resolved_stroke_widths(model, &theme.compatibility, work_meter.as_ref())?;
            let labels = resolved_flow.as_ref().map(|resolved| {
                FlowchartSvgLabelSidecarBuilder::new_with_work_meter(Arc::clone(&work_meter))
                    .with_base_typography(base_typography.clone())
                    .with_resolved_config(resolved.clone())
                    .with_native_density(density)
                    .with_prepared_math_backend(math_backend, &theme.compatibility)
                    .with_compact_math(compact_math)
            });
            let layout = layout(
                FlowchartLayoutInputs {
                    model,
                    render_context,
                    class_defs: &class_defs,
                    labels: labels.as_ref(),
                    edge_style_plan: &edge_style_plan,
                    theme: &theme,
                },
                fallback,
            )?;
            Ok::<_, E>((layout, edge_style_plan, theme, labels))
        };
        let prepared = match attempt(false) {
            Err(error) if retry(&error)? => attempt(true),
            result => result,
        };
        let (layout, edge_style_plan, theme, labels) = prepared?;
        let svg_label_sidecar = labels
            .map(FlowchartSvgLabelSidecarBuilder::finish)
            .unwrap_or_default();
        if let Some(error) = svg_label_sidecar.prepared_work_error().cloned() {
            return Err(error.into());
        }
        if let Some(error) = svg_label_sidecar.prepared_resource_error().cloned() {
            return Err(error.into());
        }
        let node_layout = layout_view(&layout);
        let uses_elk = node_layout.uses_elk_adapter_dom();
        let mut render_config = prepare_flowchart_render_config_with_root(
            model,
            effective_config,
            &root,
            &theme.compatibility,
            uses_elk,
            svg_label_sidecar.base_typography(),
        );
        if let Some(native) = &theme.native {
            render_config.apply_native_with_root(native, model, effective_config, &root, uses_elk);
        }
        let terminal_base = if grid && render_config.node_html_labels {
            &render_config.html_label_text_style
        } else {
            &render_config.text_style
        };
        edge_style_plan.bind_terminal_typography(terminal_base, label_rect)?;
        let mut nodes = FlowchartPreparedNodes::prepare_with_geometry(
            model,
            render_context,
            &class_defs,
            node_layout,
            &svg_label_sidecar,
            effective_config,
            &theme,
            &render_config,
            &work_meter,
            prepare_node_paint,
            prepare_svg_labels.then_some(measurer),
        )?;
        let shape_geometries = std::mem::take(&mut nodes.shape_geometries);
        Ok((
            layout,
            FlowchartPreparedPaint {
                edge_style_plan,
                theme,
                nodes: prepare_node_paint.then_some(nodes),
                render_config,
                svg_label_sidecar,
                shape_geometries,
            },
        ))
    }
}

impl FlowchartPreparedPaint {
    pub fn take_shape_geometries(&mut self) -> Vec<FlowchartShapeGeometry> {
        std::mem::take(&mut self.shape_geometries)
    }

    pub fn prepared_math_evidence(&self) -> PreparedMathEvidenceLease {
        self.svg_label_sidecar.prepared_math_evidence()
    }

    #[cfg(feature = "test-support")]
    pub const fn has_node_paint(&self) -> bool {
        self.nodes.is_some()
    }

    #[cfg(feature = "test-support")]
    pub const fn svg_label_sidecar(&self) -> &FlowchartSvgLabelSidecar {
        &self.svg_label_sidecar
    }

    pub fn svg_request<'a>(
        &'a self,
        model: FlowchartRenderModelRef<'a>,
        metadata: &'a PresentationMetadata,
        layout: FlowchartSvgLayout<'a>,
        swimlane_layout: Option<SwimlaneSvgLayout<'a>>,
    ) -> Result<FlowchartSvgModelRequest<'a>> {
        Ok(FlowchartSvgModelRequest {
            layout,
            swimlane_layout,
            model: model.semantic,
            render_context: model.render_context,
            effective_config: &metadata.effective_config,
            diagram_type: metadata.diagram_type.as_str(),
            diagram_title: metadata.title.as_deref(),
            svg_label_sidecar: &self.svg_label_sidecar,
            edge_style_plan: &self.edge_style_plan,
            prepared_theme: &self.theme,
            prepared_nodes: self.nodes.as_ref().ok_or_else(|| Error::InvalidModel {
                message: "Flowchart node paint was not prepared for SVG".into(),
            })?,
            render_config: &self.render_config,
        })
    }
}

pub(super) fn retained_shape_label(
    node: &LayoutNode,
    authored: Option<&FlowNode>,
    text: &str,
    config: &PresentationConfig,
    canonical: bool,
) -> Option<kurbo::Size> {
    let (mut width, height) = (node.label_width?, node.label_height?);
    if !canonical && let Some(authored) = authored {
        width = width.max(crate::node_geometry::flowchart_node_label_min_width(
            text,
            authored.layout_shape.as_deref(),
            config,
        ));
    }
    (width.is_finite() && height.is_finite() && (width > 0.0 || height > 0.0))
        .then(|| kurbo::Size::new(width.max(0.0), height.max(0.0)))
}

pub(super) fn shape_uses_label_bbox_y(shape: FlowchartShape, (text, kind): (&str, &str)) -> bool {
    use FlowchartShape::*;
    matches!(
        shape,
        HorizontalCylinder | Triangle | ManualFile | ManualInput | Bpmn(_)
    ) || (kind == "markdown"
        && matches!(
            shape,
            Document
                | LinedDocument
                | LinedCylinder
                | TaggedDocument
                | StackedDocument
                | DividedRectangle
                | WindowPane
                | StackedRectangle
                | ShadedProcess
                | BraceLeft
                | BraceRight
                | Braces
        )
        && merman_render_core::text::mermaid_markdown_to_lines(text, true).len() > 1)
}
